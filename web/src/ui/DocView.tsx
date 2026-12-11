import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import type { DocRow } from "../gen/DocRow";
import type { FileText } from "../gen/FileText";
import { commentAnchor } from "../lib/comments";
import { createDoc } from "../lib/doc";
import type { DocHandle } from "../lib/docwrite";
import { isLive, isMarkdown, lineSpan, resolveLink } from "../lib/docpath";
import { back, go, href, parentDir } from "../lib/router";
import { Comments } from "./Comments";
import { useApp } from "./context";
import { fileItem, LinksList } from "./Links";
import { Doc, type DocApi } from "./doc/Doc";
import type { Heading } from "./mdrender";

/** Where the reader was in each document this visit, so Back finds them there (by section: heights are estimates). */
const seen = new Map<string, { h?: string; off: number; top: number }>();

/** One Markdown (or text) file: live and tickable when it is a mirrored `.atelier/` file, else a read-only
 *  snapshot from `file.read` that Refresh re-reads. */
export function DocView(props: {
  project: string;
  path: string;
  session?: string;
  anchor?: string;
  /** Show the source with these lines marked (an `at://code/…#L20-41` link), even for Markdown. */
  lines?: [number, number];
}) {
  const { conn } = useApp();
  const wantsLive = isLive(props.path, props.session);
  const md = () => isMarkdown(props.path) && !props.lines;
  const where = `${props.project}\n${props.path}\n${props.session ?? ""}`;

  const mirrored = wantsLive
    ? createDoc(conn, props.project, props.path)
    : null;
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

  // Comments: on the element holding the shown text, once it's painted; in a margin when the pane is wide enough.
  const [content, setContent] = createSignal<HTMLElement>();
  const [painted, setPainted] = createSignal(0);
  const paint = () => setPainted((n) => n + 1);
  const [page, setPage] = createSignal<HTMLElement>();
  const [wide, setWide] = createSignal(false);
  const [withMargin, setWithMargin] = createSignal(false);
  const fits = new ResizeObserver(([e]) => setWide((e?.contentRect.width ?? 0) >= 1100));
  onCleanup(() => fits.disconnect());

  const [outline, setOutline] = createSignal<Heading[]>([]);
  const [cur, setCur] = createSignal(0);
  let api: DocApi | undefined;
  let scrollEl!: HTMLDivElement;
  let heads: HTMLElement[] = [];
  const toc = createMemo(() => {
    const hs = outline();
    return md() && hs.length >= 3
      ? hs.flatMap((h, i) => (h.depth <= 3 ? [{ h, i }] : []))
      : [];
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
    queueMicrotask(
      () =>
        (heads = [...scrollEl.querySelectorAll<HTMLElement>(".blk[data-h]")]),
    );
  });

  const openDoc = (link: string) => {
    const r = resolveLink(props.path, link);
    if (r)
      go({
        name: "doc",
        project: props.project,
        path: r.path,
        session: props.session,
        anchor: r.anchor,
      });
  };
  const jump = (h: Heading) => api?.scrollTo(h.id);

  const outlineList = (close?: boolean) => (
    <ul>
      <For each={toc()}>
        {(t) => (
          <li>
            <a
              classList={{ on: t.i === cur() }}
              style={{
                "padding-left": `${(t.h.depth - minDepth()) * 12 + 4}px`,
              }}
              tabindex="0"
              onClick={(e) => {
                jump(t.h);
                if (close)
                  e.currentTarget.closest("details")?.removeAttribute("open");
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
        <Show when={!props.session}>
          <a
            class="btn quiet"
            href={href({
              name: "docs",
              project: props.project,
              dir: parentDir(props.path),
            })}
            title="Up to the folder"
          >
            ↑
          </a>
        </Show>
        <Crumbs
          project={props.project}
          path={props.path}
          session={props.session}
        />
        <Show when={!live()}>
          <span class="faint dv-note">snapshot · read-only</span>
          <button
            class="btn quiet"
            disabled={busy()}
            onClick={() => void load()}
          >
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
        <div
          class="dv-scroll"
          ref={(el) => {
            scrollEl = el;
            fits.observe(el);
          }}
          onScroll={onScroll}
        >
          <div class="dv-page" classList={{ "cm-wide": withMargin() }} ref={setPage}>
            <Show when={err()}>
              <p class="err" role="alert">
                {err()}
              </p>
            </Show>
            <Show
              when={row()}
              fallback={
                <Missing
                  live={live()}
                  ready={live() ? mirrored!.ready() : !busy()}
                  err={!!err()}
                />
              }
            >
              <Show
                when={md()}
                fallback={
                  <Source
                    text={row()!.text}
                    lines={props.lines}
                    onEl={setContent}
                    onPaint={paint}
                  />
                }
              >
                <Doc
                  row={row()!}
                  conn={conn}
                  handle={handle}
                  readOnly={!live()}
                  onApi={(a) => (api = a)}
                  onPaint={() => {
                    // Asked here, not in onApi: the element exists only once Doc has rendered.
                    setContent(api?.el());
                    paint();
                  }}
                  onOutline={setOutline}
                  onDoc={openDoc}
                  onTicket={(ticket) =>
                    go({ name: "tickets", project: props.project, ticket })
                  }
                />
              </Show>
            </Show>
            <Show when={row()}>
              {(r) => (
                <Comments
                  project={props.project}
                  path={props.path}
                  text={r().text}
                  hash={r().hash}
                  content={content}
                  page={page}
                  painted={painted()}
                  wide={wide()}
                  focus={commentAnchor(props.anchor)}
                  onMargin={setWithMargin}
                />
              )}
            </Show>
            <Show when={!props.session}>
              <LinksList
                item={fileItem(props.project, props.path)}
                title="Links to this file"
              />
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

/** A file's text, with a range of lines marked and scrolled to. Three text nodes, however big the file. */
function Source(props: {
  text: string;
  lines?: [number, number];
  onEl?: (el: HTMLElement) => void;
  onPaint?: () => void;
}) {
  const parts = createMemo(() => {
    const t = props.text;
    const l = props.lines;
    if (!l) return null;
    const [start, end] = lineSpan(t, l[0], l[1]);
    return [t.slice(0, start), t.slice(start, end), t.slice(end)] as const;
  });
  let mark: HTMLElement | undefined;
  createEffect(() => {
    if (parts())
      queueMicrotask(() => mark?.scrollIntoView({ block: "center" }));
  });
  createEffect(() => {
    void props.text;
    queueMicrotask(() => props.onPaint?.());
  });
  return (
    <Show
      when={parts()}
      fallback={
        <pre class="dv-plain" ref={props.onEl}>
          {props.text}
        </pre>
      }
    >
      {(p) => (
        <pre class="dv-plain" ref={props.onEl}>
          {p()[0]}
          <mark class="dv-range" ref={mark}>
            {p()[1]}
          </mark>
          {p()[2]}
        </pre>
      )}
    </Show>
  );
}

function Missing(props: { live: boolean; ready: boolean; err: boolean }) {
  return (
    <Show
      when={props.ready && !props.err}
      fallback={
        <Show when={!props.err}>
          <p class="faint th-empty">Loading…</p>
        </Show>
      }
    >
      <p class="faint th-empty">
        {props.live ? "No such document." : "Nothing to show."}
      </p>
    </Show>
  );
}

/** `path` as links to each folder on the way to it, starting at the project. Plain text for a session's worktree,
 *  which the Files tree doesn't show. */
export function Crumbs(props: {
  project: string;
  path: string;
  session?: string;
}) {
  const { projects } = useApp();
  const parts = () => (props.path ? props.path.split("/") : []);
  const dir = (i: number) =>
    href({
      name: "docs",
      project: props.project,
      dir: parts()
        .slice(0, i + 1)
        .join("/"),
    });
  return (
    <Show
      when={!props.session}
      fallback={<span class="mono dv-path">{props.path}</span>}
    >
      <nav class="mono dv-path dv-crumbs" aria-label="Path">
        <a href={href({ name: "docs", project: props.project, dir: "" })}>
          {projects.get(props.project)?.name ?? "/"}
        </a>
        <For each={parts()}>
          {(seg, i) => (
            <>
              <span class="faint">/</span>
              <Show when={i() < parts().length - 1} fallback={<b>{seg}</b>}>
                <a href={dir(i())}>{seg}</a>
              </Show>
            </>
          )}
        </For>
      </nav>
    </Show>
  );
}
