// Paths of documents, relative to a project root. Pure.

/** Where a relative link in the document at `from` points: a root-relative path and the `#anchor`, or `null` if it
 *  climbs out of the project. `/x.md` is taken from the root. */
export function resolveLink(
  from: string,
  href: string,
): { path: string; anchor?: string } | null {
  const hash = href.indexOf("#");
  const target = hash < 0 ? href : href.slice(0, hash);
  let anchor: string | undefined;
  if (hash >= 0 && hash < href.length - 1)
    anchor = safeDecode(href.slice(hash + 1));
  const out = target.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const seg of safeDecode(target).split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (!out.length) return null;
      out.pop();
    } else out.push(seg);
  }
  return out.length
    ? anchor
      ? { path: out.join("/"), anchor }
      : { path: out.join("/") }
    : null;
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Whether `path` is a mirrored file (live and writable) rather than a snapshot. */
export const isLive = (path: string, session?: string) =>
  !session && path.startsWith(".atelier/");

export const isMarkdown = (path: string) => /\.md$/i.test(path);

/** Groups paths by folder (`""` is the root), folders and files sorted. */
export function byFolder(paths: string[]): [string, string[]][] {
  const m = new Map<string, string[]>();
  for (const p of [...paths].sort()) {
    const i = p.lastIndexOf("/");
    const dir = i < 0 ? "" : p.slice(0, i);
    m.set(dir, [...(m.get(dir) ?? []), p]);
  }
  return [...m].sort(([a], [b]) =>
    a === "" ? -1 : b === "" ? 1 : a < b ? -1 : a > b ? 1 : 0,
  );
}

/** One line of the file tree. */
export type FileRow = {
  path: string;
  name: string;
  depth: number;
  dir: boolean;
  open: boolean;
};

/** Folder → its child folders and files (paths, sorted), from a flat list of file paths. */
export type Tree = Map<string, { dirs: string[]; files: string[] }>;

export function buildTree(paths: string[]): Tree {
  const t: Tree = new Map([["", { dirs: [], files: [] }]]);
  const node = (d: string) => {
    let n = t.get(d);
    if (!n) t.set(d, (n = { dirs: [], files: [] }));
    return n;
  };
  for (const p of [...new Set(paths)].sort()) {
    const parts = p.split("/");
    for (let i = 1; i < parts.length; i++) {
      const dir = parts.slice(0, i).join("/");
      if (!t.has(dir)) node(parts.slice(0, i - 1).join("/")).dirs.push(dir);
      node(dir);
    }
    node(parts.slice(0, -1).join("/")).files.push(p);
  }
  for (const n of t.values()) n.dirs.sort();
  return t;
}

/** The tree's visible lines: folders before files, the children of `open` folders shown. */
export function treeRows(t: Tree, open: ReadonlySet<string>): FileRow[] {
  const out: FileRow[] = [];
  const name = (p: string) => p.slice(p.lastIndexOf("/") + 1);
  const walk = (dir: string, depth: number) => {
    const n = t.get(dir);
    if (!n) return;
    for (const d of n.dirs) {
      const o = open.has(d);
      out.push({ path: d, name: name(d), depth, dir: true, open: o });
      if (o) walk(d, depth + 1);
    }
    for (const f of n.files)
      out.push({ path: f, name: name(f), depth, dir: false, open: false });
  };
  walk("", 0);
  return out;
}

/** `[start, end)` offsets of lines `from` to `to` (1-based, inclusive) in `text`, end past the last one's newline.
 *  Lines past the end are clamped to it. */
export function lineSpan(
  text: string,
  from: number,
  to: number,
): [number, number] {
  const lineStart = (line: number) => {
    let i = 0;
    for (let n = 1; n < line; n++) {
      const j = text.indexOf("\n", i);
      if (j < 0) return text.length;
      i = j + 1;
    }
    return i;
  };
  const start = lineStart(from);
  const nl = text.indexOf("\n", lineStart(to));
  return [start, nl < 0 ? text.length : nl + 1];
}
