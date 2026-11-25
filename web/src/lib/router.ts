// A tiny hash router: the current route as a signal. Routes themselves live in routes.ts.

import { createSignal } from "solid-js";
import { home, href, NARROW, parentDir, parse, tabOf, type Route, type Tab } from "./routes";

export { href, NARROW, parentDir, type Route, type Tab };

const initial = home(location.hash, matchMedia(NARROW).matches);
if (initial.name === "waiting" && !location.hash) history.replaceState(null, "", href(initial));

// Each history entry records its depth within this app, so "back" never leaves it.
const depth = () => (history.state as { d?: number } | null)?.d ?? 0;

const [route, setRoute] = createSignal<Route>(initial);
const [tab, setTab] = createSignal<Tab>(tabOf(initial, "projects"));
let at = depth();
let replacing = false;
window.addEventListener("hashchange", () => {
  // A fresh entry has no state yet: it is one deeper than where we were (or as deep, if it replaced it).
  if (history.state?.d == null) history.replaceState({ d: replacing ? at : at + 1 }, "");
  replacing = false;
  at = depth();
  const r = parse(location.hash);
  setRoute(r);
  setTab((t) => tabOf(r, t));
});

export { route, tab };

export function go(r: Route) {
  location.hash = href(r);
}

/** Like `go`, but in place of the current history entry (e.g. each keystroke of a search). */
export function replace(r: Route) {
  const next = href(r);
  if (next === location.hash || (next === "#/" && !location.hash)) return;
  replacing = true;
  location.replace(next);
}

/** Back from a detail screen: the previous page if we came from one, else the list it belongs to. */
export function back() {
  if (depth() > 0) return history.back();
  const r = route();
  // Up a level: a file goes to its folder, a folder to the tree.
  if (r.name === "doc") return go({ name: "docs", project: r.project, dir: parentDir(r.path) });
  if (r.name === "docs" && r.dir !== undefined) return go({ name: "docs", project: r.project });
  go(r.name === "sessions" && (r.session || r.creating) ? { name: "sessions", project: r.project } : { name: tab() });
}
