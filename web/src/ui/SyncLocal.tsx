import { createSignal, For, onCleanup, Show, type Accessor } from "solid-js";
import type { SessionExport } from "../gen/SessionExport";
import type { SessionRow } from "../gen/SessionRow";
import { openIn, type OpenKind } from "../lib/openin";
import { changedHere, guessRepo, localRepo, savedRepo, saveRepo, syncLocal, syncName, type Synced } from "../lib/synclocal";
import { useApp } from "./context";

const OPEN: [OpenKind, string][] = [
  ["terminal", "Terminal"],
  ["editor", "Editor"],
  ["finder", "Finder"],
];

/**
 * "Sync here": copy the session's worktree as it is (uncommitted files too) into a worktree of the person's own
 * clone, to build and run it on this machine. Nothing is committed or pushed. Callers show it only when
 * `canSyncLocal`.
 */
export function SyncLocal(props: { row: Accessor<SessionRow> }) {
  const { conn, projects } = useApp();
  const s = props.row;
  const project = () => String(s().project);
  const [open, setOpen] = createSignal(false);
  const [repo, setRepo] = createSignal(savedRepo(project()) ?? guessRepo(projects.get(project())?.path ?? ""));
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [conflict, setConflict] = createSignal<string[] | null>(null);
  const [done, setDone] = createSignal<Synced | null>(null);
  let root!: HTMLSpanElement;

  const close = (e: Event) => {
    if (e instanceof KeyboardEvent ? e.key === "Escape" : !root.contains(e.target as Node)) toggle(false);
  };
  function toggle(next: boolean) {
    setOpen(next);
    const on = next ? document.addEventListener : document.removeEventListener;
    on.call(document, "pointerdown", close);
    on.call(document, "keydown", close);
  }
  onCleanup(() => toggle(false));

  const sync = async (force: boolean) => {
    setPending(true);
    setError(null);
    setConflict(null);
    setDone(null);
    try {
      const local = await localRepo(repo().trim());
      saveRepo(project(), repo().trim());
      const x = (await conn.call("session.export", { session: s().id, have: local.haves })) as SessionExport;
      setDone(await syncLocal(local.repo, syncName(s()), x, force));
    } catch (e) {
      const msg = (e as Error).message;
      const files = changedHere(msg);
      if (files) setConflict(files);
      else setError(msg);
    } finally {
      setPending(false);
    }
  };

  return (
    <span class="menu sync-local" ref={root}>
      <button
        class="btn quiet"
        aria-haspopup="dialog"
        aria-expanded={open()}
        title="Copy this session's files, uncommitted changes included, to this computer"
        onClick={() => toggle(!open())}
      >
        Sync here
      </button>
      <Show when={open()}>
        <div class="sync-pop" role="dialog" aria-label="Sync to this computer">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void sync(false);
            }}
          >
            <label class="cap" for="sync-repo">
              Your clone of this project
            </label>
            <div class="sync-row">
              <input
                id="sync-repo"
                class="field"
                placeholder="~/code/project"
                autocapitalize="off"
                spellcheck={false}
                value={repo()}
                onInput={(e) => setRepo(e.currentTarget.value)}
              />
              <button class="btn" type="submit" disabled={pending() || !repo().trim()}>
                {pending() ? "Syncing…" : "Sync"}
              </button>
            </div>
          </form>
          <p class="faint">
            Into its own worktree of that clone; your checkout isn't touched. Sync again to catch up.
          </p>
          <Show when={error()}>{(e) => <p class="err">{e()}</p>}</Show>
          <Show when={conflict()}>
            {(files) => (
              <div class="err">
                <p>
                  {files().length === 1 ? "A file was" : `${files().length} files were`} changed here since the last sync:{" "}
                  {files().slice(0, 5).join(", ")}
                  {files().length > 5 ? "…" : ""}
                </p>
                <button class="btn danger" disabled={pending()} onClick={() => void sync(true)}>
                  Overwrite them
                </button>
              </div>
            )}
          </Show>
          <Show when={done()}>
            {(d) => (
              <>
                <p>
                  {d().created ? "Synced to" : "Updated"} <code>{d().path}</code>
                </p>
                <div class="sync-row">
                  <For each={OPEN}>
                    {([kind, label]) => (
                      <button class="btn quiet" onClick={() => openIn(kind, d().path).catch((e) => setError(String(e)))}>
                        {label}
                      </button>
                    )}
                  </For>
                </div>
              </>
            )}
          </Show>
        </div>
      </Show>
    </span>
  );
}
