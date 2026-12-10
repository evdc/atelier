// Links between things (`at://` addresses, lib/address.ts): following one, and the list of what a thing links to and
// what links to it, from the `links` view.

import { createMemo, createSignal, For, Show, useContext } from "solid-js";
import type { LinkRow } from "../gen/LinkRow";
import {
  itemOf,
  labelOf,
  parseAddress,
  relText,
  routeOf,
  type Address,
} from "../lib/address";
import { go, href } from "../lib/router";
import { createView } from "../lib/view";
import { Ctx } from "./context";

/** Follows an `at://` address written in `project`. Commits have nowhere to go yet: nothing happens. */
export function useFollow(): (url: string, project: string) => void {
  const app = useContext(Ctx);
  return (url, project) => {
    const a = parseAddress(url);
    const r = a && routeOf(a, project, (id) => app?.sessions.get(id)?.project);
    if (r) go(r);
  };
}

/** One address as a link, labelled with session titles where known. */
export function AtLink(props: { address: Address; project: string }) {
  const app = useContext(Ctx);
  const title = (id: string) => app?.sessions.get(id)?.title;
  const to = () =>
    routeOf(
      props.address,
      props.project,
      (id) => app?.sessions.get(id)?.project,
    );
  return (
    <Show
      when={to()}
      fallback={<span class="at">{labelOf(props.address, title)}</span>}
    >
      {(r) => (
        <a class="at" href={href(r())}>
          {labelOf(props.address, title)}
        </a>
      )}
    </Show>
  );
}

/** Many links between the same two things (a session naming a ticket in every message) read as one, with a count. */
interface Group {
  key: string;
  outgoing: boolean;
  rel: string;
  /** The other end, at its newest link. */
  other: Address;
  project: string;
  context: string;
  n: number;
}

const SHOWN = 12;

/** What `item` links to and what links to it, live. Renders nothing while there are none. */
export function LinksList(props: { item: string; title?: string }) {
  const app = useContext(Ctx)!;
  const view = createView<LinkRow>(
    app.conn,
    "links",
    props.item,
    (a, b) => b.seq - a.seq || Number(b.key) - Number(a.key),
    "key",
  );
  const groups = createMemo(() => {
    const by = new Map<string, Group>();
    for (const r of view.list()) {
      const outgoing = r.src === props.item;
      const url = outgoing ? r.dst_url : r.src_url;
      const other = parseAddress(url);
      if (!other) continue;
      // Grouped by the thing at the other end, not the place in it.
      const key = `${outgoing ? ">" : "<"}${r.rel} ${outgoing ? r.dst : r.src}`;
      const g = by.get(key);
      if (g) g.n++;
      else
        by.set(key, {
          key,
          outgoing,
          rel: r.rel,
          other,
          project: r.project,
          context: r.context,
          n: 1,
        });
    }
    const all = [...by.values()];
    return {
      into: all.filter((g) => !g.outgoing),
      out: all.filter((g) => g.outgoing),
    };
  });
  const any = () => groups().into.length + groups().out.length > 0;

  return (
    <Show when={any()}>
      <section class="links" aria-label="Links">
        <h4 class="cap">{props.title ?? "Links"}</h4>
        <Group label="Links here" groups={groups().into} />
        <Group label="Links from here" groups={groups().out} />
      </section>
    </Show>
  );
}

function Group(props: { label: string; groups: Group[] }) {
  const [all, setAll] = createSignal(false);
  const shown = () => (all() ? props.groups : props.groups.slice(0, SHOWN));
  return (
    <Show when={props.groups.length}>
      <p class="links-h faint">{props.label}</p>
      <ul class="links-l">
        <For each={shown()}>
          {(g) => (
            <li title={g.context || undefined}>
              <span class="links-rel faint">{relText(g.rel, g.outgoing)}</span>{" "}
              <AtLink address={g.other} project={g.project} />
              <Show when={g.n > 1}>
                <span class="faint"> ×{g.n}</span>
              </Show>
              <Show when={g.context}>
                <span class="links-ctx faint">{g.context}</span>
              </Show>
            </li>
          )}
        </For>
      </ul>
      <Show when={props.groups.length > SHOWN && !all()}>
        <button class="btn quiet links-more" onClick={() => setAll(true)}>
          {props.groups.length - SHOWN} more
        </button>
      </Show>
    </Show>
  );
}

export const sessionItem = (id: string) => `s/${id}`;
export const fileItem = (project: string, path: string) =>
  itemOf({ kind: "file", path }, project);
export const ticketItem = (project: string, id: string) =>
  itemOf({ kind: "ticket", id }, project);
