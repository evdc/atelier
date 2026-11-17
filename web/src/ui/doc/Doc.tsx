import { createEffect, createSignal, For, onCleanup, Show, type JSX } from "solid-js";
import type { DocRow } from "../../gen/DocRow";
import { split, toggleCheck } from "../../lib/frontmatter";
import { saveEdit, type DocHandle } from "../../lib/docwrite";
import type { Conn } from "../../lib/conn";
import { lexBlocks, renderBlock } from "../mdrender";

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
  createEffect(() => {
    const { text, actor, seq: at } = props.row;
    const blocks = lexBlocks(split(text).body);
    const fresh = at !== seq && seq !== 0 && actor !== "user";
    seq = at;
    const next = new Map<string, HTMLElement>();
    blocks.forEach((b, i) => {
      let el = els.get(b.key);
      if (!el) {
        el = document.createElement("div");
        el.className = "blk";
        el.innerHTML = renderBlock(b);
        // The reader's own tick already shows; a flash is for what happened behind their back.
        if (fresh) el.classList.add("flash");
      }
      next.set(b.key, el);
      if (root.children[i] !== el) root.insertBefore(el, root.children[i] ?? null);
    });
    for (const [k, el] of els) if (!next.has(k)) el.remove();
    els.clear();
    next.forEach((el, k) => els.set(k, el));
  });

  const onClick = (e: MouseEvent) => {
    const t = e.target as Element;
    const a = t.closest?.("a");
    if (a) {
      if (a.dataset.ticket) props.onTicket?.(a.dataset.ticket);
      else if (a.dataset.anchor) root.querySelector(`[id="${CSS.escape(a.dataset.anchor)}"]`)?.scrollIntoView({ block: "start" });
      else if (a.dataset.doc) {
        const id = /(?:^|\/)(AT-\d+)\.md(?:#.*)?$/.exec(a.dataset.doc)?.[1];
        if (id) props.onTicket?.(id);
      } else if (a.href) window.open(a.href, "_blank", "noreferrer");
      return e.preventDefault();
    }
    if (t instanceof HTMLInputElement && t.type === "checkbox") {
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
