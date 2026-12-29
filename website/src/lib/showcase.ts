/**
 * Showcase output markup, as goatty-plugin defines it (`showcase.rs`):
 * the 16 ANSI color names (`<red>`, `<bright-blue>`), `<b> <dim> <i> <u>`,
 * and `&lt; &gt; &amp;`. The registry checks it strictly; this reader is
 * lenient like goatty's own galleries, so a tag it doesn't know shows as
 * the text it is instead of failing the build.
 *
 * The result is plain data (lines of styled spans), and `outputHtml` turns
 * it into escaped spans with classes, never raw HTML from the registry.
 */

/** The 8 color names; `bright-<name>` adds 8. */
const COLORS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
] as const;

export interface Style {
  /** An ANSI color, 0–15; undefined: the terminal's foreground. */
  color?: number;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
}

export interface Span {
  text: string;
  style: Style;
}

export type Line = Span[];

type Tag =
  | { kind: "color"; color: number }
  | { kind: "bold" | "dim" | "italic" | "underline" };

function colorIndex(name: string): number | undefined {
  const bright = name.startsWith("bright-");
  const base = bright ? name.slice("bright-".length) : name;
  const i = (COLORS as readonly string[]).indexOf(base);
  return i === -1 ? undefined : i + (bright ? 8 : 0);
}

function parseTag(name: string): Tag | undefined {
  switch (name) {
    case "b":
      return { kind: "bold" };
    case "dim":
      return { kind: "dim" };
    case "i":
      return { kind: "italic" };
    case "u":
      return { kind: "underline" };
  }
  const color = colorIndex(name);
  return color === undefined ? undefined : { kind: "color", color };
}

function styleOf(stack: { tag: Tag }[]): Style {
  const style: Style = {};
  for (const { tag } of stack) {
    if (tag.kind === "color") style.color = tag.color;
    else if (tag.kind === "bold") style.bold = true;
    else if (tag.kind === "dim") style.dim = true;
    else if (tag.kind === "italic") style.italic = true;
    else style.underline = true;
  }
  return style;
}

const sameStyle = (a: Style, b: Style) =>
  a.color === b.color &&
  !!a.bold === !!b.bold &&
  !!a.dim === !!b.dim &&
  !!a.italic === !!b.italic &&
  !!a.underline === !!b.underline;

const ENTITIES: [string, string][] = [
  ["&lt;", "<"],
  ["&gt;", ">"],
  ["&amp;", "&"],
];

/**
 * Parse output markup for display. Unknown tags, stray `<`, `>` or `&` show
 * as text; a closing tag closes up to its opening tag; open tags close at
 * the end. One trailing newline (TOML's `"""` adds one) is dropped.
 */
export function parseMarkup(source: string): Line[] {
  const s = source.endsWith("\n") ? source.slice(0, -1) : source;
  const lines: Line[] = [[]];
  const stack: { tag: Tag; name: string }[] = [];
  let text = "";

  const flush = () => {
    if (!text) return;
    const style = styleOf(stack);
    const line = lines[lines.length - 1];
    const last = line.at(-1);
    if (last && sameStyle(last.style, style)) last.text += text;
    else line.push({ text, style });
    text = "";
  };

  let i = 0;
  while (i < s.length) {
    const c = s[i];
    if (c === "\n") {
      flush();
      lines.push([]);
      i++;
      continue;
    }
    if (c === "<") {
      const end = s.indexOf(">", i + 1);
      const raw = end === -1 ? undefined : s.slice(i + 1, end);
      const closing = raw?.startsWith("/") ?? false;
      const name = closing ? raw?.slice(1) : raw;
      const tag = name === undefined ? undefined : parseTag(name);
      if (raw === undefined || name === undefined || !tag) {
        text += "<";
        i++;
        continue;
      }
      flush();
      if (closing) {
        const open = stack.findLastIndex((entry) => entry.name === name);
        if (open !== -1) stack.length = open;
      } else {
        stack.push({ tag, name });
      }
      i = end + 1;
      continue;
    }
    if (c === "&") {
      const entity = ENTITIES.find(([e]) => s.startsWith(e, i));
      if (entity) {
        text += entity[1];
        i += entity[0].length;
      } else {
        text += "&";
        i++;
      }
      continue;
    }
    // Whole code points, so astral glyphs stay intact.
    const ch = String.fromCodePoint(s.codePointAt(i) ?? 0);
    text += ch;
    i += ch.length;
  }
  flush();
  return lines;
}

/** Escape text for use inside HTML. */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/** Box drawing, U+2500–U+257F. */
const BOX = /[\u2500-\u257F]/g;

/**
 * Each box-drawing character in its own `ansi-box` span, which the gallery
 * fits to one cell (global.css). Takes escaped text; the entities it adds
 * are ASCII, so they never match.
 */
function boxHtml(escaped: string): string {
  return escaped.replace(BOX, (ch) => `<span class="ansi-box">${ch}</span>`);
}

/**
 * A span as HTML: escaped text in a `<span>` whose classes pick the color
 * (`ansi-c0` … `ansi-c15`, styled in global.css) and the text style.
 */
function spanHtml({ text, style }: Span): string {
  const classes = [
    style.color !== undefined && `ansi-c${style.color}`,
    style.bold && "ansi-b",
    style.dim && "ansi-dim",
    style.italic && "ansi-i",
    style.underline && "ansi-u",
  ].filter(Boolean);
  const escaped = boxHtml(escapeHtml(text));
  return classes.length
    ? `<span class="${classes.join(" ")}">${escaped}</span>`
    : escaped;
}

/** Output lines as HTML, one line per `\n`, for a `white-space: pre` box. */
export function outputHtml(lines: Line[]): string {
  return lines.map((line) => line.map(spanHtml).join("")).join("\n");
}

/** Every character in the output's text, for the font subset. */
export function outputText(lines: Line[]): string {
  return lines.map((line) => line.map((span) => span.text).join("")).join("\n");
}
