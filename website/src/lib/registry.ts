/**
 * Build-time view of the official plugin registry, for the plugin gallery.
 *
 * Everything the gallery shows comes from goatty-registry; nothing here is
 * kept per plugin. At build time this reads the registry's signed
 * `index.json`, then for each plugin:
 *
 * - `plugins/<id>/<version>/plugin.toml` of its newest published version:
 *   name, summary, description, aliases, palette commands, snippets,
 *   settings and what it installs.
 * - `plugins/<id>/showcase.toml`, when the index pins one: its gallery group
 *   (copied into the index entry) and 1–4 examples of what you type or press
 *   and what the terminal prints back (format: goatty-plugin's showcase.rs).
 *
 * Every file is checked against the sha256 the index pins for it, so the
 * site shows exactly what goatty would offer. A plugin without a showcase
 * is listed under "More tools", with its aliases or programs as examples.
 *
 * Set GOATTY_REGISTRY_DIR to a local checkout to build offline; otherwise the
 * registry's `main` branch is read from GitHub. A failed read fails the build
 * rather than shipping an empty gallery.
 */
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { parse } from "smol-toml";
import { escapeHtml, type Line, parseMarkup } from "./showcase";

export { escapeHtml } from "./showcase";

export const REGISTRY_REPO = "https://github.com/goatty-dev/goatty-registry";
const RAW_BASE =
  "https://raw.githubusercontent.com/goatty-dev/goatty-registry/main";

export type Os = "linux" | "macos" | "windows";
export const ALL_OS: readonly Os[] = ["linux", "macos", "windows"];
export const OS_LABEL: Record<Os, string> = {
  linux: "Linux",
  macos: "macOS",
  windows: "Windows",
};

export interface PluginAlias {
  name: string;
  description: string;
}

export interface Plugin {
  id: string;
  name: string;
  summary: string;
  /** Plain text; inline `code` spans are kept as backticks. */
  description: string;
  homepage: string;
  keywords: string[];
  /** The plugin's own version, e.g. "1.2.0". */
  version: string;
  group: GroupId;
  os: Os[];
  /** Programs goatty downloads for this plugin, e.g. "eza 0.23.5". */
  installs: string[];
  /** Program names the plugin puts on PATH. */
  bins: string[];
  /** Commands it relies on and doesn't install, e.g. "docker". */
  usesYours: string[];
  /** Other plugins installed along with it. */
  withPlugins: string[];
  aliases: PluginAlias[];
  /** Command palette entries (Ctrl+Shift+P). */
  paletteCommands: string[];
  /** Snippets (Ctrl+Shift+S). */
  snippets: string[];
  /** Setting labels, everyday ones first. */
  settings: string[];
  /** Examples from the plugin's showcase.toml; empty without one. */
  examples: Example[];
  manifestUrl: string;
  goattyLink: string;
}

/*
 * The gallery's sections, matching goatty-plugin's `showcase::GROUPS` (ids,
 * labels and order), so the website and goatty's Settings → Plugins → Browse
 * agree. A plugin's group comes from its `showcase.toml` via the index; one
 * without a showcase, or with a group this list doesn't know, is listed under
 * "More tools", last.
 */
export const GROUPS = [
  { id: "files", label: "Files & search" },
  { id: "git", label: "Git & projects" },
  { id: "languages", label: "Languages" },
  { id: "data", label: "Data, APIs & cloud" },
  { id: "shell", label: "Shell helpers" },
  { id: "system", label: "System & network" },
  { id: "more", label: "More tools" },
] as const;

export type GroupId = (typeof GROUPS)[number]["id"];

function groupOf(id: string | undefined): GroupId {
  const group = GROUPS.find((g) => g.id === id && g.id !== "more");
  return group?.id ?? "more";
}

const groupRank = (id: GroupId) => GROUPS.findIndex((g) => g.id === id);

