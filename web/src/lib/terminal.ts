// The terminal drawer: where it applies, which shell is in front, how tall it is. Pure apart from the signals.

import { createSignal } from "solid-js";
import type { TermRow } from "../gen/TermRow";
import type { Route } from "./routes";

/** Where a terminal runs: the project checkout, or a session's worktree. */
export interface TermScope {
  project: string;
  session?: string;
}

/** A session's views get its worktree; any other view of a project gets the checkout; the rest have none. */
export function termScope(r: Route): TermScope | null {
  switch (r.name) {
    case "sessions":
      return r.session ? { project: r.project, session: r.session } : { project: r.project };
    case "doc":
      return r.session ? { project: r.project, session: r.session } : { project: r.project };
    case "tickets":
    case "docs":
      return { project: r.project };
    default:
      return null;
  }
}

export const scopeKey = (s: TermScope) => (s.session ? `s:${s.session}` : `p:${s.project}`);

export const inScope = (t: TermRow, s: TermScope) =>
  t.project === s.project && (s.session ? t.session === s.session : !t.session);

/** Tab labels: the foreground program, numbered when two would read the same ("zsh", "zsh 2"). Rows in tab order. */
export function labels(rows: TermRow[]): string[] {
  const seen = new Map<string, number>();
  return rows.map((r) => {
    const n = (seen.get(r.title) ?? 0) + 1;
    seen.set(r.title, n);
    return n === 1 ? r.title : `${r.title} ${n}`;
  });
}

/** Which tab to show: the one picked, if it's still there; else the newest. */
export function pick(rows: TermRow[], picked: number | undefined): TermRow | undefined {
  return rows.find((r) => r.id === picked) ?? rows[rows.length - 1];
}

// ── drawer state, remembered across restarts ────────────────────────────────

const OPEN = "atelier.term";
const HEIGHT = "atelier.termh";
export const TERM_MIN = 120;

const stored = (k: string) => {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
};
const store = (k: string, v: string) => {
  try {
    localStorage.setItem(k, v);
  } catch {
    // storage unavailable: still works for this run
  }
};

export const [termOpen, setOpen] = createSignal(stored(OPEN) === "open");
export const setTermOpen = (v: boolean) => {
  setOpen(v);
  store(OPEN, v ? "open" : "closed");
};

export const [termHeight, setHeight] = createSignal(Math.max(TERM_MIN, Number(stored(HEIGHT)) || 280));
/** Clamped so the view above keeps a usable height. */
export const setTermHeight = (h: number, room: number) =>
  setHeight(Math.round(Math.max(TERM_MIN, Math.min(h, room - 160))));
export const saveTermHeight = () => store(HEIGHT, String(termHeight()));

/** The tab in front, per scope, for this run. */
const [picked, setPicked] = createSignal<Record<string, number>>({});
export const pickedIn = (s: TermScope) => picked()[scopeKey(s)];
export const pickIn = (s: TermScope, id: number) => setPicked((p) => ({ ...p, [scopeKey(s)]: id }));
