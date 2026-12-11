import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  Show,
  type JSX,
} from "solid-js";
import type { DocRow } from "../../gen/DocRow";
import { split, toggleCheck } from "../../lib/frontmatter";
import { saveEdit, type DocHandle } from "../../lib/docwrite";
import type { Conn } from "../../lib/conn";
import { useFollow } from "../Links";
import { lexBlocks, renderBlock, type Block, type Heading } from "../mdrender";

/** The first blocks render at once; the rest in frames of at most this many milliseconds. */
const FIRST = 30;
const BUDGET_MS = 6;

export interface DocApi {
  /** Scrolls the heading with this id to the top, . */
  scrollTo(id: string): boolean;
  /** The element holding the rendered text. */
  el(): HTMLElement;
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
  /** Every block has its text: after the first render's deferred blocks are filled, and after each update. */
  onPaint?: () => void;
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
  const fill = (el: HTMLElement, b: Block) => {
    el.innerHTML = renderBlock(b);
    // The reader's view of a file they can't write.
    if (props.readOnly)
      el.querySelectorAll("input").forEach((i) => (i.disabled = true));
  };
  // Blocks past the first screenful are filled a few milliseconds' worth per frame, so opening a long file never
  // holds the main thread. They exist (empty, in order) from the start; a block is only ticked once filled, and
  // filling goes top to bottom, so a box's index among the filled ones is its index in the file.
  const todo: [HTMLElement, Block][] = [];
  let raf = 0;
  onCleanup(() => cancelAnimationFrame(raf));
  const drain = (until: (el: HTMLElement) => boolean) => {
    while (todo.length) {
      const [el, b] = todo.shift()!;
      if (el.isConnected) fill(el, b);
      if (until(el)) break;
    }
  };
  const step = () => {
    const t0 = performance.now();
    drain(() => performance.now() - t0 > BUDGET_MS);
    raf = todo.length ? requestAnimationFrame(step) : 0;
    if (!raf) props.onPaint?.();
  };
  const api: DocApi = {
    scrollTo(id) {
      const el = root.querySelector<HTMLElement>(
        `.blk[data-h="${CSS.escape(id)}"]`,
      );
      if (!el) return false;
      drain((x) => x === el || !todo.length);
      el.scrollIntoView({ block: "start" });
      return true;
    },
    el: () => root,
  };
  props.onApi?.(api);
  // Only the first render defers: a later update (an agent's edit) fills its blocks at once, after finishing any
  // deferred ones, so the filled blocks stay a prefix of the file and a changed block never shows blank.
  let first = true;
  createEffect(() => {
    drain(() => false);
    const { text, actor, seq: at } = props.row;
    const blocks = lexBlocks(split(text).body);
    props.onOutline?.(blocks.flatMap((b) => (b.heading ? [b.heading] : [])));
    const fresh = at !== seq && seq !== 0 && actor !== "user";
    seq = at;
    const next = new Map<string, HTMLElement>();
    blocks.forEach((b, i) => {
      let el = els.get(b.key);
      if (!el) {
        el = document.createElement("div");
        el.className = "blk";
        if (b.heading) el.dataset.h = b.heading.id;
        if (!first || i < FIRST) fill(el, b);
        else todo.push([el, b]);
        // The reader's own tick already shows; a flash is for what happened behind their back.
        if (fresh) el.classList.add("flash");
      }
      next.set(b.key, el);
      if (root.children[i] !== el)
        root.insertBefore(el, root.children[i] ?? null);
    });
    for (const [k, el] of els) if (!next.has(k)) el.remove();
    els.clear();
    next.forEach((el, k) => els.set(k, el));
    first = false;
    if (todo.length && !raf) raf = requestAnimationFrame(step);
    else if (!todo.length) queueMicrotask(() => props.onPaint?.());
  });

  const follow = useFollow();
  const onClick = (e: MouseEvent) => {
    const t = e.target as Element;
    const a = t.closest?.("a");
    if (a) {
      if (a.dataset.at) follow(a.dataset.at, props.row.project);
      else if (a.dataset.ticket) props.onTicket?.(a.dataset.ticket);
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
      saveEdit(props.conn, props.handle, (text) =>
        toggleCheck(text, index, expect),
      ).catch((err: unknown) => {
        t.checked = !t.checked;
        showFail(err);
      });
    }
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Enter" && (e.target as HTMLElement).matches?.("a[tabindex]"))
      (e.target as HTMLElement).click();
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
        <p class="doc-fail err" role="alert">
          {fail()}
        </p>
      </Show>
      <div class="md body" ref={root} onClick={onClick} onKeyDown={onKey} />
    </div>
  );
}
