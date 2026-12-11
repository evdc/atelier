// Comment threads on a file (the `comments` view): grouping, and placing them in the margin. Pure.

import type { CommentRow } from "../gen/CommentRow";

export interface Thread {
  root: CommentRow;
  replies: CommentRow[];
}

/** Threads in the order they were started, each with its replies oldest first. Orphans (a reply whose first
 *  comment the view doesn't have yet) wait for it. */
export function threadsOf(rows: CommentRow[]): Thread[] {
  const by = new Map<number, Thread>();
  const sorted = [...rows].sort((a, b) => a.id - b.id);
  for (const r of sorted) if (r.id === r.thread) by.set(r.id, { root: r, replies: [] });
  for (const r of sorted) if (r.id !== r.thread) by.get(r.thread)?.replies.push(r);
  return [...by.values()];
}

/** The thread holding comment `id`. */
export const threadOf = (threads: Thread[], id: number) =>
  threads.find((t) => t.root.id === id || t.replies.some((r) => r.id === id));

/** `#comment-12` (in an `at://doc/…` address) → 12. */
export function commentAnchor(anchor: string | undefined): number | undefined {
  const m = /^comment-(\d+)$/.exec(anchor ?? "");
  return m ? Number(m[1]) : undefined;
}

/** Tops for margin cards that want to sit at `want` (in order down the page) with these heights, so none overlap.
 *  `pin`: the index of a card that should sit exactly at its place (the one being read); the others make way. */
export function stack(want: number[], heights: number[], gap: number, pin = -1): number[] {
  const tops = want.slice();
  const from = pin >= 0 ? pin : 0;
  for (let i = from + 1; i < tops.length; i++) tops[i] = Math.max(tops[i]!, tops[i - 1]! + heights[i - 1]! + gap);
  for (let i = from - 1; i >= 0; i--) tops[i] = Math.min(tops[i]!, tops[i + 1]! - heights[i]! - gap);
  // Pushed up past the top: let the run start at the top and flow down instead.
  if (tops[0]! < 0) {
    tops[0] = 0;
    for (let i = 1; i < tops.length; i++) tops[i] = Math.max(tops[i]!, tops[i - 1]! + heights[i - 1]! + gap);
  }
  return tops;
}

/** 1-based lines that `[start, end)` of `text` covers. */
export function linesOf(text: string, start: number, end: number): [number, number] {
  const line = (at: number) => {
    let n = 1;
    for (let i = text.indexOf("\n"); i >= 0 && i < at; i = text.indexOf("\n", i + 1)) n++;
    return n;
  };
  return [line(start), line(Math.max(start, end - 1))];
}

/** Who wrote a comment, for its byline. */
export function authorOf(actor: string, sessionTitle: (id: string) => string | undefined): string {
  if (actor === "user") return "You";
  if (actor.startsWith("agent:")) {
    const id = actor.slice(6);
    return sessionTitle(id) ?? `session ${id.slice(0, 8)}`;
  }
  return actor === "atelier" ? "Atelier" : actor;
}
