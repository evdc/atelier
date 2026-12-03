import { For, Show } from "solid-js";
import { href, route } from "../lib/router";
import { ticketCount } from "../lib/tickets";
import { sidebarOpen, toggleSidebar } from "../lib/layout";
import { useApp } from "./context";
import { SearchField } from "./Search";

export function Sidebar() {
  const { projects } = useApp();
  const current = () => {
    const r = route();
    if (r.name === "search") return r.project ?? null;
    return r.name === "sessions" || r.name === "tickets" || r.name === "docs" || r.name === "doc" ? r.project : null;
  };
  const project = () => (current() ? projects.get(current()!) : undefined);

  return (
    <aside class="side">
      <div class="brand">
        <a class="brand-link" href={href({ name: "projects" })}>
          <span class="emblem" aria-hidden="true" />
          <b>Atelier</b>
        </a>
        <button
          class="btn quiet side-toggle"
          aria-label={sidebarOpen() ? "Collapse sidebar" : "Expand sidebar"}
          title={sidebarOpen() ? "Collapse sidebar" : "Expand sidebar"}
          onClick={toggleSidebar}
        >
          {sidebarOpen() ? "‹" : "›"}
        </button>
      </div>
      <div class="side-search">
        <SearchField project={current() ?? undefined} />
      </div>
      <nav>
        <a class="it" classList={{ on: route().name === "projects" }} href={href({ name: "projects" })}>
          <span>All projects</span>
        </a>

        <Show when={projects.list().length}>
          <div class="grp cap">Projects</div>
        </Show>
        <For each={projects.list()}>
          {(p) => (
            <a class="it" classList={{ here: current() === p.id }} href={href({ name: "sessions", project: p.id })}>
              <span>{p.name}</span>
              <Show when={p.waiting} fallback={<Show when={p.running}><i class="st running" /></Show>}>
                <span class="needs">{p.waiting}</span>
              </Show>
            </a>
          )}
        </For>

        <Show when={project()}>
          {(p) => (
            <>
              <div class="grp cap">Views</div>
              <a class="it" classList={{ on: route().name === "sessions" }} href={href({ name: "sessions", project: p().id })}>
                <span>Sessions</span>
                <span class="n">{p().sessions}</span>
              </a>
              <a class="it" classList={{ on: route().name === "tickets" }} href={href({ name: "tickets", project: p().id })}>
                <span>Tickets</span>
                <Show when={ticketCount() !== null}>
                  <span class="n">{ticketCount()}</span>
                </Show>
              </a>
              <a
                class="it"
                classList={{ on: route().name === "docs" || route().name === "doc" }}
                href={href({ name: "docs", project: p().id })}
              >
                <span>Files</span>
              </a>
            </>
          )}
        </Show>
      </nav>
    </aside>
  );
}
