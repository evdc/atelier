import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { DocEntry } from "../gen/DocEntry";
import type { DocRow } from "../gen/DocRow";
import type { FilePaths } from "../gen/FilePaths";
import type { FileText } from "../gen/FileText";
import { createDoc } from "../lib/doc";
import type { DocHandle } from "../lib/docwrite";
import { byFolder, isLive, isMarkdown, resolveLink } from "../lib/docpath";
import { back, go, href } from "../lib/router";
import { createView } from "../lib/view";
import { useApp } from "./context";
import { Doc, type DocApi } from "./doc/Doc";
import type { Heading } from "./mdrender";

/** Where the reader was in each document this visit, so Back finds them there (by section: heights are estimates). */
const seen = new Map<string, { h?: string; off: number; top: number }>();

/** One Markdown (or text) file: live and tickable when it is a mirrored `.atelier/` file, else a read-only
 *  snapshot from `file.read` that Refresh re-reads. */
export function DocView(props: { project: string; path: string; session?: string; anchor?: string }) {
  const { conn } = useApp();
  const wantsLive = isLive(props.path, props.session);
  const md = isMarkdown(props.path);
  const where = `${props.project}\n${props.path}\n${props.session ?? ""}`;

  const mirrored = wantsLive ? createDoc(conn, props.project, props.path) : null;
  const [snap, setSnap] = createSignal<DocRow>();
  const [err, setErr] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let version = 0;
  const load = async () => {
    setBusy(true);
    try {
      const f = (await conn.call("file.read", {
        project: props.project,
        path: props.path,
        session: props.session,
      })) as FileText;
      setSnap({
        key: where,
        project: props.project,
        path: props.path,
        text: f.text,
        hash: f.hash,
        seq: ++version,
        actor: "user", // no flash: a refresh is the reader's own doing
        at: 0,
      });
      setErr("");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  // A mirrored file the log doesn't have (over the mirror's size cap, or not ingested yet) is read from disk.
  const live = () => wantsLive && !(mirrored!.ready() && !mirrored!.row());
  createEffect(() => {
    if (!live() && !snap() && !busy() && !err()) void load();
  });

  const row = () => (live() ? mirrored!.row() : snap());
  const handle: DocHandle = mirrored?.handle ?? {
    project: props.project,
    path: props.path,
    row,
    changed: () => Promise.reject(new Error("A snapshot can't be written")),
  };

  const [outline, setOutline] = createSignal<Heading[]>([]);
  const [cur, setCur] = createSignal(0);
  let api: DocApi | undefined;
  let scrollEl!: HTMLDivElement;
  let heads: HTMLElement[] = [];
  const toc = createMemo(() => {
    const hs = outline();
    return md && hs.length >= 3 ? hs.flatMap((h, i) => (h.depth <= 3 ? [{ h, i }] : [])) : [];
  });
  const minDepth = () => Math.min(...toc().map((t) => t.h.depth));

  // Tracks the section the reader is in, once a frame at most.
  let frame = 0;
  const track = () => {
    frame = 0;
    const top = scrollEl.scrollTop;
    let i = -1;
    while (i + 1 < heads.length && heads[i + 1]!.offsetTop - top <= 80) i++;
    setCur(Math.max(i, 0));
    const h = heads[i];
    seen.set(where, { h: h?.dataset.h, off: h ? top - h.offsetTop : 0, top });
  };
  const onScroll = () => {
    frame ||= requestAnimationFrame(track);
  };
  onCleanup(() => cancelAnimationFrame(frame));

  // After the first paint of the text: back where the reader was, or at the linked heading.
  let placed = false;
  createEffect(() => {
    const a = props.anchor;
    if (!row()) return;
    queueMicrotask(() => {
      heads = [...scrollEl.querySelectorAll<HTMLElement>(".blk[data-h]")];
      if (a) api?.scrollTo(a);
      else if (!placed) {
        const s = seen.get(where);
        if (s?.h && api?.scrollTo(s.h)) scrollEl.scrollTop += s.off;
        else if (s) scrollEl.scrollTop = s.top;
      }
      placed = true;
    });
  });
  // Edits and refreshes change which blocks have headings.
  createEffect(() => {
    outline();
    queueMicrotask(() => (heads = [...scrollEl.querySelectorAll<HTMLElement>(".blk[data-h]")]));
  });

  const openDoc = (link: string) => {
    const r = resolveLink(props.path, link);
    if (r) go({ name: "doc", project: props.project, path: r.path, session: props.session, anchor: r.anchor });
  };
  const jump = (h: Heading) => api?.scrollTo(h.id);

  const outlineList = (close?: boolean) => (
    <ul>
      <For each={toc()}>
        {(t) => (
          <li>
            <a
              classList={{ on: t.i === cur() }}
              style={{ "padding-left": `${(t.h.depth - minDepth()) * 12 + 4}px` }}
              tabindex="0"
              onClick={(e) => {
                jump(t.h);
                if (close) e.currentTarget.closest("details")?.removeAttribute("open");
              }}
              onKeyDown={(e) => e.key === "Enter" && e.currentTarget.click()}
            >
              {t.h.text}
            </a>
          </li>
        )}
      </For>
    </ul>
  );

  return (
    <section class="dv" aria-label={props.path}>
      <div class="dv-bar">
        <button class="btn quiet back" onClick={back} aria-label="Back">
          ‹
        </button>
        <span class="mono dv-path">{props.path}</span>
        <Show when={!live()}>
          <span class="faint dv-note">snapshot · read-only</span>
          <button class="btn quiet" disabled={busy()} onClick={() => void load()}>
            Refresh
          </button>
        </Show>
        <Show when={toc().length}>
          <details class="dv-menu">
            <summary class="btn quiet">Contents</summary>
            <nav aria-label="Contents">{outlineList(true)}</nav>
          </details>
        </Show>
      </div>
      <div class="dv-cols">
        <div class="dv-scroll" ref={scrollEl} onScroll={onScroll}>
          <div class="dv-page">
            <Show when={err()}>
              <p class="err" role="alert">
                {err()}
              </p>
            </Show>
            <Show when={row()} fallback={<Missing live={live()} ready={live() ? mirrored!.ready() : !busy()} err={!!err()} />}>
              <Show
                when={md}
                fallback={
                  <pre class="dv-plain">{row()!.text}</pre>
                }
              >
                <Doc
                  row={row()!}
                  conn={conn}
                  handle={handle}
                  readOnly={!live()}
                  onApi={(a) => (api = a)}
                  onOutline={setOutline}
                  onDoc={openDoc}
                  onTicket={(ticket) => go({ name: "tickets", project: props.project, ticket })}
                />
              </Show>
            </Show>
          </div>
        </div>
        <Show when={toc().length}>
          <nav class="dv-toc" aria-label="Contents">
            {outlineList()}
          </nav>
        </Show>
      </div>
    </section>
  );
}

function Missing(props: { live: boolean; ready: boolean; err: boolean }) {
  return (
    <Show when={props.ready && !props.err} fallback={<Show when={!props.err}><p class="faint th-empty">Loading…</p></Show>}>
      <p class="faint th-empty">{props.live ? "No such document." : "Nothing to show."}</p>
    </Show>
  );
}

/** The project's documents: mirrored `.atelier/` notes (live) and the repo's top-level Markdown (snapshots). */
export function DocsView(props: { project: string }) {
  const { conn, projects } = useApp();
  const entries = createView<DocEntry>(conn, "docs", props.project, (a, b) => (a.path < b.path ? -1 : 1), "key");
  const [repo, setRepo] = createSignal<string[]>([]);
  const [err, setErr] = createSignal("");
  const [loaded, setLoaded] = createSignal(false);
  const load = () =>
    conn
      .call("file.list", { project: props.project })
      .then((r) => {
        setRepo((r as FilePaths).paths);
        setErr("");
      })
      .catch((e: unknown) => setErr(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoaded(true));
  void load();

  const [q, setQ] = createSignal("");
  const groups = createMemo(() => {
    const live = new Set(entries.list().map((e) => e.path));
    const needle = q().trim().toLowerCase();
    const all = [...new Set([...repo(), ...live])].filter((p) => !needle || p.toLowerCase().includes(needle));
    return byFolder(all).map(([dir, paths]) => ({ dir, paths, live }));
  });
  const name = () => projects.get(props.project)?.name ?? "";

  return (
    <section class="dv dv-list" aria-label="Documents">
      <div class="dv-bar">
        <span class="dv-title">Docs</span>
        <span class="faint">{name()}</span>
        <input
          class="dv-filter"
          type="search"
          placeholder="Filter"
          aria-label="Filter documents"
          value={q()}
          onInput={(e) => setQ(e.currentTarget.value)}
        />
        <button class="btn quiet" onClick={() => void load()}>
          Refresh
        </button>
      </div>
      <div class="dv-scroll">
        <div class="dv-page">
          <Show when={err()}>
            <p class="err" role="alert">
              {err()}
            </p>
          </Show>
          <For each={groups()}>
            {(g) => (
              <>
                <div class="cap dv-dir">{g.dir || "Repository"}</div>
                <ul class="dv-files">
                  <For each={g.paths}>
                    {(p) => (
                      <li>
                        <a href={href({ name: "doc", project: props.project, path: p })}>{p.slice(g.dir ? g.dir.length + 1 : 0)}</a>
                        <Show when={g.live.has(p)}>
                          <span class="faint mono">live</span>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
              </>
            )}
          </For>
          <Show when={loaded() && entries.ready() && !groups().length}>
            <p class="faint th-empty">{q() ? "No document matches." : "No documents yet."}</p>
          </Show>
        </div>
      </div>
    </section>
  );
}
