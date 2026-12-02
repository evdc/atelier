import { createSignal, For, Show } from "solid-js";
import { go, href } from "../lib/router";
import { ago } from "../lib/time";
import { DirPicker } from "./DirPicker";
import { useApp } from "./context";

/** How long a card's × waits for the second click that removes the project. */
const ARM_MS = 2500;


export function ProjectsView() {
  const { conn, projects, sessions } = useApp();
  const waiting = () => sessions.list().filter((s) => s.status === "waiting" && !s.archived);
  const name = (id: string) => projects.get(id)?.name ?? "";

  const [path, setPath] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [browsing, setBrowsing] = createSignal(false);

  const [armed, setArmed] = createSignal<string | null>(null);
  const [removeError, setRemoveError] = createSignal<string | null>(null);

  // Only forgets the project; its directory and worktrees stay on disk. The server refuses while agents run.
  function remove(id: string) {
    if (armed() !== id) {
      setArmed(id);
      setTimeout(() => setArmed((a) => (a === id ? null : a)), ARM_MS);
      return;
    }
    setArmed(null);
    setRemoveError(null);
    conn.call("project.remove", { project: id }).catch((err) => setRemoveError((err as Error).message));
  }

  async function addPath() {
    if (!path().trim()) return;
    setBusy(true);
    setError(null);
    try {
      const res = (await conn.call("project.add", { path: path().trim() })) as { id: string };
      setPath("");
      setBrowsing(false);
      go({ name: "sessions", project: res.id });
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  function add(e: SubmitEvent) {
    e.preventDefault();
    void addPath();
  }

  return (
    <div class="pane">
      <div class="page">
        <header class="page-h">
          <div class="grow">
            <h1>Projects</h1>
          </div>
        </header>

        <Show when={waiting().length}>
          {/* the phone has its own Waiting tab */}
          <section class="sec waiting-sec">
            <h2>
              Waiting on you <span>{waiting().length}</span>
            </h2>
            <div>
              <For each={waiting()}>
                {(s) => (
                  <a class="row" href={href({ name: "sessions", project: s.project, session: s.id })}>
                    <i class="st waiting" />
                    <span class="t">{s.title}</span>
                    <span class="when">{ago(s.updated_at)}</span>
                    <span class="m">{name(s.project)}</span>
                  </a>
                )}
              </For>
            </div>
          </section>
        </Show>

        <section class="sec">
          <h2>
            All projects <span>{projects.list().length || ""}</span>
          </h2>
          <Show
            when={projects.list().length || !projects.ready()}
            fallback={
              <div class="empty">
                <div class="illum" />
                <p>Add a repository on the server to begin. Sessions, and later tickets and pages, live inside a project.</p>
              </div>
            }
          >
            <div class="cards">
              <For each={projects.list()}>
                {(p) => (
                  <div class="card-wrap">
                    <a class="card" href={href({ name: "sessions", project: p.id })}>
                      <h3>{p.name}</h3>
                      <span class="path" title={p.path}>
                        {p.path}
                      </span>
                      <div class="stats">
                        <span>{p.sessions === 1 ? "1 session" : `${p.sessions} sessions`}</span>
                        <Show when={p.running}>
                          <span>
                            <i class="st running" /> {p.running}
                          </span>
                        </Show>
                        <Show when={p.waiting}>
                          <span>
                            <i class="st waiting" /> {p.waiting}
                          </span>
                        </Show>
                        <span class="grow" />
                        <span class="faint">{ago(p.updated_at)}</span>
                      </div>
                    </a>
                    <button
                      type="button"
                      class="card-rm"
                      classList={{ armed: armed() === p.id }}
                      title={armed() === p.id ? "Click again to remove (files stay on disk)" : "Remove from Atelier"}
                      aria-label={armed() === p.id ? `Click again to remove ${p.name}` : `Remove ${p.name}`}
                      onClick={() => remove(p.id)}
                    >
                      {armed() === p.id ? "remove?" : "×"}
                    </button>
                  </div>
                )}
              </For>
            </div>
            <Show when={removeError()}>
              <p class="err">{removeError()}</p>
            </Show>
          </Show>
        </section>

        <section class="sec">
          <h2>Add a project</h2>
          <form class="add" onSubmit={add}>
            <input
              class="field"
              placeholder="~/Projects/my-repo — a directory on the server"
              value={path()}
              onInput={(e) => setPath(e.currentTarget.value)}
              spellcheck={false}
              autocapitalize="off"
            />
            <button
              type="button"
              class="btn quiet"
              aria-expanded={browsing()}
              onClick={() => setBrowsing(!browsing())}
            >
              Browse…
            </button>
            <button class="btn dark" disabled={busy() || !path().trim()}>
              Add
            </button>
          </form>
          <Show when={browsing()}>
            <DirPicker
              start={path().trim() || undefined}
              onPick={setPath}
              onAdd={() => void addPath()}
              busy={busy()}
            />
          </Show>
          <Show when={error()}>
            <p class="err">{error()}</p>
          </Show>
        </section>
      </div>
    </div>
  );
}
