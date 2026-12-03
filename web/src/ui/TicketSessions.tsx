import { createSignal, For, Show } from "solid-js";
import type { Effort } from "../gen/Effort";
import type { ProjectRow } from "../gen/ProjectRow";
import type { TicketRow } from "../gen/TicketRow";
import { EFFORTS, effortLabel, MODELS } from "../lib/agentSettings";
import { doingStatus, ticketPrompt, type OnTicket } from "../lib/ticketSessions";
import { useApp } from "./context";
import { SessionRowLink } from "./SessionRowLink";

const moveKey = (project: string) => `atelier.ticket-start-moves.${project}`;
const remembered = (project: string) => {
  try {
    return localStorage.getItem(moveKey(project)) !== "no";
  } catch {
    return true;
  }
};

/** The ticket's sessions and a row to start another on it. */
export function TicketSessions(props: { project: ProjectRow; ticket: TicketRow; statuses: string[]; on: OnTicket[] }) {
  const { conn } = useApp();
  const [model, setModel] = createSignal("");
  const [effort, setEffort] = createSignal<Effort | "">("");
  const [where, setWhere] = createSignal<"worktree" | "direct">(props.project.is_git ? "worktree" : "direct");
  const [note, setNote] = createSignal("");
  const [move, setMove] = createSignal(remembered(props.project.id));
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");

  const doing = () => doingStatus(props.statuses, props.ticket.status);

  async function start(e: Event) {
    e.preventDefault();
    if (busy()) return;
    setBusy(true);
    setError("");
    const t = props.ticket;
    try {
      await conn.call("session.create", {
        project: props.project.id,
        prompt: ticketPrompt(t.id, note()),
        workspace: where(),
        model: model() || undefined,
        effort: effort() || undefined,
        title: `${t.id}: ${t.title}`,
        ticket: t.id,
      });
      setNote("");
    } catch (err) {
      setError((err as Error).message);
      setBusy(false);
      return;
    }
    // The session exists either way; a refused move (the ticket changed under us) is only worth a note.
    const to = move() && doing();
    if (to) {
      await conn
        .call("ticket.update", { project: props.project.id, ticket: t.id, status: to, expect: t.status })
        .catch((err: unknown) => setError(`Started, but not moved to ${to}: ${(err as Error).message}`));
    }
    setBusy(false);
  }

  return (
    <section class="ts" aria-label="Sessions on this ticket">
      <form class="ts-start" onSubmit={start}>
        <select class="field" aria-label="Workspace" value={where()} onChange={(e) => setWhere(e.currentTarget.value as "worktree" | "direct")}>
          <option value="worktree" disabled={!props.project.is_git}>
            new worktree
          </option>
          <option value="direct">project directory</option>
        </select>
        <select class="field" aria-label="Model" value={model()} onChange={(e) => setModel(e.currentTarget.value)}>
          <option value="">default model</option>
          <For each={MODELS}>{(m) => <option value={m.value}>{m.label}</option>}</For>
        </select>
        <select class="field" aria-label="Effort" value={effort()} onChange={(e) => setEffort(e.currentTarget.value as Effort | "")}>
          <option value="">default effort</option>
          <For each={EFFORTS}>{(e) => <option value={e}>{effortLabel(e)} effort</option>}</For>
        </select>
        <input class="field ts-note" placeholder="Note for the agent (optional)" value={note()} onInput={(e) => setNote(e.currentTarget.value)} />
        <Show when={doing()}>
          {(s) => (
            <label class="ts-move faint">
              <input
                type="checkbox"
                checked={move()}
                onChange={(e) => {
                  setMove(e.currentTarget.checked);
                  try {
                    localStorage.setItem(moveKey(props.project.id), e.currentTarget.checked ? "yes" : "no");
                  } catch {
                    // not remembered this run
                  }
                }}
              />
              move to {s()}
            </label>
          )}
        </Show>
        <button class="btn dark" disabled={busy()}>
          Start a session
        </button>
      </form>
      <Show when={error()}>
        <p class="err" role="alert">{error()}</p>
      </Show>
      <Show when={props.on.length}>
        <h4 class="ts-h">Sessions on this ticket</h4>
        <div class="ts-list">
          <For each={props.on}>
            {(o) => (
              <div classList={{ probable: o.probable }} title={o.probable ? "Probably on this ticket: it mentions the id" : undefined}>
                <SessionRowLink s={o.s} />
              </div>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}