interface IndexVersion {
  files: Record<string, string>;
  yanked?: boolean;
  os?: string[];
}

interface IndexEntry {
  name: string;
  keywords?: string[];
  /** The gallery group from the plugin's showcase.toml. */
  group?: string;
  /** sha256 of `plugins/<id>/showcase.toml`, when it has one. */
  showcase?: string;
  versions: Record<string, IndexVersion>;
}

interface IndexFile {
  /** Goes up with every published change, showcases included. */
  sequence: number;
  plugins: Record<string, IndexEntry>;
}

/**
 * One example from a showcase: what you type or press, what it does, and
 * what the terminal prints back.
 */
export interface Example {
  /** What you type at the prompt, e.g. "ll" or "z dots". */
  type?: string;
  /** A key combination instead, e.g. "Ctrl+R". */
  keys?: string;
  /** What it does, shown as a `# comment`. */
  does?: string;
  /** What the terminal prints back; empty for none. */
  output: Line[];
  /** Show the typed command as an unknown one. */
  fails: boolean;
}

// showcase.toml as goatty-plugin writes it, minus `group`, which the index
// carries. Read leniently, like goatty's galleries: unknown fields are
// ignored, an example without type or keys is skipped.
interface ShowcaseFile {
  example?: {
    type?: unknown;
    keys?: unknown;
    does?: unknown;
    output?: unknown;
    fails?: unknown;
  }[];
}

/** goatty-plugin allows 1–4 examples. */
const MAX_EXAMPLES = 4;

// Only the manifest fields the gallery reads.
interface Manifest {
  id: string;
  name: string;
  version: string;
  summary: string;
  description?: string;
  homepage?: string;
  keywords?: string[];
  compat?: { os?: string[] };
  requires?: { commands?: string[]; plugins?: string[] };
  package?: { id: string; version?: string; bin?: string[] }[];
  setting?: { label: string; advanced?: boolean }[];
  alias?: { name: string; description?: string }[];
  command?: { title: string }[];
  snippet?: { title: string }[];
}

async function readRegistryFile(path: string): Promise<string> {
  const dir = process.env.GOATTY_REGISTRY_DIR;
  if (dir) return readFile(join(dir, path), "utf8");

  const url = `${RAW_BASE}/${path}`;
  let lastError: unknown;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const res = await fetch(url, { signal: AbortSignal.timeout(15_000) });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return await res.text();
    } catch (error) {
      lastError = error;
    }
  }
  throw new Error(`Could not read ${url} for the plugin gallery`, {
    cause: lastError,
  });
}

/** Read a registry file and check it against the sha256 the index pins. */
async function readPinned(path: string, expected: string): Promise<string> {
  const text = await readRegistryFile(path);
  const actual = createHash("sha256").update(text).digest("hex");
  if (actual !== expected) {
    throw new Error(
      `${path} does not match the sha256 in the registry index (${actual} != ${expected})`,
    );
  }
  return text;
}

function compareVersions(a: string, b: string): number {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff) return diff;
  }
  return 0;
}

const isOs = (value: string): value is Os =>
  (ALL_OS as readonly string[]).includes(value);

/** Collapse a TOML multi-line string into one paragraph. */
const tidy = (text: string) => text.replace(/\s+/g, " ").trim();

const str = (value: unknown) =>
  typeof value === "string" && value.trim() ? value : undefined;

async function loadExamples(id: string, sha: string): Promise<Example[]> {
  const path = `plugins/${id}/showcase.toml`;
  const showcase = parse(await readPinned(path, sha)) as ShowcaseFile;
  const examples = Array.isArray(showcase.example) ? showcase.example : [];
  return examples
    .map((e) => {
      const type = str(e.type)?.trim();
      return {
        type,
        keys: type ? undefined : str(e.keys)?.trim(),
        does: str(e.does)?.trim(),
        output: typeof e.output === "string" ? parseMarkup(e.output) : [],
        fails: e.fails === true && type !== undefined,
      };
    })
    .filter((e) => e.type || e.keys)
    .slice(0, MAX_EXAMPLES);
}

