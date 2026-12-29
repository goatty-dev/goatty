/**
 * Build the JetBrains Mono Nerd Font subsets the site ships
 * (public/fonts/JetBrainsMonoNerdFont-*.subset.woff2) from the glyphs it
 * actually uses:
 *
 * - printable ASCII and common typography,
 * - every other character in src/ (the hero's prompt icons, arrows, quotes),
 *   written literally or as a `\uXXXX` escape,
 * - everything the plugin gallery draws in the terminal font from the
 *   registry: showcase examples and their output (eza's file icons, prompt
 *   symbols), aliases and program names.
 *
 * So a showcase with a new icon renders without anyone updating a font by
 * hand. The full fonts are the pinned Nerd Fonts release, checked against
 * their sha256 and cached in node_modules/.cache. Runs before every build
 * and dev server (see package.json); reads the registry like the gallery
 * does, so GOATTY_REGISTRY_DIR works here too.
 */
import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import subsetFont from "subset-font";
import { getRegistry } from "../src/lib/registry";
import { outputText } from "../src/lib/showcase";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const OUT_DIR = join(ROOT, "public/fonts");
const CACHE_DIR = join(ROOT, "node_modules/.cache/goatty-fonts");

const NERD_FONTS =
  "https://raw.githubusercontent.com/ryanoasis/nerd-fonts/v3.4.0/patched-fonts/JetBrainsMono/Ligatures";
const FONTS = [
  {
    weight: "Regular",
    sha256: "0ec29a68b539ece7078fc714cebff0c0accb2f4948f8f7963d9f5e86633b12d9",
  },
  {
    weight: "Bold",
    sha256: "e82e27a7f37c9a0a13cc4e417503a149c6a0280586930772d2ebed803159c864",
  },
];

const sha256 = (data: Uint8Array) =>
  createHash("sha256").update(data).digest("hex");

/** The full font, from the cache or downloaded, checked either way. */
async function sourceFont(weight: string, expected: string): Promise<Buffer> {
  const file = `JetBrainsMonoNerdFont-${weight}.ttf`;
  const cached = join(CACHE_DIR, file);
  try {
    const data = await readFile(cached);
    if (sha256(data) === expected) return data;
  } catch {
    // Not cached yet.
  }
  const url = `${NERD_FONTS}/${weight}/${file}`;
  let lastError: unknown;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const res = await fetch(url, { signal: AbortSignal.timeout(60_000) });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = Buffer.from(await res.arrayBuffer());
      const actual = sha256(data);
      if (actual !== expected) {
        throw new Error(`sha256 ${actual} doesn't match ${expected}`);
      }
      await mkdir(CACHE_DIR, { recursive: true });
      await writeFile(cached, data);
      return data;
    } catch (error) {
      lastError = error;
    }
  }
  throw new Error(`Could not download ${url}`, { cause: lastError });
}

async function sourceText(dir: string): Promise<string> {
  const entries = await readdir(dir, { recursive: true, withFileTypes: true });
  const files = entries.filter(
    (e) => e.isFile() && /\.(astro|ts|mdx?|css)$/.test(e.name),
  );
  const texts = await Promise.all(
    files.map((e) => readFile(join(e.parentPath, e.name), "utf8")),
  );
  // `` and `\u{F07C}` escapes are glyphs too.
  return texts
    .join("\n")
    .replace(/\\u\{([0-9a-fA-F]{1,6})\}|\\u([0-9a-fA-F]{4})/g, (_, a, b) =>
      String.fromCodePoint(Number.parseInt(a ?? b, 16)),
    );
}

async function registryText(): Promise<string> {
  const { plugins } = await getRegistry();
  return plugins
    .flatMap((p) => [
      ...p.examples.flatMap((e) => [
        e.type ?? "",
        e.keys ?? "",
        e.does ?? "",
        outputText(e.output),
      ]),
      ...p.aliases.flatMap((a) => [a.name, a.description]),
      ...p.bins,
    ])
    .join("\n");
}

// Printable ASCII, plus the typography the old hand-made subset carried.
const base = `${Array.from({ length: 0x7f - 0x20 }, (_, i) =>
  String.fromCharCode(0x20 + i),
).join("")}\u00A0\u2018\u2019\u201A\u201B\u201C\u201D\u201E\u201F\u2026`;
const text = [base, await sourceText(join(ROOT, "src")), await registryText()]
  .join("")
  .replace(/[\p{Cc}]/gu, "");
const glyphs = [...new Set(text)].sort().join("");

await mkdir(OUT_DIR, { recursive: true });
for (const { weight, sha256: expected } of FONTS) {
  const subset = await subsetFont(await sourceFont(weight, expected), glyphs, {
    targetFormat: "woff2",
  });
  const out = join(OUT_DIR, `JetBrainsMonoNerdFont-${weight}.subset.woff2`);
  await writeFile(out, subset);
  console.log(
    `fonts: ${out.slice(ROOT.length + 1)} (${(subset.length / 1024).toFixed(1)} KB)`,
  );
}
console.log(`fonts: ${[...glyphs].length} characters requested`);
