import { For, Show } from "solid-js";
import type { TicketRow } from "../../gen/TicketRow";

/** One ticket. `status` is shown only when the column holds several (the caller says so). Opening it and
 *  drag-and-drop wrap this; it doesn't know about them. */
export function Card(props: { t: TicketRow; showStatus: boolean; selected?: boolean }) {
  const t = () => props.t;
  const meta = () => [t().size, t().area].filter(Boolean).join(" · ");
  return (
    <article class="bd-card" classList={{ sel: props.selected }} data-key={t().key} tabindex="0">
      <header>
        <span class="id">{t().id}</span>
        <Show when={t().problem}>
          {(p) => (
            <span class="mark" title={p()} aria-label={`Problem: ${p()}`}>
              ◆
            </span>
          )}
        </Show>
        <Show when={props.showStatus && t().status}>
          <span class="tag">{t().status}</span>
        </Show>
      </header>
      <h3>{t().title}</h3>
      <Show when={meta() || t().checks_total}>
        <p class="meta">
          <span>{meta()}</span>
          <Show when={t().checks_total}>
            <span class="mono">
              {t().checks_done}/{t().checks_total}
            </span>
          </Show>
        </p>
      </Show>
      <Show when={t().depends.length}>
        <p class="deps">
          after{" "}
          <For each={t().depends}>{(d, i) => <span class="mono">{i() ? `, ${d}` : d}</span>}</For>
        </p>
      </Show>
    </article>
  );
}
