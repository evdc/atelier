// Paths of documents, relative to a project root. Pure.

/** Where a relative link in the document at `from` points: a root-relative path and the `#anchor`, or `null` if it
 *  climbs out of the project. `/x.md` is taken from the root. */
export function resolveLink(from: string, href: string): { path: string; anchor?: string } | null {
  const hash = href.indexOf("#");
  const target = hash < 0 ? href : href.slice(0, hash);
  let anchor: string | undefined;
  if (hash >= 0 && hash < href.length - 1) anchor = safeDecode(href.slice(hash + 1));
  const out = target.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const seg of safeDecode(target).split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (!out.length) return null;
      out.pop();
    } else out.push(seg);
  }
  return out.length ? (anchor ? { path: out.join("/"), anchor } : { path: out.join("/") }) : null;
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Whether `path` is a mirrored file (live and writable) rather than a snapshot. */
export const isLive = (path: string, session?: string) => !session && path.startsWith(".atelier/");

export const isMarkdown = (path: string) => /\.md$/i.test(path);

/** Groups paths by folder (`""` is the root), folders and files sorted. */
export function byFolder(paths: string[]): [string, string[]][] {
  const m = new Map<string, string[]>();
  for (const p of [...paths].sort()) {
    const i = p.lastIndexOf("/");
    const dir = i < 0 ? "" : p.slice(0, i);
    m.set(dir, [...(m.get(dir) ?? []), p]);
  }
  return [...m].sort(([a], [b]) => (a === "" ? -1 : b === "" ? 1 : a < b ? -1 : a > b ? 1 : 0));
}
