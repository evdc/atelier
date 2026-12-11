// Comments on a file (the `comments` view): the quoted text underlined in gold, threads beside it (in the margin
// when there's room, below the text when not), and a small toolbar on a selection to start one. Anchoring is
// lib/quote.ts; nothing here touches the document's own DOM, so its blocks stay as `<Doc>` keeps them.

import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import type { CommentRow } from "../gen/CommentRow";
import type { Quote } from "../gen/Quote";
import { formatAddress } from "../lib/address";
import {
  authorOf,
  linesOf,
  stack,
  threadOf,
  threadsOf,
  type Thread,
} from "../lib/comments";
import { find, prepare, quoteAt, type Found } from "../lib/quote";
import { href } from "../lib/router";
import { ago } from "../lib/time";
import { createView } from "../lib/view";
import { useApp } from "./context";
import { Markdown } from "./Markdown";

const GAP = 8;
/** Characters of a quote shown on a card that isn't beside its text. */
const QUOTE_SHOWN = 240;

// One underline for every comment on screen, one for the thread being read. The CSS Custom Highlight API paints
// ranges without wrapping them in elements; where it's missing, the cards still work, just without underlines.
const canMark = typeof Highlight !== "undefined" && "highlights" in CSS;
const mark = canMark ? new Highlight() : null;
const markOn = canMark ? new Highlight() : null;
if (mark && markOn) {
  CSS.highlights.set("at-comment", mark);
  CSS.highlights.set("at-comment-on", markOn);
}

/** The text of an element as one string, and where each of its text nodes starts in it. */
interface TextIndex {
  text: string;
  nodes: Text[];
  starts: number[];
  of: Map<Text, number>;
}

function indexText(root: HTMLElement): TextIndex {
  const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  const starts: number[] = [];
  const of = new Map<Text, number>();
  let text = "";
  for (let n = w.nextNode() as Text | null; n; n = w.nextNode() as Text | null) {
    of.set(n, nodes.length);
    nodes.push(n);
    starts.push(text.length);
    text += n.data;
  }
  return { text, nodes, starts, of };
}

/** Offset in the index of a DOM boundary point (a selection's end). */
function offsetOf(ix: TextIndex, node: Node, offset: number): number {
  if (node instanceof Text) {
    const i = ix.of.get(node);
    if (i !== undefined) return ix.starts[i]! + offset;
  }
  // A point between elements: the start of the first text after it.
  const at = document.createRange();
  at.setStart(node, offset);
  for (let i = 0; i < ix.nodes.length; i++)
    if (at.comparePoint(ix.nodes[i]!, 0) >= 0) return ix.starts[i]!;
  return ix.text.length;
}

function rangeOf(ix: TextIndex, start: number, end: number): Range | null {
  const locate = (at: number, isEnd: boolean) => {
    // The last node starting at or before `at` (before it, for an end, so an end at a node's edge stays in it).
    let lo = 0;
    let hi = ix.nodes.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (isEnd ? ix.starts[mid]! < at : ix.starts[mid]! <= at) lo = mid;
      else hi = mid - 1;
    }
    const n = ix.nodes[lo];
    return n ? ([n, Math.min(at - ix.starts[lo]!, n.length)] as const) : null;
  };
  const a = locate(start, false);
  const b = locate(end, true);
  if (!a || !b) return null;
  const r = document.createRange();
  r.setStart(a[0], a[1]);
  r.setEnd(b[0], b[1]);
  return r;
}

/** Where `page`'s content starts on screen: its top, less what it has scrolled (when it is the scroller). */
const topOf = (page: HTMLElement) => page.getBoundingClientRect().top - page.scrollTop;

/** Selections are taken without the whitespace at their ends. */
function trim(text: string, s: number, e: number): [number, number] {
  while (s < e && /\s/.test(text[s]!)) s++;
  while (e > s && /\s/.test(text[e - 1]!)) e--;
  return [s, e];
}

interface Draft {
  quote: Quote | null;
  range: Range | null;
  /** Where the card wants to be, from the page's top. */
  top: number;
}

