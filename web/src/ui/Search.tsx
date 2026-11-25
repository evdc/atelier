// Finding a session by what was said in it: the search field, and the results screen.

import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import type { SearchHit } from "../gen/SearchHit";
import { tauri } from "../lib/openin";
import { go, href, replace, route } from "../lib/router";
import { latest, plain, snippetParts } from "../lib/search";
import { dotClass } from "../lib/status";
import { ago } from "../lib/time";
import { useApp } from "./context";

const DEBOUNCE_MS = 150;

/** Typing goes to the search screen (scoped to `project` when given); the field always shows its query. */
export function SearchField(props: { project?: string; class?: string; ref?: (el: HTMLInputElement) => void }) {
  const { projects } = useApp();
  const q = () => {
    const r = route();
    return r.name === "search" ? r.q : "";
  };
  const scope = () => {
    const r = route();
    return r.name === "search" ? r.project : props.project;
  };
  const set = (text: string) => {
    const r = route();
    const next = { name: "search", q: text, project: scope() } as const;
    // The first keystroke is a new page; the rest refine it in place, so "back" leaves the search at once.
    if (r.name === "search") replace(next);
    else go(next);
  };
  const name = () => (scope() ? projects.get(scope()!)?.name : undefined);
  return (
    <input
      ref={props.ref}
      class={`field search-field ${props.class ?? ""}`}
      type="search"
      enterkeyhint="search"
      autocomplete="off"
      spellcheck={false}
      placeholder={name() ? `Search ${name()}` : "Search sessions"}
      aria-label="Search sessions"
      value={q()}
      onInput={(e) => set(e.currentTarget.value)}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          if (e.currentTarget.value) set("");
          else e.currentTarget.blur();
        } else if (e.key === "ArrowDown" || e.key === "Enter") {
          const first = document.querySelector<HTMLAnchorElement>(".search-results a.row");
          if (!first) return;
          e.preventDefault();
          if (e.key === "Enter") first.click();
          else first.focus();
        }
      }}
    />
  );
}

/** The search field on screen: the sidebar's, or the search screen's own when there is no sidebar. */
const visibleField = () =>
  [...document.querySelectorAll<HTMLInputElement>(".search-field")].find((el) => el.offsetParent);

/** In the desktop app ⌘F (Ctrl+F) focuses the field: the webview has no find of its own to shadow. In a browser
 *  the shortcut stays the browser's. */
export function focusOnFind() {
  if (!tauri()) return;
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "f" || !(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
    const el = visibleField();
    if (!el) return;
    e.preventDefault();
    el.focus();
    el.select();
  };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
}

export function SearchView(props: { q: string; project?: string }) {
  const { conn, projects } = useApp();
  // null: nothing asked yet (or the field was cleared).
  const [hits, setHits] = createSignal<SearchHit[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const ids = latest();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let first = true;

  createEffect(
    on([() => props.q.trim(), () => props.project], ([q, project]) => {
      clearTimeout(timer);
      const id = ids.next();
      const delay = first ? 0 : DEBOUNCE_MS;
      first = false;
      if (!q) {
        setHits(null);
        setError(null);
        return;
      }
      // A query that arrives with the page (a link, "back") runs at once; typing waits for a pause.
      timer = setTimeout(
        () =>
          conn.call("search.query", { q, project }).then(
            (r) => {
              if (!ids.isLatest(id)) return;
              setHits(r as SearchHit[]);
              setError(null);
            },
            (e: Error) => ids.isLatest(id) && setError(e.message),
          ),
        delay,
      );
    }),
  );
  onCleanup(() => clearTimeout(timer));

  const scopeName = () => (props.project ? (projects.get(props.project)?.name ?? props.project) : undefined);

  // Arrow keys walk the results; up from the first goes back to the field.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = [...(e.currentTarget as HTMLElement).querySelectorAll<HTMLAnchorElement>("a.row")];
    const i = rows.indexOf(document.activeElement as HTMLAnchorElement);
    if (i < 0) return;
    e.preventDefault();
    const next = rows[i + (e.key === "ArrowDown" ? 1 : -1)];
    if (next) next.focus();
    else if (e.key === "ArrowUp") visibleField()?.focus();
  };

  return (
    <section class="list search">
      <header class="list-h">
        <h2>{scopeName() ? `Search in ${scopeName()}` : "Search"}</h2>
        <Show when={props.project}>
          <a class="btn quiet" href={href({ name: "search", q: props.q })}>
            All projects
          </a>
        </Show>
      </header>
      <div class="search-top">
        <SearchField class="page-search" ref={(el) => !props.q && queueMicrotask(() => el.offsetParent && el.focus())} />
      </div>
      <div class="pane search-results" onKeyDown={onKey}>
        <Show when={error()}>
          <p class="search-note err">{error()}</p>
        </Show>
        <Show
          when={hits()}
          fallback={<p class="search-note faint">Find a session by anything said in it: a file, an error, a phrase.</p>}
        >
          {(list) => (
            <Show when={list().length} fallback={<p class="search-note faint">Nothing matches.</p>}>
              <For each={list()}>
                {(h) => <HitRow h={h} projectName={props.project ? undefined : projects.get(h.project)?.name} />}
              </For>
            </Show>
          )}
        </Show>
      </div>
    </section>
  );
}

function HitRow(props: { h: SearchHit; projectName?: string }) {
  const { sessions } = useApp();
  const h = () => props.h;
  const row = () => sessions.get(h().session);
  // A title hit's snippet is the title itself: mark it there rather than repeat it.
  const titleHit = () => h().role === "title" && plain(h().snippet) === h().title;
  return (
    <a class="row hit" href={href({ name: "sessions", project: h().project, session: h().session, at: h().seq })}>
      <i class={`st ${row() ? dotClass(row()!) : "idle"}`} />
      <span class="t">{titleHit() ? <Marked s={h().snippet} /> : (row()?.title ?? h().title)}</span>
      <span class="when">{ago(row()?.updated_at ?? h().updated_at)}</span>
      <Show when={!titleHit()}>
        <span class="snip">
          <Show when={h().role !== "title"}>
            <span class="who">{h().role === "user" ? "you" : h().role}</span>
          </Show>
          <Marked s={h().snippet} />
        </span>
      </Show>
      <span class="m">
        <Show when={props.projectName}>
          <span>{props.projectName}</span>
        </Show>
        <Show when={h().hits > 1}>
          <span>{h().hits} matches</span>
        </Show>
        <Show when={row()?.archived ?? h().archived}>
          <span class="faint">archived</span>
        </Show>
      </span>
    </a>
  );
}

function Marked(props: { s: string }) {
  return <For each={snippetParts(props.s)}>{(part) => (part.mark ? <mark>{part.text}</mark> : part.text)}</For>;
}
