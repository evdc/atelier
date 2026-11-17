import { createEffect, createSignal, For, onCleanup, Show, type JSX } from "solid-js";
import type { DocRow } from "../../gen/DocRow";
import { split, toggleCheck } from "../../lib/frontmatter";
import { saveEdit, type DocHandle } from "../../lib/docwrite";
import type { Conn } from "../../lib/conn";
import { lexBlocks, renderBlock, type Block, type Heading } from "../mdrender";

/** Past this many blocks, only those near the viewport are rendered; the rest are sized placeholders. */
const LAZY_AFTER = 40;
/** How far past the viewport (px) blocks are rendered ahead of the reader. */
const AHEAD = 1500;
/** Blocks with tick boxes are always rendered: a click finds its box's index among those in the page. */
const TASKS = /^\s*(?:[-*+]|\d+[.)])\s+\[[ xX]\]/m;

/** Roughly how tall a block will be, so the scrollbar is about right before it is rendered. */
const guess = (b: Block) => Math.max(b.raw.split("\n").length * 20, Math.ceil(b.raw.length / 70) * 26);

function scroller(el: HTMLElement): HTMLElement | null {
  for (let p = el.parentElement; p; p = p.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(p).overflowY)) return p;
  }
  return null;
}

export interface DocApi {
  /** Scrolls the heading with this id to the top, rendering it first if it is still a placeholder. */
  scrollTo(id: string): boolean;
}

/** A Markdown file, read-first. Each top-level block is its own element, kept while its source is unchanged, so a
 *  change elsewhere in the file (an agent ticking a box) leaves the reader's selection and scroll alone and only
 *  the replaced blocks repaint, with a brief gold flash when someone else made the change. */
