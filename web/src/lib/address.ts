// `at://` addresses (crates/atelier-core/src/address.rs; keep the two in step): where they go in the app, and
// the item keys the `links` view is scoped by.
//
//   at://ticket/AT-45     at://doc/DESIGN.md#heading     at://code/src/lib.rs#L20-41
//   at://session/<id>#123 at://commit/4be81a
//
// Tickets, files and commits resolve in the project of the text that names them; session ids are global.

import type { Route } from "./routes";

export const SCHEME = "at://";

export type Address =
  | { kind: "ticket"; id: string }
  | { kind: "file"; path: string; lines?: [number, number]; anchor?: string }
  | { kind: "session"; id: string; seq?: number }
  | { kind: "commit"; sha: string };

const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

export function parseAddress(s: string): Address | null {
  if (!s.startsWith(SCHEME)) return null;
  const rest = s.slice(SCHEME.length);
  const slash = rest.indexOf("/");
  if (slash < 0) return null;
  const kind = rest.slice(0, slash);
  const after = rest.slice(slash + 1);
  const h = after.indexOf("#");
  const frag = h < 0 ? undefined : after.slice(h + 1);
  let body: string;
  try {
    body = decodeURIComponent(h < 0 ? after : after.slice(0, h));
  } catch {
    return null;
  }
  if (kind === "ticket")
    return frag === undefined && NAME.test(body)
      ? { kind: "ticket", id: body }
      : null;
  if (kind === "doc" || kind === "code") {
    if (!isPath(body)) return null;
    if (!frag) return { kind: "file", path: body };
    const l = /^L(\d+)(?:-L?(\d+))?$/.exec(frag);
    if (l) {
      const a = Number(l[1]);
      const b = Number(l[2] ?? l[1]);
      if (a >= 1 && b >= 1)
        return {
          kind: "file",
          path: body,
          lines: [Math.min(a, b), Math.max(a, b)],
        };
    }
    return { kind: "file", path: body, anchor: frag };
  }
  if (kind === "session") {
    if (!NAME.test(body)) return null;
    if (!frag) return { kind: "session", id: body };
    const n = /^m?(\d+)$/.exec(frag);
    return n && Number(n[1]) > 0
      ? { kind: "session", id: body, seq: Number(n[1]) }
      : null;
  }
  if (kind === "commit")
    return frag === undefined && /^[0-9a-f]{4,}$/i.test(body)
      ? { kind: "commit", sha: body.toLowerCase() }
      : null;
  return null;
}

function isPath(p: string): boolean {
  return (
    p.length > 0 &&
    p.length <= 1024 &&
    !p.startsWith("/") &&
    !p.includes("\\") &&
    !p.includes("\0") &&
    p.split("/").every((s) => s !== "" && s !== "." && s !== "..")
  );
}