async function loadPlugin(
  id: string,
  entry: IndexEntry,
): Promise<Plugin | null> {
  const versions = Object.keys(entry.versions)
    .filter((v) => !entry.versions[v].yanked)
    .sort(compareVersions);
  const version = versions.at(-1);
  if (!version) return null;

  const path = `plugins/${id}/${version}/plugin.toml`;
  const [text, examples] = await Promise.all([
    readPinned(path, entry.versions[version].files["plugin.toml"]),
    entry.showcase ? loadExamples(id, entry.showcase) : [],
  ]);

  const m = parse(text) as unknown as Manifest;
  const os = (m.compat?.os ?? [...ALL_OS]).filter(isOs);
  const packages = m.package ?? [];
  const settings = m.setting ?? [];

  return {
    id,
    name: m.name,
    summary: tidy(m.summary),
    description: tidy(m.description ?? ""),
    homepage: m.homepage ?? "",
    keywords: m.keywords ?? entry.keywords ?? [],
    version,
    group: groupOf(entry.group),
    os: ALL_OS.filter((o) => os.includes(o)),
    installs: packages.map((p) => (p.version ? `${p.id} ${p.version}` : p.id)),
    bins: packages
      .flatMap((p) => p.bin ?? [])
      .map((bin) => bin.split("/").at(-1) ?? bin)
      .filter((bin) => !bin.startsWith("_")),
    usesYours: m.requires?.commands ?? [],
    withPlugins: m.requires?.plugins ?? [],
    aliases: (m.alias ?? []).map((a) => ({
      name: a.name,
      description: a.description ?? "",
    })),
    paletteCommands: (m.command ?? []).map((c) => c.title),
    snippets: (m.snippet ?? []).map((s) => s.title),
    settings: [
      ...settings.filter((s) => !s.advanced),
      ...settings.filter((s) => s.advanced),
    ].map((s) => s.label),
    examples,
    manifestUrl: `${REGISTRY_REPO}/blob/main/${path}`,
    goattyLink: `goatty://plugins/${id}`,
  };
}

export interface Registry {
  /** The index's sequence: goes up with every published registry change. */
  sequence: number;
  /** Every plugin, in gallery order. */
  plugins: Plugin[];
}

let cached: Promise<Registry> | undefined;

/** The official registry as the gallery shows it. */
export function getRegistry(): Promise<Registry> {
  cached ??= (async () => {
    const index = JSON.parse(await readRegistryFile("index.json")) as IndexFile;
    const loaded = await Promise.all(
      Object.entries(index.plugins).map(([id, entry]) => loadPlugin(id, entry)),
    );
    const plugins = loaded.filter((p): p is Plugin => p !== null);
    if (plugins.length === 0) {
      throw new Error("The plugin registry index lists no plugins");
    }
    plugins.sort(
      (a, b) =>
        groupRank(a.group) - groupRank(b.group) ||
        a.name.localeCompare(b.name, "en"),
    );
    return { sequence: index.sequence, plugins };
  })();
  return cached;
}

/** Every plugin in the official registry, in gallery order. */
export async function getPlugins(): Promise<Plugin[]> {
  return (await getRegistry()).plugins;
}

/** Typed examples only: the preview shows shell commands, never keys. */
const typed = (examples: Example[]) => examples.filter((e) => e.type);

/**
 * What a terminal preview shows: the showcase's shell commands, or for a
 * plugin without a showcase, its aliases (with their descriptions) or else
 * its programs. Empty when the plugin offers no shell command to show, like
 * one that only adds palette entries, snippets or a shortcut.
 */
