import { createEffect, onCleanup } from "solid-js";
import { folds, langOf, type State, tokenize } from "../lib/syntax";

/** Lines per block: the unit that is highlighted, observed and repainted. */
const BLOCK = 100;
/** Lines longer than this stay plain: one minified line would cost a frame on its own. */
const LONG = 2000;
/** Highlighting budget per frame when catching up to a block far down the file. */
const BUDGET_MS = 6;

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");

/** Folds the reader closed, by file, kept for the visit. */
const shut = new Map<string, Set<number>>();

/**
 * A file's text with line numbers, highlighting and folding. Every block starts as one plain text node (so the
 * whole file is there to find and select) and is highlighted only as it nears the viewport.
 */
export function Source(props: {
  project: string;
  path: string;
  text: string;
  /** Lines to mark and scroll to (1-based, inclusive), from an `at://code/…#L20-41` link. */
  lines?: [number, number];
  /** The element holding the text (for comments). */
  onEl?: (el: HTMLElement) => void;
  /** Blocks were (re)drawn, so text nodes taken from it before are stale. Once per frame at most. */
  onPaint?: () => void;
}) {
  let box!: HTMLDivElement;
  createEffect(() => {
    const key = `${props.project}\n${props.path}`;
    let collapsed = shut.get(key);
    if (!collapsed) shut.set(key, (collapsed = new Set()));
    onCleanup(mount(box, props.path, props.text, props.lines, collapsed, () => props.onPaint?.()));
  });
  return (
    <div
      class="src"
      ref={(el) => {
        box = el;
        props.onEl?.(el);
      }}
    />
  );
}

function mount(
  box: HTMLElement,
  path: string,
  text: string,
  mark: [number, number] | undefined,
  collapsed: Set<number>,
  painted: () => void,
): () => void {
  const lines = text.split(/\r?\n/);
  if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
  const lang = langOf(path);
  const ends = folds(lines);
  for (const s of collapsed) if (!(ends[s]! >= 0)) collapsed.delete(s);
  const [m0, m1] = mark ? [mark[0] - 1, mark[1] - 1] : [-1, -2];
  const nBlocks = Math.ceil(lines.length / BLOCK);
  const blockEnd = (k: number) => Math.min((k + 1) * BLOCK, lines.length);

  // Highlighted HTML per line, always a prefix of the file: the tokenizer's state flows down from the top.
  const hl: string[] = [];
  let state: State = "";
  const highlight = (upTo: number) => {
    for (let i = hl.length; i < upTo; i++) {
      const line = lines[i]!;
      if (!lang || line.length > LONG) {
        hl.push(esc(line));
        continue;
      }
      const r = tokenize(lang, line, state);
      state = r.state;
      let h = "";
      for (const t of r.toks) h += t.kind ? `<i class="t-${t.kind}">${esc(t.text)}</i>` : esc(t.text);
      hl.push(h);
    }
  };

  let hidden = new Uint8Array(lines.length);
  const hide = () => {
    hidden = new Uint8Array(lines.length);
    let until = -1;
    for (let i = 0; i < lines.length; i++) {
      if (i <= until) hidden[i] = 1;
      else if (collapsed.has(i)) until = ends[i]!;
    }
  };
  hide();

  const els: HTMLDivElement[] = [];
  const rich = new Uint8Array(nBlocks);
  const paint = (k: number) => {
    const el = els[k]!;
    const a = k * BLOCK;
    const b = blockEnd(k);
    let shown = 0;
    for (let i = a; i < b; i++) shown += hidden[i]! ^ 1;
    el.hidden = shown === 0;
    if (!shown) return;
    // Off-screen blocks skip layout and paint; this is their height until they've been seen (exact without wrapping).
    el.style.setProperty("contain-intrinsic-block-size", `auto ${shown * 1.5}em`);
    if (hl.length < b) {
      let t = "";
      for (let i = a; i < b; i++) if (!hidden[i]) t += `${lines[i]}\n`;
      // A final newline makes no line of its own; one more does, for a block ending in a blank line.
      el.textContent = t.endsWith("\n\n") ? t : t.slice(0, -1);
      el.className = "src-b plain";
      return;
    }
    let h = "";
    for (let i = a; i < b; i++) {
      if (hidden[i]) continue;
      const closed = collapsed.has(i);
      const cls = `sl${closed ? " shut" : ""}${i >= m0 && i <= m1 ? " on" : ""}`;
      const caret = ends[i]! >= 0 ? `<b class="fc" title="${closed ? "Unfold" : "Fold"}"></b>` : "";
      const more = closed ? `<b class="fe" title="Unfold ${ends[i]! - i} lines"></b>` : "";
      h += `<div class="${cls}" data-n="${i + 1}">${caret}${hl[i]}${more}</div>`;
    }
    el.innerHTML = h;
    el.className = "src-b";
    if (!rich[k]) {
      rich[k] = 1;
      io.unobserve(el);
    }
  };

  // Blocks waiting to be highlighted; drawn over as many frames as catching up to the furthest one takes.
  const want = new Set<number>();
  let raf = 0;
  let scrollTo = m0 >= 0 && m0 < lines.length ? Math.floor(m0 / BLOCK) : -1;
  const pump = () => {
    raf = 0;
    const t0 = performance.now();
    const goal = Math.max(...[...want].map(blockEnd));
    while (hl.length < goal && performance.now() - t0 < BUDGET_MS) highlight(Math.min(hl.length + 50, goal));
    for (const k of want)
      if (hl.length >= blockEnd(k)) {
        want.delete(k);
        paint(k);
        if (k === scrollTo) {
          scrollTo = -1;
          const target = els[k]!.querySelector(".sl.on");
          queueMicrotask(() => target?.scrollIntoView({ block: "center" }));
        }
      }
    if (want.size) raf = requestAnimationFrame(pump);
    painted();
  };
  const request = (k: number) => {
    if (rich[k] || want.has(k)) return;
    want.add(k);
    if (!raf) raf = requestAnimationFrame(pump);
  };

  const io = new IntersectionObserver(
    (seen) => {
      for (const e of seen) if (e.isIntersecting) request(Number((e.target as HTMLElement).dataset.b));
    },
    { root: box.closest(".dv-scroll"), rootMargin: "800px 0px" },
  );

  box.textContent = "";
  box.style.setProperty("--digits", String(String(lines.length).length));
  const frag = document.createDocumentFragment();
  for (let k = 0; k < nBlocks; k++) {
    const el = document.createElement("div");
    el.dataset.b = String(k);
    els.push(el);
    frag.append(el);
  }
  for (let k = 0; k < nBlocks; k++) paint(k);
  box.append(frag);
  for (const el of els) io.observe(el);
  // The first screen is drawn now, not a frame later, so it never flashes plain.
  want.add(0);
  if (scrollTo >= 0) want.add(scrollTo);
  pump();

  const toggle = (s: number) => {
    if (!collapsed.delete(s)) collapsed.add(s);
    hide();
    // Blocks that aren't highlighted yet are still observed, so ones a fold brings into view get their turn.
    for (let k = Math.floor(s / BLOCK); k <= Math.floor(ends[s]! / BLOCK); k++) paint(k);
    painted();
  };
  const onClick = (e: MouseEvent) => {
    const t = e.target as HTMLElement;
    if (!t.matches(".fc, .fe")) return;
    toggle(Number(t.parentElement!.dataset.n) - 1);
  };
  box.addEventListener("click", onClick);

  return () => {
    cancelAnimationFrame(raf);
    io.disconnect();
    box.removeEventListener("click", onClick);
  };
}
