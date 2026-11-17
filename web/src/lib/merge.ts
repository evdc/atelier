// Line-based three-way merge. Our own, because the one thing we need (merge an edit of a few lines into a file
// an agent changed meanwhile) is small, and the alternatives are bigger than this file.

/** Lines `[from, to)` of the base text that both sides changed, differently. */
export interface Range {
  from: number;
  to: number;
}
export type Merged = { text: string } | { conflicts: Range[] };

const MAX_CELLS = 1_000_000;

/** A side's change: base lines `[from, to)` become `lines`. */
interface Hunk {
  from: number;
  to: number;
  lines: string[];
}

/** Lines with their line endings kept, so joining gives the text back exactly. */
export const lines = (s: string): string[] => s.match(/[^\n]*\n|[^\n]+/g) ?? [];

/** The changes that turn `a` into `b`, as hunks over `a`'s lines (LCS of what's between the common ends). */
function diff(a: string[], b: string[]): Hunk[] {
  let lo = 0;
  while (lo < a.length && lo < b.length && a[lo] === b[lo]) lo++;
  let ea = a.length;
  let eb = b.length;
  while (ea > lo && eb > lo && a[ea - 1] === b[eb - 1]) (ea--, eb--);
  const n = ea - lo;
  const m = eb - lo;
  if (!n || !m) return n || m ? [{ from: lo, to: ea, lines: b.slice(lo, eb) }] : [];
  // The table is n·m cells. Past a cap, call the whole middle one change: coarser (it conflicts if both sides touched
  // it) but never wrong, and it can't stall the page. A Myers diff would lift the cap.
  if ((n + 1) * (m + 1) > MAX_CELLS) return [{ from: lo, to: ea, lines: b.slice(lo, eb) }];
  // len[i][j]: LCS length of a[lo+i..ea) and b[lo+j..eb).
  const w = m + 1;
  const len = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--)
      len[i * w + j] = a[lo + i] === b[lo + j] ? len[(i + 1) * w + j + 1]! + 1 : Math.max(len[(i + 1) * w + j]!, len[i * w + j + 1]!);
  const out: Hunk[] = [];
  let i = 0;
  let j = 0;
  let open: Hunk | null = null;
  const flush = () => open && (out.push(open), (open = null));
  while (i < n || j < m) {
    if (i < n && j < m && a[lo + i] === b[lo + j]) {
      flush();
      i++;
      j++;
    } else {
      open ??= { from: lo + i, to: lo + i, lines: [] };
      if (j < m && (i === n || len[i * w + j + 1]! >= len[(i + 1) * w + j]!)) open.lines.push(b[lo + j++]!);
      else (i++, open.to++);
    }
  }
  flush();
  return out;
}

/** `base[from, to)` with the hunks (all inside it, in order) applied. */
function apply(base: string[], from: number, to: number, hunks: Hunk[]): string[] {
  const out: string[] = [];
  let at = from;
  for (const h of hunks) {
    out.push(...base.slice(at, h.from), ...h.lines);
    at = h.to;
  }
  return out.concat(base.slice(at, to));
}

/** Whether two hunks (of different sides) touch the same base lines. Neighbours don't: changing line 3 on one side
 *  and line 4 on the other is two edits, not one. Two insertions at one point do. */
const clash = (a: Hunk, b: Hunk) =>
  a.from < b.to && b.from < a.to ? true : a.from === a.to && b.from === b.to && a.from === b.from;

export function merge3(base: string, mine: string, theirs: string): Merged {
  if (mine === theirs || theirs === base) return { text: mine };
  if (mine === base) return { text: theirs };
  const b = lines(base);
  const hunks = [
    ...diff(b, lines(mine)).map((h) => ({ h, mine: true })),
    ...diff(b, lines(theirs)).map((h) => ({ h, mine: false })),
  ].sort((x, y) => x.h.from - y.h.from || x.h.to - y.h.to);

  const out: string[] = [];
  const conflicts: Range[] = [];
  let at = 0;
  for (let k = 0; k < hunks.length; ) {
    // A region: hunks chained by clashes, from the first one's start to the furthest end.
    const region = [hunks[k]!];
    let to = hunks[k]!.h.to;
    let from = hunks[k]!.h.from;
    for (k++; k < hunks.length && (hunks[k]!.h.from < to || clash(region.at(-1)!.h, hunks[k]!.h)); k++) {
      region.push(hunks[k]!);
      to = Math.max(to, hunks[k]!.h.to);
    }
    from = Math.min(from, ...region.map((r) => r.h.from));
    out.push(...b.slice(at, from));
    at = to;
    const side = (isMine: boolean) => region.filter((r) => r.mine === isMine).map((r) => r.h);
    const [m, t] = [side(true), side(false)];
    if (!t.length || !m.length) {
      out.push(...apply(b, from, to, m.length ? m : t));
      continue;
    }
    const [am, at2] = [apply(b, from, to, m), apply(b, from, to, t)];
    if (am.join("") === at2.join("")) out.push(...am);
    else conflicts.push({ from, to });
  }
  if (conflicts.length) return { conflicts };
  out.push(...b.slice(at));
  return { text: out.join("") };
}