const enc = (p: string) =>
  p.replace(/[\s%#"'`<>()[\]{}|]/gu, (c) =>
    encodeURIComponent(c).replace(
      /[!'()*]/g,
      (x) => `%${x.charCodeAt(0).toString(16).toUpperCase()}`,
    ),
  );

export function formatAddress(a: Address): string {
  switch (a.kind) {
    case "ticket":
      return `${SCHEME}ticket/${a.id}`;
    case "file":
      if (a.lines)
        return `${SCHEME}code/${enc(a.path)}#L${a.lines[0]}${a.lines[1] === a.lines[0] ? "" : `-${a.lines[1]}`}`;
      return `${SCHEME}doc/${enc(a.path)}${a.anchor ? `#${a.anchor}` : ""}`;
    case "session":
      return `${SCHEME}session/${a.id}${a.seq ? `#${a.seq}` : ""}`;
    case "commit":
      return `${SCHEME}commit/${a.sha}`;
  }
}

export const ticketOfPath = (path: string) => {
  const m = /^\.atelier\/tickets\/([^/]+)\.md$/.exec(path);
  return m && NAME.test(m[1]!) && m[1] !== "README" ? m[1]! : null;
};

/** The key backlinks are gathered under (and the `links` view's scope). `project`: where the address was written. */
export function itemOf(a: Address, project: string): string {
  switch (a.kind) {
    case "ticket":
      return `p/${project}/ticket/${a.id}`;
    case "file": {
      const t = ticketOfPath(a.path);
      return t ? `p/${project}/ticket/${t}` : `p/${project}/file/${a.path}`;
    }
    case "session":
      return `s/${a.id}`;
    case "commit":
      return `p/${project}/commit/${a.sha}`;
  }
}

/** Where following an address goes. `projectOf` finds a session's project; `null` when it can't be shown. */
export function routeOf(
  a: Address,
  project: string,
  projectOf: (session: string) => string | undefined,
): Route | null {
  switch (a.kind) {
    case "ticket":
      return { name: "tickets", project, ticket: a.id };
    case "file": {
      const t = ticketOfPath(a.path);
      // A comment on a ticket opens the ticket's file, where comments are shown.
      if (t && !a.lines && !a.anchor?.startsWith("comment-"))
        return { name: "tickets", project, ticket: t };
      const r: Route = { name: "doc", project, path: a.path };
      if (a.anchor) r.anchor = a.anchor;
      if (a.lines) r.lines = a.lines;
      return r;
    }
    case "session": {
      const p = projectOf(a.id);
      if (!p) return null;
      return a.seq
        ? { name: "sessions", project: p, session: a.id, at: a.seq }
        : { name: "sessions", project: p, session: a.id };
    }
    case "commit":
      return null;
  }
}

/** Short text for a chip: `AT-45`, `lib.rs:20–41`, `DESIGN.md § heading`, `session 01a2…`, `commit 4be81a`. */
export function labelOf(
  a: Address,
  sessionTitle?: (id: string) => string | undefined,
): string {
  switch (a.kind) {
    case "ticket":
      return a.id;
    case "file": {
      const t = ticketOfPath(a.path);
      const name = t ?? a.path.slice(a.path.lastIndexOf("/") + 1);
      if (a.lines)
        return `${name}:${a.lines[0]}${a.lines[1] === a.lines[0] ? "" : `–${a.lines[1]}`}`;
      const c = /^comment-(\d+)$/.exec(a.anchor ?? "");
      if (c) return `comment #${c[1]} on ${name}`;
      return a.anchor ? `${name} § ${a.anchor.replace(/-/g, " ")}` : name;
    }
    case "session": {
      const t = sessionTitle?.(a.id);
      const base = t
        ? `“${t.length > 48 ? `${t.slice(0, 47)}…` : t}”`
        : `session ${a.id.slice(0, 8)}`;
      return a.seq ? `${base} #${a.seq}` : base;
    }
    case "commit":
      return `commit ${a.sha.slice(0, 7)}`;
  }
}

/** Every address in `text`, as `[start, end, address]`. Ends like the server's `find_all`. */
export function findAll(text: string): [number, number, Address][] {
  const out: [number, number, Address][] = [];
  let from = 0;
  for (;;) {
    const start = text.indexOf(SCHEME, from);
    if (start < 0) return out;
    const tail = text.slice(start);
    let end = tail.search(/[\s"'`<>()[\]{}|]/u);
    if (end < 0) end = tail.length;
    while (end > SCHEME.length && /[.,;:!?]$/.test(tail.slice(0, end))) end--;
    const a = parseAddress(tail.slice(0, end));
    if (a) out.push([start, start + end, a]);
    from = start + Math.max(end, SCHEME.length);
  }
}

/** How a link reads from each end: `[from src, from dst]`. */
export const REL: Record<string, [string, string]> = {
  mentions: ["mentions", "mentioned in"],
  "spawned-by": ["spawned by", "spawned"],
  "branched-from": ["branched from", "branched into"],
  shares: ["reads the worktree of", "worktree read by"],
  "works-on": ["works on", "worked on in"],
  "depends-on": ["depends on", "needed by"],
  messaged: ["messaged", "message from"],
};

export const relText = (rel: string, outgoing: boolean) =>
  REL[rel]?.[outgoing ? 0 : 1] ?? rel;
