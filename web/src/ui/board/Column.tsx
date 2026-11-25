import { For, Show, type Accessor } from "solid-js";
import type { Column as Col } from "../../lib/board";
import type { OnTicket } from "../../lib/ticketSessions";
import { Card } from "./Card";

/** A board column. Cards are keyed by row object, which `createView` keeps stable, so a status change
 *  re-renders one card in two columns. Under ~300 cards per column this needs no virtualization. */
export function Column(props: {
  col: Accessor<Col>;
  collapsed: boolean;
  onToggle: () => void;
  /** The open ticket's key. */
  selected?: string;
  /** Sessions by ticket id, for the cards' status lights. */
  sessions?: Map<string, OnTicket[]>;
}) {
  const multi = () => props.col().statuses.length > 1;
  return (
    <section class="bd-col" classList={{ shut: props.collapsed }} data-status={props.col().status ?? ""}>
      <Show
        when={!props.collapsed}
        fallback={
          <button class="strip" onClick={props.onToggle} aria-expanded="false" title={`Expand ${props.col().title}`}>
            <span class="t">{props.col().title}</span>
            <span class="n">{props.col().tickets.length}</span>
          </button>
        }
      >
        <header>
          <h2>{props.col().title}</h2>
          <span class="n">{props.col().tickets.length}</span>
          <button class="btn quiet fold" onClick={props.onToggle} aria-expanded="true" title={`Collapse ${props.col().title}`}>
            ‹
          </button>
        </header>
        <div class="cards">
          <For each={props.col().tickets}>
            {(t) => (
              <Card t={t} showStatus={multi() && t.status !== props.col().status} selected={props.selected === t.key} on={props.sessions?.get(t.id)} />
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}
