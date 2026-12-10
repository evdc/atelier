import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Match,
  Show,
  Switch,
  untrack,
} from "solid-js";
import type { DocEntry } from "../gen/DocEntry";
import type { FilePaths } from "../gen/FilePaths";
import {
  buildTree,
  type FileRow,
  isMarkdown,
  type Tree,
  treeRows,
} from "../lib/docpath";
import { listWidth } from "../lib/layout";
import { back, href, parentDir } from "../lib/router";
import { createView } from "../lib/view";
import { useApp } from "./context";
import { Crumbs, DocView } from "./DocView";
import { EdgeSwipe } from "./EdgeSwipe";
import { Resize } from "./Resize";

/** Folders open in each project's file tree, kept for the visit so coming back finds it as it was. */
const opened = new Map<string, Set<string>>();
const MD_KEY = "atelier.files.md";
/** Most filter matches drawn at once. */
const MATCH_MAX = 300;

const nameOf = (p: string) => p.slice(p.lastIndexOf("/") + 1);

/** The project's files: a tree of the checkout (git's view of it) beside the open file or folder. Markdown opens
 *  rendered, other text plain; mirrored `.atelier/` notes are live. */
export function FilesView(props: {
  project: string;
  path?: string;
  dir?: string;
  session?: string;
  anchor?: string;
  lines?: [number, number];
}) {
  const { conn } = useApp();
  const entries = createView<DocEntry>(
    conn,
    "docs",
    props.project,
    (a, b) => (a.path < b.path ? -1 : 1),
    "key",
  );
  const [repo, setRepo] = createSignal<FilePaths>({
    paths: [],
    truncated: false,
  });
  const [err, setErr] = createSignal("");
  const [loaded, setLoaded] = createSignal(false);
  const load = () =>
    conn
      .call("file.list", { project: props.project, all: true })
      .then((r) => {
        setRepo(r as FilePaths);
        setErr("");
      })
      .catch((e: unknown) => setErr(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoaded(true));
  void load();

  const [mdOnly, setMdOnly] = createSignal(
    localStorage.getItem(MD_KEY) === "1",
  );
  const toggleMd = (on: boolean) => {
    setMdOnly(on);
    localStorage.setItem(MD_KEY, on ? "1" : "0");
  };
  const [open, setOpen] = createSignal(new Set(opened.get(props.project)));
  const setOpened = (next: Set<string>) => {
    opened.set(props.project, next);
    setOpen(next);
  };
  const flip = (dir: string) => {
    const next = new Set(open());
    if (!next.delete(dir)) next.add(dir);
    setOpened(next);
  };

  const live = createMemo(() => new Set(entries.list().map((e) => e.path)));
  // `.atelier/` Markdown comes from the live `docs` view, which leaves out tickets (they have the board).
  const docs = createMemo(() => [
    ...new Set([
      ...repo().paths.filter(
        (p) => isMarkdown(p) && !p.startsWith(".atelier/"),
      ),
      ...live(),
    ]),
  ]);
  const all = createMemo(() => [...new Set([...repo().paths, ...live()])]);
  const tree = createMemo(() => buildTree(mdOnly() ? docs() : all()));
  // The same object for an unchanged line, so <For> keeps its DOM and opening a folder only draws its children.
  let lines = new Map<string, FileRow>();
  const rows = createMemo(() => {
    const prev = lines;
    lines = new Map();
    return treeRows(tree(), open()).map((r) => {
      const o = prev.get(r.path);
      const keep =
        o && o.open === r.open && o.depth === r.depth && o.dir === r.dir
          ? o
          : r;
      lines.set(r.path, keep);
      return keep;
    });
  });

  const [q, setQ] = createSignal("");
  const needle = () => q().trim().toLowerCase();
  const matches = createMemo(() => {
    const n = needle();
    return n
      ? (mdOnly() ? docs() : all())
          .filter((p) => p.toLowerCase().includes(n))
          .sort()
      : [];
  });

  // Opening a file or folder (a link, the crumbs, Up) reveals it in the tree.
  let pane!: HTMLDivElement;
  createEffect(() => {
    const target = props.path ?? props.dir;
    if (!target) return;
    const segs = target.split("/");
    const next = new Set(untrack(open));
    for (let i = 1; i <= segs.length - (props.path !== undefined ? 1 : 0); i++)
      next.add(segs.slice(0, i).join("/"));
    if (next.size !== untrack(open).size) setOpened(next);
    requestAnimationFrame(() =>
      pane.querySelector(".fl-row.on")?.scrollIntoView({ block: "nearest" }),
    );
  });

  const hasDetail = () => props.path !== undefined || props.dir !== undefined;
  let detail: HTMLElement | undefined;
  const link = (p: string) =>
    href({ name: "doc", project: props.project, path: p });
  const pad = (depth: number) => ({ "padding-left": `${12 + depth * 14}px` });
  const tag = (p: string) => (
    <Show when={live().has(p)}>
      <span class="faint mono fl-tag">live</span>
    </Show>
  );

  return (
    <div
      class="split"
      classList={{ "has-detail": hasDetail() }}
      style={{ "--list-w": `${listWidth()}px` }}
    >
      <section class="list" aria-label="Files">
        <header class="list-h">
          <h2>Files</h2>
          <button
            class="btn quiet"
            onClick={() => void load()}
            title="Read the file list again"
          >
            Refresh
          </button>
        </header>
        <div class="fl-tools">
          <input
            class="search-field"
            type="search"
            placeholder="Filter"
            aria-label="Filter files"
            value={q()}
            onInput={(e) => setQ(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Escape" && setQ("")}
          />
          <label class="fl-md" title="Show only Markdown documents">
            <input
              type="checkbox"
              checked={mdOnly()}
              onChange={(e) => toggleMd(e.currentTarget.checked)}
            />{" "}
            Markdown
          </label>
        </div>
        <div class="pane fl-pane" ref={pane}>
          <Show when={err()}>
            <p class="err fl-note" role="alert">
              {err()}
            </p>
          </Show>
          <Show when={repo().truncated}>
            <p class="faint fl-note">
              Showing the first {repo().paths.length} files.
            </p>
          </Show>
          <Switch>
            <Match when={needle()}>
              <For each={matches().slice(0, MATCH_MAX)}>
                {(p) => (
                  <a
                    class="fl-row"
                    classList={{ md: isMarkdown(p), on: p === props.path }}
                    href={link(p)}
                    title={p}
                  >
                    <span class="fl-name">{nameOf(p)}</span>
                    <span class="fl-in faint">{parentDir(p)}</span>
                    {tag(p)}
                  </a>
                )}
              </For>
              <Show when={matches().length > MATCH_MAX}>
                <p class="faint fl-note">
                  {matches().length - MATCH_MAX} more; narrow the filter.
                </p>
              </Show>
              <Show when={!matches().length}>
                <p class="faint fl-note">Nothing matches.</p>
              </Show>
            </Match>
            <Match when={true}>
              <For each={rows()}>
                {(r) =>
                  r.dir ? (
                    <button
                      class="fl-row dir"
                      classList={{ on: r.path === props.dir }}
                      style={pad(r.depth)}
                      aria-expanded={r.open}
                      onClick={() => flip(r.path)}
                      title={r.path}
                    >
                      <span class="fl-caret">{r.open ? "▾" : "▸"}</span>
                      <span class="fl-name">{r.name}</span>
                    </button>
                  ) : (
                    <a
                      class="fl-row"
                      classList={{
                        md: isMarkdown(r.path),
                        on: r.path === props.path,
                      }}
                      style={pad(r.depth)}
                      href={link(r.path)}
                      title={r.path}
                    >
                      <span class="fl-caret" />
                      <span class="fl-name">{r.name}</span>
                      {tag(r.path)}
                    </a>
                  )
                }
              </For>
              <Show when={loaded() && entries.ready() && !rows().length}>
                <p class="faint fl-note">No files.</p>
              </Show>
            </Match>
          </Switch>
        </div>
        <Resize label="Resize file list" />
      </section>

      <section class="detail" ref={detail}>
        <Show when={hasDetail()}>
          <EdgeSwipe target={() => detail} onBack={back} />
        </Show>
        <Show
          when={props.path}
          fallback={
            <DirView
              project={props.project}
              dir={props.dir}
              tree={tree()}
              live={live()}
              loaded={loaded()}
            />
          }
        >
          {(path) => (
            // Keyed by what is open: a link to another file is a fresh view of it.
            <Show when={`${path()}\n${props.session ?? ""}`} keyed>
              <DocView
                project={props.project}
                path={path()}
                session={props.session}
                anchor={props.anchor}
                lines={props.lines}
              />
            </Show>
          )}
        </Show>
      </section>
    </div>
  );
}

/** A folder's contents, for Up and the crumbs; the root when nothing is open. */
function DirView(props: {
  project: string;
  dir?: string;
  tree: Tree;
  live: Set<string>;
  loaded: boolean;
}) {
  const dir = () => props.dir ?? "";
  const node = () => props.tree.get(dir());
  return (
    <section class="dv" aria-label={dir() || "Files"}>
      <div class="dv-bar">
        <Show when={props.dir !== undefined}>
          <button class="btn quiet back" onClick={back} aria-label="Back">
            ‹
          </button>
        </Show>
        <Show when={dir()}>
          <a
            class="btn quiet"
            href={href({
              name: "docs",
              project: props.project,
              dir: parentDir(dir()),
            })}
            title="Up a folder"
          >
            ↑
          </a>
        </Show>
        <Crumbs project={props.project} path={dir()} />
      </div>
      <div class="dv-scroll">
        <div class="dv-page">
          <Show
            when={node()}
            fallback={
              <p class="faint th-empty">
                {props.loaded ? "No such folder." : "Loading…"}
              </p>
            }
          >
            {(n) => (
              <ul class="dv-files">
                <For each={n().dirs}>
                  {(d) => (
                    <li class="dir">
                      <a
                        href={href({
                          name: "docs",
                          project: props.project,
                          dir: d,
                        })}
                      >
                        {nameOf(d)}/
                      </a>
                    </li>
                  )}
                </For>
                <For each={n().files}>
                  {(f) => (
                    <li classList={{ md: isMarkdown(f) }}>
                      <a
                        href={href({
                          name: "doc",
                          project: props.project,
                          path: f,
                        })}
                      >
                        {nameOf(f)}
                      </a>
                      <Show when={props.live.has(f)}>
                        <span class="faint mono">live</span>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            )}
          </Show>
        </div>
      </div>
    </section>
  );
}
