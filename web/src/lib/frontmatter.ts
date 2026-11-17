// Line edits to a Markdown file's front matter and checklist, mirroring `set_status` and `checks` in
// crates/atelier-server/src/views/tickets.rs. Not a parser: display uses the server's parsed rows. An edit
// changes only the line it is about, so a diff (and a three-way merge) sees one line.

const BOM = "\u{feff}";
const eol = (l: string) => (l.endsWith("\r\n") ? "\r\n" : l.endsWith("\n") ? "\n" : "");
const bare = (l: string) => l.slice(0, l.length - eol(l).length);
const splitLines = (s: string) => s.match(/[^\n]*\n|[^\n]+/g) ?? [];

/** Index of the closing `---` line, or -1 when there's no (closed) front matter. */
function closeAt(lines: string[]): number {
  if (bare(lines[0] ?? "") !== "---") return -1;
  for (let i = 1; i < lines.length; i++) if (bare(lines[i]!).trimEnd() === "---") return i;
  return -1;
}

/** A scalar the server's parser reads back unchanged: bare when that's safe, double-quoted otherwise. */
function scalar(v: string): string {
  const safe = v !== "" && v === v.trim() && !/["'[\]#:,\\]/.test(v);
  return safe ? v : `"${v.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

/** `text` with front-matter `key` set. Keeps the line's indentation, key and line ending; inserts after
 *  `title:` (or at the end of the front matter) when absent. Throws without front matter. */
export function setField(text: string, key: string, value: string | string[]): string {
  const bom = text.startsWith(BOM) ? BOM : "";
  const lines = splitLines(bom ? text.slice(1) : text);
  const close = closeAt(lines);
  if (close < 0) throw new Error(`There is no front matter to hold \`${key}\``);
  const rendered = Array.isArray(value) ? `[${value.map(scalar).join(", ")}]` : scalar(value);
  let keyAt = -1;
  let titleAt = -1;
  for (let i = 1; i < close; i++) {
    const colon = lines[i]!.indexOf(":");
    if (colon < 0) continue;
    const k = lines[i]!.slice(0, colon).trim();
    if (k === key) keyAt = i;
    else if (k === "title" && titleAt < 0) titleAt = i;
  }
  if (keyAt >= 0) {
    const l = lines[keyAt]!;
    lines[keyAt] = `${l.slice(0, l.indexOf(":"))}: ${rendered}${eol(l)}`;
  } else {
    lines.splice(titleAt < 0 ? close : titleAt + 1, 0, `${key}: ${rendered}${eol(lines[0]!) || "\n"}`);
  }
  return bom + lines.join("");
}

/** A task item's line: any list marker marked renders tasks for (`-`, `*`, `+`, `1.`, `1)`). */
const TASK = /^(\s*(?:[-*+]|\d+[.)]))[ \t]+\[([ xX])\]/;

/** Line indices of the task items in the body, outside code fences, in document order. */
function taskLines(lines: string[]): number[] {
  const close = closeAt(lines);
  const out: number[] = [];
  let fence = "";
  for (let i = close + 1; i < lines.length; i++) {
    const f = /^\s*(`{3,}|~{3,})/.exec(lines[i]!)?.[1];
    if (f) fence = !fence ? f : f[0] === fence[0] && f.length >= fence.length ? "" : fence;
    else if (!fence && TASK.test(lines[i]!)) out.push(i);
  }
  return out;
}

/** The text of an item's line, after the checkbox. */
const itemText = (line: string) => bare(line).replace(TASK, "").trim();

/** `text` with the `index`-th task item flipped, or `null` if there isn't one or its text isn't `expect` (the file
 *  changed under the click). Counting is the server's, except that fenced code is skipped, as it isn't rendered. */
export function toggleCheck(text: string, index: number, expect: string): string | null {
  const bom = text.startsWith(BOM) ? BOM : "";
  const lines = splitLines(bom ? text.slice(1) : text);
  const at = taskLines(lines)[index];
  if (at === undefined || itemText(lines[at]!) !== expect.trim()) return null;
  lines[at] = lines[at]!.replace(TASK, (_, lead: string, m: string) => `${lead} [${m === " " ? "x" : " "}]`);
  return bom + lines.join("");
}

/** The front matter as `key`/raw-value pairs for display, and the Markdown after it. Text with no (closed) front
 *  matter is all body. */
export function split(text: string): { fields: [string, string][]; body: string } {
  const t = text.startsWith(BOM) ? text.slice(1) : text;
  const lines = splitLines(t);
  const close = closeAt(lines);
  if (close < 0) return { fields: [], body: t };
  const fields: [string, string][] = [];
  for (const l of lines.slice(1, close)) {
    const colon = l.indexOf(":");
    if (colon > 0) fields.push([l.slice(0, colon).trim(), bare(l).slice(colon + 1).trim()]);
  }
  return { fields, body: lines.slice(close + 1).join("") };
}
