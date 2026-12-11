import { createSignal, onCleanup, Show } from "solid-js";
import type { ProjectRow } from "../gen/ProjectRow";
import type { TicketRow } from "../gen/TicketRow";
import type { OnTicket } from "../lib/ticketSessions";
import { createDoc } from "../lib/doc";
import { Comments } from "./Comments";
import { useApp } from "./context";
import { EdgeSwipe } from "./EdgeSwipe";
import { Doc, type DocApi } from "./doc/Doc";
import { TicketHeader } from "./doc/TicketHeader";
import { LinksList, ticketItem } from "./Links";
import { TicketSessions } from "./TicketSessions";

/** One ticket's details: the header fields from its (already watched) row, the document from its own `doc` watch. */
export function TicketDetails(props: {
  project: string;
  id: string;
  ticket: TicketRow | undefined;
  /** The board's statuses, for the picker. */
  statuses: string[];
  /** Tickets are loaded; a missing one is really missing. */
  loaded: boolean;
  statusOf: (id: string) => string | undefined;
  onOpen: (id: string) => void;
  onClose: () => void;
  onOpenEditor?: (t: TicketRow) => void;
  projectRow?: ProjectRow;
  /** Sessions on this ticket, newest first. */
  on: OnTicket[];
}) {
  const { conn, sessions } = useApp();
  const path = `.atelier/tickets/${props.id}.md`;
  const doc = createDoc(conn, props.project, path);

  let sheet: HTMLElement | undefined;
  const [body, setBody] = createSignal<HTMLElement>();
  const [content, setContent] = createSignal<HTMLElement>();
  const [painted, setPainted] = createSignal(0);
  let api: DocApi | undefined;
  // Escape belongs to whatever is open on top of the board first (the move menu, the column editor).
  const onKey = (e: KeyboardEvent) =>
    e.key === "Escape" &&
    !e.defaultPrevented &&
    !document.querySelector(".bd-menu, .be") &&
    props.onClose();
  addEventListener("keydown", onKey);
  onCleanup(() => removeEventListener("keydown", onKey));

  const sessionTitle = () => {
    const a = doc.row()?.actor;
    return a?.startsWith("agent:")
      ? sessions.get(a.slice(6))?.title
      : undefined;
  };

  return (
    <aside class="bd-sheet" ref={sheet} aria-label={`Ticket ${props.id}`}>
      <EdgeSwipe target={() => sheet} onBack={props.onClose} />
      <div class="bd-sheet-bar">
        <button
          class="btn quiet back"
          onClick={props.onClose}
          aria-label="Back to the board"
        >
          ‹
        </button>
        <span class="mono faint">{props.id}</span>
        <button
          class="btn quiet close"
          onClick={props.onClose}
          aria-label="Close"
        >
          ×
        </button>
      </div>
      <div class="bd-sheet-body" ref={setBody}>
        <Show
          when={props.ticket && doc.row()}
          fallback={
            <p class="faint th-empty">
              {props.loaded && doc.ready()
                ? `No ticket ${props.id} in this project.`
                : "Loading…"}
            </p>
          }
        >
          <Doc
            row={doc.row()!}
            conn={conn}
            handle={doc.handle}
            onTicket={props.onOpen}
            onApi={(a) => (api = a)}
            onPaint={() => {
              setContent(api?.el());
              setPainted((n) => n + 1);
            }}
            header={
              <>
                <TicketHeader
                  t={props.ticket!}
                  doc={doc.row()!}
                  conn={conn}
                  handle={doc.handle}
                  statuses={props.statuses}
                  statusOf={props.statusOf}
                  sessionTitle={sessionTitle()}
                  onTicket={props.onOpen}
                  onOpenEditor={
                    props.onOpenEditor &&
                    (() => props.onOpenEditor!(props.ticket!))
                  }
                />
                <Show when={props.projectRow}>
                  {(p) => (
                    <TicketSessions
                      project={p()}
                      ticket={props.ticket!}
                      statuses={props.statuses}
                      on={props.on}
                    />
                  )}
                </Show>
                <Show
                  when={ticketItem(props.ticket!.project, props.ticket!.id)}
                  keyed
                >
                  {(item) => <LinksList item={item} />}
                </Show>
              </>
            }
          />
          <Comments
            project={props.project}
            path={path}
            text={doc.row()!.text}
            hash={doc.row()!.hash}
            content={content}
            page={body}
            painted={painted()}
            wide={false}
          />
        </Show>
      </div>
    </aside>
  );
}
