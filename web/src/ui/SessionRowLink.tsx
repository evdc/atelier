import { createSignal, Show } from "solid-js";
import type { SessionRow } from "../gen/SessionRow";
import { rowSwipe, rowSwipeCommits } from "../lib/phone";
import { href } from "../lib/router";
import { backgroundLabel, dotClass } from "../lib/status";
import { ago } from "../lib/time";
import { useApp } from "./context";

/** One session in a list. `projectName` is shown in cross-project lists.
 *  On touch, swiping left archives it. */
export function SessionRowLink(props: {
  s: SessionRow;
  on?: boolean;
  projectName?: string;
  /** Spawn depth in a nested list: one indent per level. */
  depth?: number;
  /** Spawned sessions folded away under this (archived) row. */
  hidden?: number;
  /** Whether this row has spawned sessions to fold, and the handler that folds them. A caret is drawn when set. */
  fold?: { kids: number; open: boolean; toggle: () => void };
  /** Name the parent, for lists where the child isn't shown under it (the inbox). */
  showParent?: boolean;
}) {
  const { conn, sessions } = useApp();
  const parent = () => (props.showParent && s().parent ? sessions.get(s().parent as string) : undefined);
  const s = () => props.s;
  const [armed, setArmed] = createSignal(false);
  let el: HTMLAnchorElement | undefined;
  let start: { id: number; x: number; y: number; live: boolean } | null = null;
  let dx = 0;
  let frame = 0;
  let swiped = false;

  const paint = () => {
    frame = 0;
    if (el) el.style.transform = dx < 0 ? `translateX(${dx}px)` : "";
    setArmed(rowSwipeCommits(dx, el?.offsetWidth ?? 360));
  };
  const reset = () => {
    start = null;
    dx = 0;
    cancelAnimationFrame(frame);
    paint();
    setArmed(false);
  };

  return (
    <div class="swipe" style={props.depth ? { "padding-left": `${props.depth * 16}px` } : undefined}>
      <Show when={props.fold}>
        {(f) => (
          <span class="fold-slot">
            <Show when={f().kids}>
              <button
                type="button"
                class="fold"
                classList={{ open: f().open }}
                aria-expanded={f().open}
                aria-label={f().open ? "Hide spawned sessions" : `Show ${f().kids} spawned session${f().kids === 1 ? "" : "s"}`}
                onClick={f().toggle}
              >
                ›
              </button>
            </Show>
          </span>
        )}
      </Show>
      <span class="swipe-act" classList={{ armed: armed() }} aria-hidden="true">
        Archive
      </span>
      <a
        ref={el}
        class="row"
        classList={{ on: !!props.on }}
        href={href({ name: "sessions", project: s().project, session: s().id })}
        onPointerDown={(e) => {
          if (e.pointerType !== "touch") return;
          start = { id: e.pointerId, x: e.clientX, y: e.clientY, live: false };
          swiped = false;
        }}
        onPointerMove={(e) => {
          if (!start || e.pointerId !== start.id) return;
          const v = rowSwipe(e.clientX - start.x, e.clientY - start.y);
          if (v === null) return reset();
          if (v === "pending") return;
          if (!start.live) {
            start.live = true;
            el?.setPointerCapture(e.pointerId);
          }
          dx = v;
          if (!frame) frame = requestAnimationFrame(paint);
        }}
        onPointerUp={(e) => {
          if (!start || e.pointerId !== start.id) return;
          const commit = start.live && rowSwipeCommits(e.clientX - start.x, el?.offsetWidth ?? 360);
          swiped = start.live;
          reset();
          if (commit && !s().archived) conn.call("session.archive", { session: s().id }).catch(() => {});
        }}
        onPointerCancel={reset}
        // A drag that ends over the link would otherwise also navigate.
        onClick={(e) => {
          if (swiped) {
            e.preventDefault();
            swiped = false;
          }
        }}
      >
        <i class={`st ${dotClass(s())}`} />
        <span class="t">{s().title}</span>
        <span class="when">{ago(s().updated_at)}</span>
        <span class="m">
          <Show when={s().status === "waiting"}>
            <span class="needs">waiting on you</span>
          </Show>
          <Show when={backgroundLabel(s())}>{(l) => <span class="bg">{l()}</span>}</Show>
          <Show when={s().archived}>
            <span class="faint">archived</span>
          </Show>
          <Show when={props.projectName}>
            <span>{props.projectName}</span>
          </Show>
          <Show when={parent()}>{(p) => <span class="prov">spawned by "{p().title}"</span>}</Show>
          <Show when={props.hidden}>
            <span class="faint">+{props.hidden} spawned</span>
          </Show>
          <Show when={s().imported}>
            <span>imported</span>
          </Show>
          <span>{s().workspace.branch ?? "project dir"}</span>
        </span>
      </a>
    </div>
  );
}
