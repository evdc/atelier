import { createSignal, For, onCleanup, Show } from "solid-js";
import type { DocRow } from "../../gen/DocRow";
import type { TicketRow } from "../../gen/TicketRow";
import type { Conn } from "../../lib/conn";
import { whoChanged } from "../../lib/doc";
import { saveEdit, type DocHandle } from "../../lib/docwrite";
import { setField } from "../../lib/frontmatter";
import { SIZES, statusTone } from "../../lib/tickets";
import { ago } from "../../lib/time";

/** The ticket lens: the fields of the ticket's front matter, edited in place. Each edit is one `setField` line
 *  change saved like a ticked box; the shown value follows the row, so a refused edit simply doesn't stick. */
export function TicketHeader(props: {
  t: TicketRow;
  doc: DocRow;
  conn: Conn;
  handle: DocHandle;
  statuses: string[];
  /** Status of another ticket, for the dependency chips' colour. */
  statusOf: (id: string) => string | undefined;
  sessionTitle?: string;
  onTicket: (id: string) => void;
  onOpenEditor?: () => void;
}) {
  const [fail, setFail] = createSignal("");
  let timer = 0;
  onCleanup(() => clearTimeout(timer));
  const save = (key: string, value: string | string[]) =>
    saveEdit(props.conn, props.handle, (text) => setField(text, key, value)).then(
      () => true,
      (e: unknown) => {
        setFail(e instanceof Error ? e.message : String(e));
        clearTimeout(timer);
        timer = window.setTimeout(() => setFail(""), 6000);
        return false;
      },
    );

  // An input that saves on Enter and snaps back to the row's value on Escape or when the save is refused.
  const Text = (p: { value: string; label: string; key: string; class: string }) => (
    <input
      class={p.class}
      value={p.value}
      aria-label={p.label}
      placeholder={p.label}
      size={Math.max(6, p.value.length)}
      onKeyDown={(e) => {
        const el = e.currentTarget;
        if (e.key === "Enter" && el.value.trim() !== p.value) {
          e.preventDefault();
          // Only a refused save snaps back; on success the row's patch sets the new value.
          void save(p.key, el.value.trim()).then((ok) => ok || (el.value = p.value));
          el.blur();
        } else if (e.key === "Escape" && !e.defaultPrevented) {
          el.value = p.value;
          e.stopPropagation();
          el.blur();
        }
      }}
      onBlur={(e) => (e.currentTarget.value = p.value)}
    />
  );

  const t = () => props.t;
  const statuses = () => (props.statuses.includes(t().status) || !t().status ? props.statuses : [t().status, ...props.statuses]);
  return (
    <header class="th">
      <p class="th-id">
        <span class="mono">{t().id}</span>
        <Show when={t().checks_total}>
          <span class="mono" title="Checklist">
            {t().checks_done}/{t().checks_total}
          </span>
        </Show>
        <Show when={t().problem}>
          {(p) => (
            <span class="mark" title={p()}>
              ◆ {p()}
            </span>
          )}
        </Show>
      </p>
      <h2>
        <Text class="th-title" key="title" label="Title" value={t().title} />
      </h2>
      <div class="th-fields">
        <select
          class="th-status"
          data-tone={statusTone(t().status)}
          aria-label="Status"
          value={t().status}
          onChange={(e) => {
            const el = e.currentTarget;
            void save("status", el.value).then((ok) => ok || (el.value = t().status));
          }}
        >
          <For each={statuses()}>{(s) => <option value={s} selected={s === t().status}>{s}</option>}</For>
        </select>
        <span class="th-size" role="group" aria-label="Size">
          <For each={SIZES}>
            {(s) => (
              <button classList={{ on: t().size === s }} aria-pressed={t().size === s} onClick={() => void save("size", t().size === s ? "" : s)}>
                {s}
              </button>
            )}
          </For>
        </span>
        <Text class="th-chip" key="milestone" label="Milestone" value={t().milestone} />
        <Text class="th-chip" key="area" label="Area" value={t().area} />
      </div>
      <Show when={t().depends.length}>
        <p class="th-deps">
          after{" "}
          <For each={t().depends}>
            {(d) => (
              <button class="th-dep" data-tone={statusTone(props.statusOf(d) ?? "")} onClick={() => props.onTicket(d)}>
                {d}
              </button>
            )}
          </For>
        </p>
      </Show>
      <p class="th-meta faint">
        Changed by {whoChanged(props.doc.actor, props.sessionTitle)} · {ago(props.doc.at)}
        <Show when={props.onOpenEditor}>
          {" · "}
          <button class="btn quiet" onClick={() => props.onOpenEditor!()}>
            Open in editor
          </button>
        </Show>
      </p>
      <Show when={fail()}>
        <p class="err" role="alert">{fail()}</p>
      </Show>
    </header>
  );
}
