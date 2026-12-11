/**
 * Build-time view of the official plugin registry, for the plugin gallery.
 *
 * At build time this reads goatty-registry's signed `index.json`, picks each
 * plugin's newest published version, and reads its `plugin.toml`. Every
 * manifest is checked against the sha256 the index pins for it, so the site
 * shows exactly what goatty would offer. Only what helps someone decide
 * lives on: what the plugin is, what you type, and what you can change.
 *
 * Set GOATTY_REGISTRY_DIR to a local checkout to build offline; otherwise the
 * registry's `main` branch is read from GitHub. A failed read fails the build
 * rather than shipping an empty gallery.
 */
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { parse } from "smol-toml";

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
  manifestUrl: string;
  goattyLink: string;
}

/*
 * The registry files every plugin under one category, so the gallery groups
 * them itself. A plugin missing here still shows up, under "More tools".
 */
export const GROUPS = [
  {
    id: "files",
    label: "Files & search",
    plugins: [
      "eza",
      "bat",
      "fd",
      "ripgrep",
      "yazi",
      "open-by-type",
      "dust",
      "micro",
    ],
  },
  {
    id: "git",
    label: "Git & projects",
    plugins: ["git", "gh", "lazygit", "delta", "just", "direnv"],
  },
  { id: "languages", label: "Languages", plugins: ["uv", "fnm"] },
  {
    id: "data",
    label: "Data, APIs & cloud",
    plugins: ["jq", "yq", "jless", "xh", "rclone"],
  },
  {
    id: "shell",
    label: "Shell helpers",
    plugins: [
      "zoxide",
      "atuin",
      "tldr",
      "pay-respects",
      "zsh-you-should-use",
      "exit-vim",
      "coreutils",
    ],
  },
  {
    id: "system",
    label: "System & network",
    plugins: ["btop", "htop", "procs", "fastfetch", "docker", "tailscale"],
  },
  { id: "more", label: "More tools", plugins: [] },
] as const;

export type GroupId = (typeof GROUPS)[number]["id"];

function groupOf(id: string): GroupId {
  for (const group of GROUPS) {
    if ((group.plugins as readonly string[]).includes(id)) return group.id;
  }
  return "more";
}

interface IndexVersion {
  files: Record<string, string>;
  yanked?: boolean;
  os?: string[];
}

interface IndexFile {
  plugins: Record<
    string,
    {
      name: string;
      keywords?: string[];
      versions: Record<string, IndexVersion>;
    }
  >;
}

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

async function loadPlugin(
  id: string,
  entry: IndexFile["plugins"][string],
): Promise<Plugin | null> {
  const versions = Object.keys(entry.versions)
    .filter((v) => !entry.versions[v].yanked)
    .sort(compareVersions);
  const version = versions.at(-1);
  if (!version) return null;

  const path = `plugins/${id}/${version}/plugin.toml`;
  const text = await readRegistryFile(path);
  const expected = entry.versions[version].files["plugin.toml"];
  const actual = createHash("sha256").update(text).digest("hex");
  if (actual !== expected) {
    throw new Error(
      `${path} does not match the sha256 in the registry index (${actual} != ${expected})`,
    );
  }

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
    group: groupOf(id),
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
    manifestUrl: `${REGISTRY_REPO}/blob/main/${path}`,
    goattyLink: `goatty://plugins/${id}`,
  };
}

let cached: Promise<Plugin[]> | undefined;

/** Every plugin in the official registry, in gallery order. */
export function getPlugins(): Promise<Plugin[]> {
  cached ??= (async () => {
    const index = JSON.parse(await readRegistryFile("index.json")) as IndexFile;
    const loaded = await Promise.all(
      Object.entries(index.plugins).map(([id, entry]) => loadPlugin(id, entry)),
    );
    const plugins = loaded.filter((p): p is Plugin => p !== null);
    if (plugins.length === 0) {
      throw new Error("The plugin registry index lists no plugins");
    }
    const order = (p: Plugin) => {
      const group = GROUPS.findIndex((g) => g.id === p.group);
      const within = (GROUPS[group].plugins as readonly string[]).indexOf(p.id);
      return group * 1000 + (within === -1 ? 999 : within);
    };
    return plugins.sort(
      (a, b) => order(a) - order(b) || a.name.localeCompare(b.name),
    );
  })();
  return cached;
}

