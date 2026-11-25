import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { route } from "../lib/router";
import {
  inScope,
  labels,
  pick,
  pickedIn,
  pickIn,
  saveTermHeight,
  setTermHeight,
  setTermOpen,
  termHeight,
  termOpen,
  termScope,
} from "../lib/terminal";
import "../styles/terminal.css";
import { useApp } from "./context";

/** How long a busy tab's × waits for the second click that closes it. */
const ARM_MS = 2500;

/** Shells on the server, under whatever project or session is on screen. ⌃` shows, focuses and hides it;
 *  ⌃⇧` starts another shell. The emulator is a separate chunk, fetched the first time one is shown. */
export function TerminalDrawer() {
  const { conn, terminals } = useApp();
  const scope = createMemo(() => termScope(route()), null, {
    equals: (a, b) => a?.project === b?.project && a?.session === b?.session,
  });
  const rows = createMemo(() => {
    const s = scope();
    return s ? terminals.list().filter((t) => inScope(t, s)) : [];
  });
  const names = createMemo(() => labels(rows()));
  const active = createMemo(() => {
    const s = scope();
    return s ? pick(rows(), pickedIn(s))?.id : undefined;
  });
  const shown = () => termOpen() && !!scope();

  const [error, setError] = createSignal<string | null>(null);
  const [opening, setOpening] = createSignal(false);
  const [armed, setArmed] = createSignal<number | null>(null);
  let wantFocus = false;
  let drawer!: HTMLElement;
  let body!: HTMLDivElement;

  const newShell = async () => {
    const s = scope();
    if (!s || opening()) return;
    setOpening(true);
    setError(null);
    // A guess at the size, so the first prompt is drawn about right; attaching sets it exactly.
    const cols = Math.max(20, Math.floor((body?.clientWidth || 800) / 7.6));
    const rows = Math.max(5, Math.floor((body?.clientHeight || 240) / 15.6));
    try {
      const r = (await conn.call("terminal.open", { project: s.project, session: s.session, cols, rows })) as { id: number };
      pickIn(s, r.id);
      wantFocus = true;
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setOpening(false);
    }
  };

  const close = (id: number, busy: boolean) => {
    if (busy && armed() !== id) {
      setArmed(id);
      setTimeout(() => setArmed((a) => (a === id ? null : a)), ARM_MS);
      return;
    }
    setArmed(null);
    conn.call("terminal.close", { term: id }).catch((e: Error) => setError(e.message));
  };

  const focusActive = () => {
    const id = active();
    if (id === undefined) return;
    void import("./term/live").then((m) => m.focus(id));
  };

  // Opening the drawer (not arriving somewhere with it open) starts a shell if there's none here yet.
  createEffect(
    on(
      termOpen,
      (open) => {
        if (!open || !scope()) return;
        wantFocus = true;
        if (rows().length === 0) void newShell();
        else focusActive();
      },
      { defer: true },
    ),
  );

  // ⌃` from anywhere, the terminal included: capture phase, so xterm never sees it.
  const onKey = (e: KeyboardEvent) => {
    if (e.code !== "Backquote" || !e.ctrlKey || e.metaKey || e.altKey || !scope()) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.shiftKey) {
      if (termOpen()) void newShell();
      else setTermOpen(true);
    } else if (!termOpen()) setTermOpen(true);
    else if (drawer?.contains(document.activeElement)) {
      (document.activeElement as HTMLElement | null)?.blur();
      setTermOpen(false);
    } else focusActive();
  };
  addEventListener("keydown", onKey, true);
  onCleanup(() => removeEventListener("keydown", onKey, true));

  // The shell in front, in the body. Its emulator survives this effect (see term/live.ts).
  createEffect(() => {
    const id = active();
    if (id === undefined || !shown()) return;
    const focus = wantFocus;
    wantFocus = false;
    let off: (() => void) | undefined;
    let gone = false;
    void import("./term/live")
      .then((m) => m.mount(conn, id, body, { focus, onExit: () => {} }))
      .then((o) => (gone ? o() : (off = o)))
      .catch((e: Error) => setError(e.message));
    onCleanup(() => {
      gone = true;
      off?.();
    });
  });

  const startResize = (e: PointerEvent) => {
    const el = e.currentTarget as HTMLElement;
    const y0 = e.clientY;
    const h0 = termHeight();
    const room = drawer.parentElement?.clientHeight ?? innerHeight;
    el.setPointerCapture(e.pointerId);
    el.classList.add("drag");
    const move = (m: PointerEvent) => setTermHeight(h0 + y0 - m.clientY, room);
    const up = () => {
      el.classList.remove("drag");
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
      saveTermHeight();
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };

  return (
    <Show when={shown()}>
      <section class="term" ref={drawer} style={{ height: `${termHeight()}px` }} aria-label="Terminal">
        <div
          class="term-resize"
          role="separator"
          aria-orientation="horizontal"
          aria-label="Resize terminal"
          tabindex="0"
          onPointerDown={startResize}
          onKeyDown={(e) => {
            if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
            e.preventDefault();
            setTermHeight(termHeight() + (e.key === "ArrowUp" ? 24 : -24), drawer.parentElement?.clientHeight ?? innerHeight);
            saveTermHeight();
          }}
        />
        <header class="term-h">
          <div class="term-tabs" role="tablist">
            <For each={rows()}>
              {(t, i) => (
                <div
                  class="term-tab"
                  role="tab"
                  aria-selected={t.id === active()}
                  title={`${t.busy ? `${t.title} running in ` : ""}${t.cwd}`}
                  onClick={() => {
                    const s = scope();
                    if (!s) return;
                    wantFocus = true;
                    pickIn(s, t.id);
                    if (t.id === active()) focusActive();
                  }}
                >
                  <i class="st" classList={{ running: t.busy }} />
                  <span class="term-name">{names()[i()]}</span>
                  <button
                    type="button"
                    class="term-x-btn"
                    classList={{ armed: armed() === t.id }}
                    aria-label={armed() === t.id ? `${t.title} is running: click again to close` : "Close terminal"}
                    title={armed() === t.id ? `${t.title} is running: click again to stop it` : "Close"}
                    onClick={(e) => {
                      e.stopPropagation();
                      close(t.id, t.busy);
                    }}
                  >
                    {armed() === t.id ? "close?" : "×"}
                  </button>
                </div>
              )}
            </For>
            <button
              type="button"
              class="term-new"
              title="New terminal (⌃⇧`)"
              aria-label="New terminal"
              disabled={opening()}
              onClick={() => void newShell()}
            >
              +
            </button>
          </div>
          <Show when={error()}>
            <span class="term-err" title={error() ?? ""}>
              {error()}
            </span>
          </Show>
          <span class="term-where faint">{scope()?.session ? "worktree" : "project"}</span>
          <button type="button" class="btn quiet term-hide" title="Hide (⌃`)" onClick={() => setTermOpen(false)}>
            Hide
          </button>
        </header>
        <div class="term-body" ref={body}>
          <Show when={rows().length === 0 && !opening()}>
            <div class="term-empty">
              <button type="button" class="btn quiet" onClick={() => void newShell()}>
                Open a shell in the {scope()?.session ? "session's worktree" : "project"}
              </button>
              <span class="faint">⌃⇧`</span>
            </div>
          </Show>
        </div>
      </section>
    </Show>
  );
}

/** The footer's way in: shows where shells would go, and how many there are. */
export function TerminalToggle() {
  const { terminals } = useApp();
  const scope = createMemo(() => termScope(route()));
  const here = () => {
    const s = scope();
    return s ? terminals.list().filter((t) => inScope(t, s)) : [];
  };
  return (
    <Show when={scope()}>
      <button
        type="button"
        class="term-toggle"
        aria-pressed={termOpen()}
        title={`${termOpen() ? "Hide" : "Show"} terminal (⌃\`)`}
        onClick={() => setTermOpen(!termOpen())}
      >
        <i class="st" classList={{ running: here().some((t) => t.busy) }} />
        Terminal
        <Show when={here().length > 1}>
          <span class="faint">{here().length}</span>
        </Show>
      </button>
    </Show>
  );
}
