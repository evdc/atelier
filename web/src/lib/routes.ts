// Routes are data; the app matches on them. Pure, so it can be tested.
//
//   #/                         all projects
//   #/waiting                  sessions waiting on you, across projects (home on a phone)
//   #/sessions                 every session, across projects
//   #/new                      start a session in a project chosen there
//   #/search?q=…               sessions that mention something, across projects
//   #/p/<project>/search?q=…   ... in one project
//   #/p/<project>              a project's sessions
//   #/p/<project>/new          start a session
//   #/p/<project>/tickets      the project's ticket board
//   #/p/<project>/tickets/<id> ... with that ticket's details open over it
//   #/p/<project>/s/<session>  one session
//   #/p/<project>/doc          the project's files (`?dir=` shows that folder)
//   #/p/<project>/doc/<path…>  one file (`?session=` reads it from that session's worktree; `?h=` scrolls to a heading;
//                              `?L=20-41` shows the file's source with those lines marked)

export type Route =
  | { name: "projects" }
  | { name: "waiting" }
  | { name: "all" }
  | { name: "new" }
  | { name: "search"; q: string; project?: string }
  | { name: "tickets"; project: string; ticket?: string }
  | { name: "docs"; project: string; dir?: string }
  | {
      name: "doc";
      project: string;
      path: string;
      session?: string;
      anchor?: string;
      lines?: [number, number];
    }
  | {
      name: "sessions";
      project: string;
      session?: string;
      creating?: boolean;
      at?: number;
    };

/** The phone's bottom bar. */
export type Tab = "waiting" | "projects" | "all";

export function parse(hash: string): Route {
  const [path = "", query] = hash.split("?", 2);
  const q = new URLSearchParams(query ?? "");
  const at = Number(q.get("at"));
  const parts = path
    .replace(/^#\/?/, "")
    .split("/")
    .filter(Boolean)
    .map(decodeURIComponent);
  if (parts[0] === "p" && parts[1]) {
    const project = parts[1];
    if (parts[2] === "s" && parts[3]) {
      return Number.isInteger(at) && at > 0
        ? { name: "sessions", project, session: parts[3], at }
        : { name: "sessions", project, session: parts[3] };
    }
    if (parts[2] === "tickets")
      return parts[3]
        ? { name: "tickets", project, ticket: parts[3] }
        : { name: "tickets", project };
    if (parts[2] === "doc") {
      if (parts.length < 4)
        return q.has("dir")
          ? { name: "docs", project, dir: q.get("dir")! }
          : { name: "docs", project };
      const r: Route = { name: "doc", project, path: parts.slice(3).join("/") };
      if (q.get("session")) r.session = q.get("session")!;
      if (q.get("h")) r.anchor = q.get("h")!;
      const l = /^(\d+)(?:-(\d+))?$/.exec(q.get("L") ?? "");
      if (l && Number(l[1]) >= 1)
        r.lines = [Number(l[1]), Math.max(Number(l[1]), Number(l[2] ?? l[1]))];
      return r;
    }
    if (parts[2] === "new")
      return { name: "sessions", project, creating: true };
    if (parts[2] === "search")
      return { name: "search", q: q.get("q") ?? "", project };
    return { name: "sessions", project };
  }
  if (parts[0] === "waiting") return { name: "waiting" };
  if (parts[0] === "sessions") return { name: "all" };
  if (parts[0] === "new") return { name: "new" };
  if (parts[0] === "search") return { name: "search", q: q.get("q") ?? "" };
  return { name: "projects" };
}

export function href(r: Route): string {
  if (r.name === "projects") return "#/";
  if (r.name === "waiting") return "#/waiting";
  if (r.name === "all") return "#/sessions";
  if (r.name === "new") return "#/new";
  if (r.name === "search") {
    const qs = r.q ? `?${new URLSearchParams({ q: r.q })}` : "";
    return `${r.project ? `#/p/${encodeURIComponent(r.project)}` : "#"}/search${qs}`;
  }
  const p = `#/p/${encodeURIComponent(r.project)}`;
  if (r.name === "tickets")
    return r.ticket
      ? `${p}/tickets/${encodeURIComponent(r.ticket)}`
      : `${p}/tickets`;
  if (r.name === "docs")
    return r.dir === undefined
      ? `${p}/doc`
      : `${p}/doc?${new URLSearchParams({ dir: r.dir })}`;
  if (r.name === "doc") {
    const q = new URLSearchParams();
    if (r.session) q.set("session", r.session);
    if (r.anchor) q.set("h", r.anchor);
    if (r.lines)
      q.set(
        "L",
        r.lines[0] === r.lines[1]
          ? `${r.lines[0]}`
          : `${r.lines[0]}-${r.lines[1]}`,
      );
    const qs = q.toString();
    return `${p}/doc/${r.path.split("/").map(encodeURIComponent).join("/")}${qs ? `?${qs}` : ""}`;
  }
  if (r.session)
    return `${p}/s/${encodeURIComponent(r.session)}${r.at ? `?at=${r.at}` : ""}`;
  if (r.creating) return `${p}/new`;
  return p;
}

/** Where a fresh launch lands: a phone opens on what needs you. An explicit
 *  hash (including `#/`, the Projects tab) is always kept. */
export function home(hash: string, narrow: boolean): Route {
  return narrow && hash.replace(/^#/, "") === ""
    ? { name: "waiting" }
    : parse(hash);
}

/** The bottom-bar tab a route belongs to; project screens keep the tab they were reached from. */
export function tabOf(r: Route, prev: Tab): Tab {
  if (r.name === "waiting") return "waiting";
  if (r.name === "all") return "all";
  if (r.name === "projects") return "projects";
  if (r.name === "new") return "all";
  return prev;
}

export const NARROW = "(max-width: 760px)";

/** The folder holding `path` (`""` for the root). */
export const parentDir = (path: string) =>
  path.slice(0, Math.max(path.lastIndexOf("/"), 0));