export function Doc(props: {
  row: DocRow;
  conn: Conn;
  handle: DocHandle;
  /** Replaces the quiet front-matter block (the ticket lens). */
  header?: JSX.Element;
  /** An in-app ticket link was followed. */
  onTicket?: (id: string) => void;
  /** A relative `.md` link (not a ticket) was followed: its href as written. */
  onDoc?: (href: string) => void;
  /** A snapshot: tick boxes are disabled. */
  readOnly?: boolean;
  /** The document's headings, whenever its text changes. */
  onOutline?: (h: Heading[]) => void;
  onApi?: (api: DocApi) => void;
}) {
  const [fail, setFail] = createSignal("");
  let failTimer = 0;
  onCleanup(() => clearTimeout(failTimer));
  const showFail = (e: unknown) => {
    setFail(e instanceof Error ? e.message : String(e));
    clearTimeout(failTimer);
    failTimer = window.setTimeout(() => setFail(""), 6000);
  };

  let root!: HTMLDivElement;
  const els = new Map<string, HTMLElement>();
  let seq = 0;
  const waiting = new Map<HTMLElement, Block>();
  let io: IntersectionObserver | undefined;
  onCleanup(() => io?.disconnect());
  const fill = (el: HTMLElement, b: Block) => {
    el.innerHTML = renderBlock(b);
    el.style.minHeight = "";
    // The reader's view of a file they can't write.
    if (props.readOnly) el.querySelectorAll("input").forEach((i) => (i.disabled = true));
  };
  const reveal = (el: HTMLElement) => {
    const b = waiting.get(el);
    if (!b) return;
    waiting.delete(el);
    io?.unobserve(el);
    const sc = scroller(root);
    // A block above the reader changing height would push what they're reading; browsers without scroll
    // anchoring (WebKit) need telling.
    const above = !!sc && el.getBoundingClientRect().bottom <= sc.getBoundingClientRect().top;
    const was = el.offsetHeight;
    fill(el, b);
    if (above) sc.scrollTop += el.offsetHeight - was;
  };
  const observe = (el: HTMLElement) => {
    io ??= new IntersectionObserver(
      (entries) => entries.forEach((e) => e.isIntersecting && reveal(e.target as HTMLElement)),
      { root: scroller(root), rootMargin: `${AHEAD}px 0px` },
    );
    io.observe(el);
  };
  const api: DocApi = {
    scrollTo(id) {
      const el = root.querySelector<HTMLElement>(`.blk[data-h="${CSS.escape(id)}"]`);
      if (!el) return false;
      reveal(el);
      el.scrollIntoView({ block: "start" });
      return true;
    },
  };
  props.onApi?.(api);
  createEffect(() => {
    const { text, actor, seq: at } = props.row;
    const blocks = lexBlocks(split(text).body);
    props.onOutline?.(blocks.flatMap((b) => (b.heading ? [b.heading] : [])));
    const windowed = blocks.length > LAZY_AFTER;
    const fresh = at !== seq && seq !== 0 && actor !== "user";
    seq = at;
    const next = new Map<string, HTMLElement>();
    blocks.forEach((b, i) => {
      let el = els.get(b.key);
      if (!el) {
        el = document.createElement("div");
        el.className = "blk";
        if (b.heading) el.dataset.h = b.heading.id;
        if (windowed && !TASKS.test(b.raw)) {
          el.style.minHeight = `${guess(b)}px`;
          waiting.set(el, b);
          observe(el);
        } else fill(el, b);
        // The reader's own tick already shows; a flash is for what happened behind their back.
        if (fresh) el.classList.add("flash");
      }
      next.set(b.key, el);
      if (root.children[i] !== el) root.insertBefore(el, root.children[i] ?? null);
    });
    for (const [k, el] of els) {
      if (next.has(k)) continue;
      if (waiting.delete(el)) io?.unobserve(el);
      el.remove();
    }
    els.clear();
    next.forEach((el, k) => els.set(k, el));
  });

  const onClick = (e: MouseEvent) => {
    const t = e.target as Element;
    const a = t.closest?.("a");
    if (a) {
      if (a.dataset.ticket) props.onTicket?.(a.dataset.ticket);
      else if (a.dataset.anchor) api.scrollTo(a.dataset.anchor);
      else if (a.dataset.doc) {
        const id = /(?:^|\/)(AT-\d+)\.md(?:#.*)?$/.exec(a.dataset.doc)?.[1];
        if (id && props.onTicket) props.onTicket(id);
        else props.onDoc?.(a.dataset.doc);
      } else if (a.href) window.open(a.href, "_blank", "noreferrer");
      return e.preventDefault();
    }
    if (t instanceof HTMLInputElement && t.type === "checkbox") {
      if (props.readOnly) return e.preventDefault();
      const li = t.closest("li[data-t]") as HTMLElement | null;
      if (!li) return e.preventDefault();
      const all = [...root.querySelectorAll("li[data-t]")];
      const index = all.indexOf(li);
      const expect = li.dataset.t!;
      // The box has already flipped: that is the optimistic state, until the row agrees (the block repaints) or
      // the save fails and it flips back.
      saveEdit(props.conn, props.handle, (text) => toggleCheck(text, index, expect)).catch((err: unknown) => {
        t.checked = !t.checked;
        showFail(err);
      });
    }
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Enter" && (e.target as HTMLElement).matches?.("a[tabindex]")) (e.target as HTMLElement).click();
  };

  const fields = () => split(props.row.text).fields;
  return (
    <div class="doc">
      <Show
        when={props.header}
        fallback={
          <Show when={fields().length}>
            <details class="doc-fm">
              <summary>Front matter</summary>
              <dl>
                <For each={fields()}>
                  {([k, v]) => (
                    <>
                      <dt>{k}</dt>
                      <dd>{v}</dd>
                    </>
                  )}
                </For>
              </dl>
            </details>
          </Show>
        }
      >
        {props.header}
      </Show>
      <Show when={fail()}>
        <p class="doc-fail err" role="alert">{fail()}</p>
      </Show>
      <div class="md body" ref={root} onClick={onClick} onKeyDown={onKey} />
    </div>
  );
}