export function Comments(props: {
  project: string;
  path: string;
  /** The file's text as shown, and its hash (the version new quotes are made on). */
  text: string;
  hash: string;
  /** The element whose text is commented on. */
  content: () => HTMLElement | undefined;
  /** The positioned element the toolbar and margin are placed in. */
  page: () => HTMLElement | undefined;
  /** Changes each time the content's text has been painted in full. */
  painted: number;
  /** There's room for a margin beside the text. */
  wide: boolean;
  /** A comment to show first (from an `#comment-<id>` address). */
  focus?: number;
  /** Whether cards are in the margin, so the page makes room for it. */
  onMargin?: (on: boolean) => void;
}) {
  const { conn, sessions } = useApp();
  const view = createView<CommentRow>(
    conn,
    "comments",
    `${props.project}/${props.path}`,
    (a, b) => a.id - b.id,
    "key",
  );
  const threads = createMemo(() => threadsOf(view.list()));
  const [draft, setDraft] = createSignal<Draft | null>(null);
  const [on, setOn] = createSignal<number | undefined>(undefined);
  const [open, setOpen] = createSignal(new Set<number>());
  const margin = () => props.wide && (threads().length > 0 || !!draft());
  createEffect(() => props.onMargin?.(margin()));

  // Where each thread's quote is in the content now: `null` when detached (or about the whole file).
  const [placed, setPlaced] = createSignal(
    new Map<number, { found: Found; range: Range } | null>(),
  );
  let ix: TextIndex | null = null;
  createEffect(() => {
    void props.painted;
    const ts = threads();
    const el = props.content();
    if (!el) return;
    ix = ts.length ? indexText(el) : null;
    const p = ix && prepare(ix.text);
    const next = new Map<number, { found: Found; range: Range } | null>();
    for (const t of ts) {
      const f = p && t.root.quote ? find(p, t.root.quote) : null;
      const range = f && ix ? rangeOf(ix, f.start, f.end) : null;
      next.set(t.root.id, f && range ? { found: f, range } : null);
    }
    setPlaced(next);
  });

  const isOpen = (t: Thread) => !t.root.resolved || open().has(t.root.id);
  // Underlines: open threads, and the one being read in full ink.
  let mine: Range[] = [];
  createEffect(() => {
    if (!mark || !markOn) return;
    for (const r of mine) {
      mark.delete(r);
      markOn.delete(r);
    }
    mine = [];
    const focused = on();
    for (const t of threads()) {
      const p = placed().get(t.root.id);
      if (!p || !isOpen(t)) continue;
      (t.root.id === focused ? markOn : mark).add(p.range);
      mine.push(p.range);
    }
    const d = draft()?.range;
    if (d) {
      markOn.add(d);
      mine.push(d);
    }
  });
  onCleanup(() => {
    for (const r of mine) {
      mark?.delete(r);
      markOn?.delete(r);
    }
  });

  // Cards in reading order: whole-file comments first, then by where their text is, detached ones last.
  const order = createMemo(() => {
    const pl = placed();
    const rank = (t: Thread) =>
      !t.root.quote ? -1 : (pl.get(t.root.id)?.found.start ?? Infinity);
    return threads()
      .slice()
      .sort((a, b) => rank(a) - rank(b) || a.root.id - b.root.id);
  });

  // ── the margin: each card beside its text, pushed down (or up, around the one being read) so none overlap ──
  const cards = new Map<number, HTMLElement>();
  let draftCard: HTMLElement | undefined;
  const [tops, setTops] = createSignal(new Map<number, number>());
  let frame = 0;
  const layout = () => {
    frame = 0;
    const page = props.page();
    if (!page || !margin()) return;
    const pageTop = topOf(page);
    const end = (props.content()?.getBoundingClientRect().bottom ?? pageTop) - pageTop;
    const items: { id: number; want: number; el: HTMLElement }[] = [];
    for (const t of order()) {
      const el = cards.get(t.root.id);
      if (!el) continue;
      const p = placed().get(t.root.id);
      const want = !t.root.quote
        ? 0
        : p
          ? p.range.getBoundingClientRect().top - pageTop
          : end;
      items.push({ id: t.root.id, want, el });
    }
    const d = draft();
    if (d && draftCard) items.push({ id: -1, want: d.top, el: draftCard });
    items.sort((a, b) => a.want - b.want);
    const pinId = d ? -1 : on();
    const pin = items.findIndex((i) => i.id === pinId);
    const placedTops = stack(
      items.map((i) => i.want),
      items.map((i) => i.el.offsetHeight),
      GAP,
      pin,
    );
    setTops(new Map(items.map((i, k) => [i.id, placedTops[k]!])));
  };
  const relayout = () => {
    frame ||= requestAnimationFrame(layout);
  };
  onCleanup(() => cancelAnimationFrame(frame));
  const sizes = new ResizeObserver(relayout);
  onCleanup(() => sizes.disconnect());
  createEffect(() => {
    void placed();
    void draft();
    void on();
    void open();
    if (margin()) relayout();
  });
  createEffect(() => {
    const p = props.page();
    if (p) sizes.observe(p);
  });
  const keep = (id: number) => (el: HTMLElement) => {
    cards.set(id, el);
    sizes.observe(el);
    onCleanup(() => {
      cards.delete(id);
      sizes.unobserve(el);
    });
  };

  // ── selecting text: the toolbar ──
  const [tool, setTool] = createSignal<{
    top: number;
    left: number;
    range: Range;
  } | null>(null);
  let selFrame = 0;
  const readSelection = () => {
    selFrame = 0;
    const sel = getSelection();
    const el = props.content();
    const page = props.page();
    if (!sel || sel.isCollapsed || !sel.rangeCount || !el || !page)
      return setTool(null);
    const r = sel.getRangeAt(0);
    if (!el.contains(r.commonAncestorContainer)) return setTool(null);
    const rect = r.getBoundingClientRect();
    const pr = page.getBoundingClientRect();
    setTool({
      top: rect.bottom - topOf(page) + 6,
      left: Math.max(0, Math.min(rect.left - pr.left, pr.width - 200)),
      range: r.cloneRange(),
    });
  };
  const onSelection = () => {
    selFrame ||= requestAnimationFrame(readSelection);
  };
  document.addEventListener("selectionchange", onSelection);
  onCleanup(() => {
    document.removeEventListener("selectionchange", onSelection);
    cancelAnimationFrame(selFrame);
  });

  /** The selection as a quote of the content's text, or null if it holds no text. */
  const selected = () => {
    const t = tool();
    const el = props.content();
    if (!t || !el) return null;
    const fresh = indexText(el);
    const [s, e] = trim(
      fresh.text,
      offsetOf(fresh, t.range.startContainer, t.range.startOffset),
      offsetOf(fresh, t.range.endContainer, t.range.endOffset),
    );
    if (e <= s) return null;
    return {
      quote: quoteAt(fresh.text, s, e, props.hash),
      range: rangeOf(fresh, s, e),
    };
  };

  const startComment = () => {
    const s = selected();
    const page = props.page();
    if (!s || !page) return;
    const top =
      (s.range?.getBoundingClientRect().top ?? 0) - topOf(page);
    setDraft({ quote: s.quote, range: s.range, top });
    getSelection()?.removeAllRanges();
    setTool(null);
  };

  const [copied, setCopied] = createSignal(false);
  const copyLink = () => {
    const s = selected();
    if (!s) return;
    // Lines of the file's source, wherever the selection was made (the rendering has no lines).
    const f = find(prepare(props.text), s.quote);
    const url = formatAddress(
      f
        ? { kind: "file", path: props.path, lines: linesOf(props.text, f.start, f.end) }
        : { kind: "file", path: props.path },
    );
    void navigator.clipboard?.writeText(url).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    });
  };

  // Clicking underlined text opens its thread.
  const onContentClick = () => {
    const sel = getSelection();
    if (!sel?.isCollapsed || !sel.anchorNode || !ix) return;
    const at = offsetOf(ix, sel.anchorNode, sel.anchorOffset);
    for (const t of threads()) {
      const p = placed().get(t.root.id);
      if (p && isOpen(t) && p.found.start <= at && at < p.found.end) {
        setOn(t.root.id);
        if (!margin())
          cards.get(t.root.id)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
        return;
      }
    }
  };
  createEffect(() => {
    const el = props.content();
    if (!el) return;
    el.addEventListener("click", onContentClick);
    onCleanup(() => el.removeEventListener("click", onContentClick));
  });

  // Opened at a comment (`#comment-<id>`): show its thread once its text is placed.
  let shown = false;
  createEffect(() => {
    const id = props.focus;
    if (shown || id === undefined || !view.ready() || !placed().size) return;
    const t = threadOf(untrack(threads), id);
    if (!t) return;
    shown = true;
    setOn(t.root.id);
    if (t.root.resolved) setOpen(new Set([...open(), t.root.id]));
    queueMicrotask(() => {
      const p = placed().get(t.root.id);
      const target = p?.range.startContainer.parentElement ?? cards.get(t.root.id);
      target?.scrollIntoView({ block: "center" });
    });
  });

  const save = async (text: string, extra: { quote?: Quote | null; reply_to?: number }) => {
    const r = (await conn.call("comment.add", {
      project: props.project,
      path: props.path,
      text,
      ...(extra.quote ? { quote: extra.quote } : {}),
      ...(extra.reply_to !== undefined ? { reply_to: extra.reply_to } : {}),
    })) as { id: number };
    return r.id;
  };

  const card = (t: Thread) => (
    <Card
      t={t}
      project={props.project}
      on={on() === t.root.id}
      expanded={isOpen(t)}
      detached={!!t.root.quote && placed().get(t.root.id) === null}
      beside={margin()}
      title={(id) => sessions.get(id)?.title}
      onFocus={() => setOn(t.root.id)}
      onExpand={() => setOpen(new Set([...open(), t.root.id]))}
      reply={(text) => save(text, { reply_to: t.root.id }).then(() => undefined)}
      resolve={(resolved) =>
        conn.call("comment.resolve", { project: props.project, id: t.root.id, resolved }).then(() => {
          if (!resolved) return;
          const next = new Set(open());
          next.delete(t.root.id);
          setOpen(next);
        })
      }
      remove={(id) => conn.call("comment.delete", { project: props.project, id }).then(() => undefined)}
    />
  );

  const composer = () => (
    <Composer
      placeholder="Comment…"
      quote={margin() ? undefined : draft()?.quote?.exact}
      onCancel={() => setDraft(null)}
      onSave={async (text) => {
        const id = await save(text, { quote: draft()?.quote });
        setDraft(null);
        setOn(id);
      }}
    />
  );

  return (
    <>
      <Show when={tool()}>
        {(t) => (
          <div
            class="cm-tool"
            style={{ top: `${t().top}px`, left: `${t().left}px` }}
            // Keep the selection: the buttons act on it.
            onMouseDown={(e) => e.preventDefault()}
          >
            <button class="btn quiet" onClick={startComment}>
              Comment
            </button>
            <button class="btn quiet" onClick={copyLink} title="Copy an at:// link to these lines">
              {copied() ? "Copied" : "Copy link"}
            </button>
          </div>
        )}
      </Show>
      <Show
        when={margin()}
        fallback={
          <Show when={threads().length || draft()}>
            <section class="cm-list" aria-label="Comments">
              <h4 class="cap">Comments</h4>
              <Show when={draft()}>
                <div class="cm-card on">{composer()}</div>
              </Show>
              <For each={order()}>
                {(t) => <div ref={keep(t.root.id)}>{card(t)}</div>}
              </For>
            </section>
          </Show>
        }
      >
        <aside class="cm-margin" aria-label="Comments">
          <Show when={draft()}>
            {(d) => (
              <div
                class="cm-at on"
                ref={(el) => {
                  draftCard = el;
                  sizes.observe(el);
                  onCleanup(() => {
                    draftCard = undefined;
                    sizes.unobserve(el);
                  });
                }}
                style={{ top: `${tops().get(-1) ?? d().top}px` }}
              >
                <div class="cm-card on">{composer()}</div>
              </div>
            )}
          </Show>
          <For each={order()}>
            {(t) => (
              <div
                class="cm-at"
                ref={keep(t.root.id)}
                style={{ top: `${tops().get(t.root.id) ?? 0}px` }}
              >
                {card(t)}
              </div>
            )}
          </For>
        </aside>
      </Show>
    </>
  );
}

