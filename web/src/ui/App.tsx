import {
  createEffect,
  ErrorBoundary,
  lazy,
  Match,
  on,
  onCleanup,
  Show,
  Switch,
  untrack,
} from "solid-js";
import type { ProjectRow } from "../gen/ProjectRow";
import type { SessionRow } from "../gen/SessionRow";
import type { TermRow } from "../gen/TermRow";
import type { UsageRow } from "../gen/UsageRow";
import { attention, type AttentionMemo } from "../lib/attention";
import type { Conn } from "../lib/conn";
import { notifyNeedsYou, setDockBadge } from "../lib/notify";
import { route } from "../lib/router";
import { byRecent, createView } from "../lib/view";
import { trackViewport } from "../lib/viewport";
import { sidebarOpen } from "../lib/layout";
import { Ctx } from "./context";
import { AllSessionsView, NewAnywhereView, WaitingView } from "./Inbox";
import { ProjectsView } from "./ProjectsView";
import { SessionsView } from "./SessionsView";
import { TicketsView } from "./TicketsView";
import { Footer } from "./Footer";
import { Sidebar } from "./Sidebar";
import { focusOnFind, SearchView } from "./Search";
import { Tabs } from "./Tabs";
import { TerminalDrawer } from "./TerminalDrawer";

// Loaded on first open: most visits are sessions and the board.
const FilesView = lazy(() =>
  import("./FilesView").then((m) => ({ default: m.FilesView })),
);

export function App(props: { conn: Conn }) {
  const projects = createView<ProjectRow>(
    props.conn,
    "projects",
    null,
    byRecent,
  );
  const sessions = createView<SessionRow>(
    props.conn,
    "sessions",
    null,
    byRecent,
  );
  const usage = createView<UsageRow>(props.conn, "usage", null, () => 0);
  const terminals = createView<TermRow>(
    props.conn,
    "terminals",
    null,
    (a, b) => a.id - b.id,
  );
  onCleanup(trackViewport());
  focusOnFind();

  // Notify once when a session starts needing you, and while it is not on screen.
  // The first snapshot only sets the baseline (see lib/attention.ts).
  let memo: AttentionMemo | null = null;
  createEffect(() => {
    if (!sessions.ready()) return;
    const rows = sessions.list();
    const r = untrack(() => route());
    const result = attention(memo, {
      rows,
      now: Date.now(),
      viewing: {
        session: r.name === "sessions" ? (r.session ?? null) : null,
        visible: document.visibilityState === "visible",
      },
    });
    memo = result.memo;
    for (const s of result.notify) void notifyNeedsYou(s);
    setDockBadge(result.waiting);
  });

  const projectRoute = () => {
    const r = route();
    return r.name === "sessions" ? r : null;
  };

  const ticketsRoute = () => {
    const r = route();
    return r.name === "tickets" ? r : null;
  };

  const searchRoute = () => {
    const r = route();
    return r.name === "search" ? r : null;
  };

  const filesRoute = () => {
    const r = route();
    return r.name === "docs" || r.name === "doc" ? r : null;
  };

  const inSession = () => {
    const r = route();
    return r.name === "sessions" && !!r.session;
  };

  return (
    <Ctx.Provider
      value={{ conn: props.conn, projects, sessions, usage, terminals }}
    >
      <div class="app" classList={{ "side-off": !sidebarOpen() }}>
        <Sidebar />
        <main class="main">
          {/* One view failing must not take the app down with it: without a boundary Solid stops updating
              altogether and nothing can be clicked. */}
          <ErrorBoundary
            fallback={(err, reset) => (
              <Crashed err={err} reset={reset} conn={props.conn} />
            )}
          >
            <Switch>
              <Match when={projectRoute()}>
                {(r) => (
                  // Keyed by project: switching projects builds a fresh view.
                  <Show when={r().project} keyed>
                    {(project) => (
                      <SessionsView
                        project={project}
                        session={r().session}
                        creating={!!r().creating}
                      />
                    )}
                  </Show>
                )}
              </Match>
              <Match when={ticketsRoute()}>
                {(r) => (
                  <Show when={r().project} keyed>
                    {(project) => (
                      <TicketsView project={project} ticket={r().ticket} />
                    )}
                  </Show>
                )}
              </Match>
              <Match when={filesRoute()}>
                {(r) => {
                  const doc = () => {
                    const x = r();
                    return x.name === "doc" ? x : undefined;
                  };
                  return (
                    // Keyed by project: the tree stays put while files open beside it.
                    <Show when={r().project} keyed>
                      {(project) => (
                        <FilesView
                          project={project}
                          path={doc()?.path}
                          dir={(() => {
                            const x = r();
                            return x.name === "docs" ? x.dir : undefined;
                          })()}
                          session={doc()?.session}
                          anchor={doc()?.anchor}
                          lines={doc()?.lines}
                        />
                      )}
                    </Show>
                  );
                }}
              </Match>
              <Match when={searchRoute()}>
                {(r) => <SearchView q={r().q} project={r().project} />}
              </Match>
              <Match when={route().name === "waiting"}>
                <WaitingView />
              </Match>
              <Match when={route().name === "new"}>
                <NewAnywhereView />
              </Match>
              <Match when={route().name === "all"}>
                <AllSessionsView />
              </Match>
              <Match when={true}>
                <ProjectsView />
              </Match>
            </Switch>
          </ErrorBoundary>
          {/* A session's own view carries the terminal inside its column. */}
          <Show when={!inSession()}>
            <TerminalDrawer />
          </Show>
        </main>
        <Footer />
        <Tabs />
      </div>
    </Ctx.Provider>
  );
}

/** What a view that threw shows instead. Going anywhere else tries again. */
function Crashed(props: { err: unknown; reset: () => void; conn: Conn }) {
  console.error(props.err);
  createEffect(on(route, () => props.reset(), { defer: true }));
  return (
    <div class="empty crash" role="alert">
      <p>This view failed to draw.</p>
      <code>
        {props.err instanceof Error ? props.err.message : String(props.err)}
      </code>
      <Show when={props.conn.outdated()}>
        <p class="faint">
          The server is older than this app; updating it will likely fix this.
        </p>
      </Show>
      <button type="button" class="btn" onClick={() => props.reset()}>
        Try again
      </button>
    </div>
  );
}