export interface PromptLine {
  /** What you type, e.g. "ll" or "z dots". */
  input: string;
  /** What it does, shown as a comment. */
  note?: string;
  /** What the terminal prints back, on the next line. */
  output?: string;
  /** Show the input as a failing command. */
  fails?: boolean;
}

export interface Trigger {
  text: string;
  /** "keys" renders as a key combination, "cmd" as something you type. */
  kind: "cmd" | "keys";
}

/*
 * Some plugins are best shown by an example rather than by the aliases or
 * programs in their manifest: zoxide's `z` comes from `zoxide init`, Atuin
 * takes over Ctrl+R. Everything else is derived from the manifest.
 */
const EXAMPLES: Record<string, PromptLine[]> = {
  zoxide: [
    { input: "z dots", note: "jumps to ~/code/dotfiles" },
    { input: "zi", note: "pick from your matches" },
  ],
  atuin: [{ input: "Ctrl+R", note: "search history full-screen" }],
  "pay-respects": [
    { input: "gti status", output: "zsh: command not found: gti", fails: true },
    { input: "f", note: "suggests git status, Enter runs it" },
  ],
  "open-by-type": [
    { input: "notes.md", note: "opens in bat" },
    { input: "photo.jpg", note: "opens in your image viewer" },
  ],
  tldr: [
    { input: "tldr tar", note: "short examples instead of a man page" },
    { input: "Alt+T", note: "puts tldr in front of what you typed" },
  ],
  fd: [{ input: "fd readme", note: "finds README files below here" }],
  docker: [
    { input: "dps", note: "list running containers" },
    { input: "dcupd", note: "docker compose up -d" },
    { input: "dclf", note: "follow compose logs" },
  ],
  "zsh-you-should-use": [
    {
      input: "ls -la",
      output: 'Found existing alias for "ls -la". You should use: "la"',
    },
  ],
};

const TRIGGERS: Record<string, Trigger[]> = {
  zoxide: [cmd("z"), cmd("zi")],
  atuin: [keys("Ctrl+R")],
  "pay-respects": [cmd("f")],
  "open-by-type": [cmd("notes.md")],
  tldr: [cmd("tldr"), keys("Alt+T")],
  docker: [cmd("dps"), cmd("dco"), cmd("dcupd")],
  tailscale: [cmd("tss"), cmd("tsip"), cmd("tsping")],
  "zsh-you-should-use": [],
};

function cmd(text: string): Trigger {
  return { text, kind: "cmd" };
}

function keys(text: string): Trigger {
  return { text, kind: "keys" };
}

/** Lines for a terminal sample of what the plugin gives you at the prompt. */
export function promptLines(plugin: Plugin, limit = 4): PromptLine[] {
  const example = EXAMPLES[plugin.id];
  if (example) return example.slice(0, limit);
  if (plugin.aliases.length) {
    return plugin.aliases
      .slice(0, limit)
      .map((a) => ({ input: a.name, note: a.description }));
  }
  return plugin.bins.slice(0, limit).map((bin) => ({ input: bin }));
}

/** The few things a gallery row shows on the right: what you'd type. */
export function triggers(plugin: Plugin): Trigger[] {
  const curated = TRIGGERS[plugin.id];
  if (curated) return curated;
  const names = plugin.aliases.length
    ? plugin.aliases.map((a) => a.name)
    : plugin.bins;
  if (names.length) return [...new Set(names)].slice(0, 3).map(cmd);
  if (plugin.paletteCommands.length) return [keys("Ctrl+Shift+P")];
  if (plugin.snippets.length) return [keys("Ctrl+Shift+S")];
  return [];
}

/** Escape text for use inside HTML. */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/** Escape text for HTML and turn `code` spans into <code>. */
export function inlineCode(text: string): string {
  return escapeHtml(text).replace(/`([^`]+)`/g, "<code>$1</code>");
}