function Card(props: {
  t: Thread;
  project: string;
  on: boolean;
  /** Unresolved, or opened by the reader. */
  expanded: boolean;
  /** Its quote is no longer in the file. */
  detached: boolean;
  /** Beside its text (so the quote needn't be repeated). */
  beside: boolean;
  title: (session: string) => string | undefined;
  onFocus: () => void;
  onExpand: () => void;
  reply: (text: string) => Promise<void>;
  resolve: (resolved: boolean) => Promise<void>;
  remove: (id: number) => Promise<void>;
}) {
  const [replying, setReplying] = createSignal(false);
  const [err, setErr] = createSignal("");
  const act = (p: Promise<unknown>) =>
    p.then(
      () => setErr(""),
      (e: unknown) => setErr(e instanceof Error ? e.message : String(e)),
    );
  const quote = () => {
    const q = props.t.root.quote?.exact ?? "";
    return q.length > QUOTE_SHOWN ? `${q.slice(0, QUOTE_SHOWN)}…` : q;
  };
  const byline = (c: CommentRow) => (
    <header class="cm-by">
      <Show
        when={c.actor.startsWith("agent:") && props.title(c.actor.slice(6)) !== undefined}
        fallback={<b>{authorOf(c.actor, props.title)}</b>}
      >
        <a
          class="cm-agent"
          href={href({ name: "sessions", project: props.project, session: c.actor.slice(6) })}
        >
          {authorOf(c.actor, props.title)}
        </a>
      </Show>
      <span class="faint">{ago(c.at)}</span>
      <Show when={c.id !== props.t.root.id || !props.t.replies.length}>
        <button
          class="btn quiet cm-x"
          title="Delete"
          aria-label="Delete comment"
          onClick={(e) => {
            e.stopPropagation();
            const what = c.id === props.t.root.id ? "this comment" : "this reply";
            if (confirm(`Delete ${what}?`)) void act(props.remove(c.id));
          }}
        >
          ×
        </button>
      </Show>
    </header>
  );

  return (
    <Show
      when={props.expanded}
      fallback={
        <button class="cm-card cm-done" onClick={props.onExpand} title="Resolved — show it">
          <span class="faint">Resolved ·</span> {authorOf(props.t.root.actor, props.title)}:{" "}
          <span class="faint">{props.t.root.text.split("\n", 1)[0]}</span>
        </button>
      }
    >
      <article
        class="cm-card"
        classList={{ on: props.on, done: props.t.root.resolved }}
        onClick={props.onFocus}
      >
        <Show when={props.t.root.quote && (!props.beside || props.detached)}>
          <blockquote class="cm-q" classList={{ gone: props.detached }}>
            {quote()}
          </blockquote>
        </Show>
        <Show when={props.detached}>
          <p class="cm-note faint">This text is no longer in the file.</p>
        </Show>
        <Show when={!props.t.root.quote}>
          <p class="cm-note faint">On the whole file</p>
        </Show>
        {byline(props.t.root)}
        <Markdown text={props.t.root.text} project={props.project} />
        <For each={props.t.replies}>
          {(r) => (
            <div class="cm-reply">
              {byline(r)}
              <Markdown text={r.text} project={props.project} />
            </div>
          )}
        </For>
        <Show when={err()}>
          <p class="err cm-note" role="alert">
            {err()}
          </p>
        </Show>
        <Show
          when={replying()}
          fallback={
            <div class="cm-acts">
              <button class="btn quiet" onClick={() => setReplying(true)}>
                Reply
              </button>
              <button
                class="btn quiet"
                onClick={(e) => {
                  e.stopPropagation();
                  void act(props.resolve(!props.t.root.resolved));
                }}
              >
                {props.t.root.resolved ? "Reopen" : "Resolve"}
              </button>
            </div>
          }
        >
          <Composer
            placeholder="Reply…"
            onCancel={() => setReplying(false)}
            onSave={(text) => props.reply(text).then(() => void setReplying(false))}
          />
        </Show>
      </article>
    </Show>
  );
}

function Composer(props: {
  placeholder: string;
  quote?: string;
  onSave: (text: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const submit = async () => {
    if (!text().trim() || busy()) return;
    setBusy(true);
    try {
      await props.onSave(text().trim());
      setText("");
      setErr("");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="cm-new" onClick={(e) => e.stopPropagation()}>
      <Show when={props.quote}>
        <blockquote class="cm-q">{props.quote}</blockquote>
      </Show>
      <textarea
        ref={(el) => queueMicrotask(() => el.focus())}
        rows={3}
        placeholder={props.placeholder}
        value={text()}
        onInput={(e) => setText(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) void submit();
          if (e.key === "Escape") props.onCancel();
        }}
      />
      <Show when={err()}>
        <p class="err cm-note" role="alert">
          {err()}
        </p>
      </Show>
      <div class="cm-acts">
        <button class="btn" disabled={busy() || !text().trim()} onClick={() => void submit()}>
          {busy() ? "Saving…" : "Save"}
        </button>
        <button class="btn quiet" onClick={props.onCancel}>
          Cancel
        </button>
        <span class="faint cm-hint">at:// addresses become links</span>
      </div>
    </div>
  );
}
