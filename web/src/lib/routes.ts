// Routes are data; the app matches on them. Pure, so it can be tested.
//
//   #/                         all projects
//   #/waiting                  sessions waiting on you, across projects (home on a phone)
//   #/sessions                 every session, across projects
//   #/new                      start a session in a project chosen there
//   #/p/<project>              a project's sessions
//   #/p/<project>/new          start a session
//   #/p/<project>/tickets      the project's ticket board
//   #/p/<project>/tickets/<id> ... with that ticket's details open over it
//   #/p/<project>/s/<session>  one session

export type Route =
  | { name: "projects" }
  | { name: "waiting" }
  | { name: "all" }
  | { name: "new" }
  | { name: "tickets"; project: string; ticket?: string }
  | { name: "sessions"; project: string; session?: string; creating?: boolean; at?: number };

/** The phone's bottom bar. */
export type Tab = "waiting" | "projects" | "all";

export function parse(hash: string): Route {
  const [path = "", query] = hash.split("?", 2);
  const at = Number(new URLSearchParams(query ?? "").get("at"));
  const parts = path.replace(/^#\/?/, "").split("/").filter(Boolean).map(decodeURIComponent);
  if (parts[0] === "p" && parts[1]) {
    const project = parts[1];
    if (parts[2] === "s" && parts[3]) {
      return Number.isInteger(at) && at > 0
        ? { name: "sessions", project, session: parts[3], at }
        : { name: "sessions", project, session: parts[3] };
    }
    if (parts[2] === "tickets") return parts[3] ? { name: "tickets", project, ticket: parts[3] } : { name: "tickets", project };
    if (parts[2] === "new") return { name: "sessions", project, creating: true };
    return { name: "sessions", project };
  }
  if (parts[0] === "waiting") return { name: "waiting" };
  if (parts[0] === "sessions") return { name: "all" };
  if (parts[0] === "new") return { name: "new" };
  return { name: "projects" };
}

export function href(r: Route): string {
  if (r.name === "projects") return "#/";
  if (r.name === "waiting") return "#/waiting";
  if (r.name === "all") return "#/sessions";
  if (r.name === "new") return "#/new";
  const p = `#/p/${encodeURIComponent(r.project)}`;
  if (r.name === "tickets") return r.ticket ? `${p}/tickets/${encodeURIComponent(r.ticket)}` : `${p}/tickets`;
  if (r.session) return `${p}/s/${encodeURIComponent(r.session)}${r.at ? `?at=${r.at}` : ""}`;
  if (r.creating) return `${p}/new`;
  return p;
}

/** Where a fresh launch lands: a phone opens on what needs you. An explicit
 *  hash (including `#/`, the Projects tab) is always kept. */
export function home(hash: string, narrow: boolean): Route {
  return narrow && hash.replace(/^#/, "") === "" ? { name: "waiting" } : parse(hash);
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
