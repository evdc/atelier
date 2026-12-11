// Finding a comment's quoted text again in a file that may have changed since (crates/atelier-core/src/quote.rs;
// keep the two in step). Matching sees only letters and digits, so a quote taken from rendered Markdown finds its
// source and the other way round. In order: every place the quote occurs, the one whose surroundings best match
// its prefix/suffix; else (the quoted text was edited) the span between where its ends still are that most
// resembles it; else nothing, and the comment is detached.

import type { Quote } from "../gen/Quote";

/** Characters of context kept on each side of a quote. */
export const CONTEXT = 32;
const MIN_LIKENESS = 0.5;
const MAX_ENDS = 200;
const MAX_SPANS = 4000;

/** Where a quote is now, as offsets into the text. `exact`: unchanged (up to punctuation and spacing). */
export interface Found {
  start: number;
  end: number;
  exact: boolean;
}

const ALNUM = /[\p{Alphabetic}\p{N}]/u;

/** A text's letters and digits, joined, with each one's range in the text. Build once, find many quotes in it. */
export interface Prepared {
  text: string;
  /** The letters and digits, joined. */
  s: string;
  /** For each code unit of `s`, its character's index. */
  unit: number[];
  /** For each character, its range in `text`. */
  at: [number, number][];
}

export function prepare(text: string): Prepared {
  let s = "";
  const unit: number[] = [];
  const at: [number, number][] = [];
  let i = 0;
  for (const c of text) {
    if (ALNUM.test(c)) {
      for (let k = 0; k < c.length; k++) unit.push(at.length);
      at.push([i, i + c.length]);
      s += c;
    }
    i += c.length;
  }
  return { text, s, unit, at };
}

const letters = (t: string) => {
  let s = "";
  for (const c of t) if (ALNUM.test(c)) s += c;
  return s;
};

/** Character indexes in `p` where `q` (letters only) occurs, at most `max`. */
function occurrences(p: Prepared, q: string, max = Infinity): number[] {
  const out: number[] = [];
  if (!q) return out;
  for (let i = p.s.indexOf(q); i >= 0 && out.length < max; i = p.s.indexOf(q, i + 1))
    out.push(p.unit[i]!);
  return out;
}

/** Bigram Dice coefficient. */
function likeness(a: string[], b: string[]): number {
  if (a.length < 2 || b.length < 2) return a.join("") === b.join("") ? 1 : 0;
  const grams = new Map<string, number>();
  for (let i = 0; i + 1 < a.length; i++) {
    const g = a[i]! + a[i + 1]!;
    grams.set(g, (grams.get(g) ?? 0) + 1);
  }
  let common = 0;
  for (let i = 0; i + 1 < b.length; i++) {
    const g = b[i]! + b[i + 1]!;
    const n = grams.get(g);
    if (n) {
      grams.set(g, n - 1);
      common++;
    }
  }
  return (2 * common) / (a.length + b.length - 2);
}

export function find(p: Prepared, q: Quote): Found | null {
  const e = [...letters(q.exact)];
  if (!e.length) {
    const i = q.exact ? p.text.indexOf(q.exact) : -1;
    return i < 0 ? null : { start: i, end: i + q.exact.length, exact: true };
  }
  const pre = [...letters(q.prefix)];
  const suf = [...letters(q.suffix)];
  const chars = [...p.s];
  const span = (a: number, b: number, exact: boolean): Found => ({
    start: p.at[a]![0],
    end: p.at[b - 1]![1],
    exact,
  });
  const m = e.length;

  const hits = occurrences(p, e.join(""));
  if (hits.length) {
    const score = (i: number) => {
      let before = 0;
      while (before < pre.length && i - 1 - before >= 0 && chars[i - 1 - before] === pre[pre.length - 1 - before]) before++;
      let after = 0;
      while (after < suf.length && i + m + after < chars.length && chars[i + m + after] === suf[after]) after++;
      return before + after;
    };
    let best = hits[0]!;
    for (const i of hits) if (score(i) > score(best)) best = i;
    return span(best, best + m, true);
  }

  if (m < 8) return null;
  const k = Math.min(16, Math.max(4, Math.floor(m / 3)));
  const starts = occurrences(p, e.slice(0, k).join(""), MAX_ENDS);
  if (pre.length >= k)
    for (const i of occurrences(p, pre.slice(pre.length - k).join(""), MAX_ENDS)) starts.push(i + k);
  const ends = occurrences(p, e.slice(m - k).join(""), MAX_ENDS).map((i) => i + k);
  if (suf.length >= k) ends.push(...occurrences(p, suf.slice(0, k).join(""), MAX_ENDS));
  let best: [number, number, number] | null = null;
  let tried = 0;
  outer: for (const a of starts)
    for (const b of ends) {
      if (b <= a || (b - a) * 2 < m || b - a > m * 2) continue;
      if (++tried > MAX_SPANS) break outer;
      const l = likeness(chars.slice(a, b), e);
      if (
        l >= MIN_LIKENESS &&
        (!best || l > best[0] || (l === best[0] && (a < best[1] || (a === best[1] && b < best[2]))))
      )
        best = [l, a, b];
    }
  return best && span(best[1], best[2], false);
}

/** The quote for `text.slice(start, end)`, with its context. */
export function quoteAt(text: string, start: number, end: number, hash: string): Quote {
  return {
    exact: text.slice(start, end),
    prefix: [...text.slice(Math.max(0, start - 2 * CONTEXT), start)].slice(-CONTEXT).join(""),
    suffix: [...text.slice(end, end + 2 * CONTEXT)].slice(0, CONTEXT).join(""),
    hash,
  };
}