export function examplesOf(plugin: Plugin, limit = MAX_EXAMPLES): Example[] {
  if (plugin.examples.length) return typed(plugin.examples).slice(0, limit);
  if (plugin.aliases.length) {
    return plugin.aliases.slice(0, limit).map((a) => ({
      type: a.name,
      does: a.description || undefined,
      output: [],
      fails: false,
    }));
  }
  return plugin.bins
    .slice(0, limit)
    .map((bin) => ({ type: bin, output: [], fails: false }));
}

/**
 * The commands a gallery row shows on the right: each shell example's first
 * word. Without a showcase: aliases, else programs. Never keys: what a
 * plugin offers beyond the shell shows as badges (`features`).
 */
export function triggers(plugin: Plugin): string[] {
  const names = plugin.examples.length
    ? typed(plugin.examples).map((e) => e.type?.split(/\s+/)[0] ?? "")
    : plugin.aliases.length
      ? plugin.aliases.map((a) => a.name)
      : plugin.bins;
  return [...new Set(names.filter(Boolean))].slice(0, 3);
}

/** A key a plugin's showcase presses, e.g. Atuin's Ctrl+R. */
export interface Shortcut {
  keys: string;
  does?: string;
}

/**
 * Keys the plugin's showcase presses in the shell, like Atuin's Ctrl+R.
 * goatty's own shortcuts (the palette, snippets) are left out: those show
 * as the "Command palette" and "Snippets" badges.
 */
export function shortcutsOf(plugin: Plugin): Shortcut[] {
  const seen = new Set<string>();
  return plugin.examples.flatMap((e): Shortcut[] => {
    if (!e.keys || GOATTY_SHORTCUTS.has(e.keys) || seen.has(e.keys)) return [];
    seen.add(e.keys);
    return [{ keys: e.keys, does: e.does }];
  });
}

export type FeatureId = "aliases" | "shortcuts" | "palette" | "snippets";

export interface Feature {
  id: FeatureId;
  label: string;
}

/** What a plugin adds besides its programs, as the gallery's badges. */
export function features(plugin: Plugin): Feature[] {
  const all: [boolean, Feature][] = [
    [plugin.aliases.length > 0, { id: "aliases", label: "Aliases" }],
    [shortcutsOf(plugin).length > 0, { id: "shortcuts", label: "Shortcuts" }],
    [
      plugin.paletteCommands.length > 0,
      { id: "palette", label: "Command palette" },
    ],
    [plugin.snippets.length > 0, { id: "snippets", label: "Snippets" }],
  ];
  return all.filter(([has]) => has).map(([, feature]) => feature);
}

/**
 * A key combination's keys, as Settings → Shortcuts writes them:
 * "Ctrl+Shift+P" → Ctrl, Shift, P; "Ctrl++" → Ctrl, +.
 */
export function keyParts(combo: string): string[] {
  return combo.endsWith("++")
    ? [...combo.slice(0, -2).split("+"), "+"]
    : combo.split("+");
}

/*
 * goatty's own shortcuts that use Cmd instead of Ctrl on macOS (goatty-config's
 * MACOS_DEFAULT_BINDINGS). Anything else, like Atuin's Ctrl+R, is a key for
 * the shell and stays Ctrl everywhere.
 */
const GOATTY_SHORTCUTS = new Set([
  "Ctrl+Shift+P",
  "Ctrl+Shift+S",
  "Ctrl+Shift+H",
  "Ctrl+Shift+F",
  "Ctrl+Shift+L",
  "Ctrl+Shift+K",
  "Ctrl+,",
]);

/** The combination on macOS, when goatty uses Cmd there; else undefined. */
export function macKeys(combo: string): string | undefined {
  return GOATTY_SHORTCUTS.has(combo)
    ? combo.replace(/^Ctrl\+/, "Cmd+")
    : undefined;
}

/** Escape text for HTML and turn `code` spans into <code>. */
export function inlineCode(text: string): string {
  return escapeHtml(text).replace(/`([^`]+)`/g, "<code>$1</code>");
}
