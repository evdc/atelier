import type { SessionRow } from "../gen/SessionRow";
import { dotClass, isActive } from "./status";
import { statusTone } from "./tickets";

/** A session on a ticket. `probable` ones only mention its id (sessions from before the link existed). */
export type OnTicket = { s: SessionRow; probable: boolean };

/** Which ticket a session is on: the one it was started on, else the first id it mentions that is a real ticket. */
export function ticketOf(s: SessionRow, ids: ReadonlySet<string>): { id: string; probable: boolean } | undefined {
  if (s.ticket) return { id: s.ticket, probable: false };
  const g = s.ticket_guesses.find((g) => ids.has(g));
  return g ? { id: g, probable: true } : undefined;
}

/** Every project session grouped by its ticket, newest first. `ids` are the project's ticket ids. */
export function groupByTicket(all: readonly SessionRow[], project: string, ids: ReadonlySet<string>): Map<string, OnTicket[]> {
  const out = new Map<string, OnTicket[]>();
  for (const s of all) {
    if (s.project !== project) continue;
    const t = ticketOf(s, ids);
    if (!t) continue;
    const list = out.get(t.id);
    if (list) list.push({ s, probable: t.probable });
    else out.set(t.id, [{ s, probable: t.probable }]);
  }
  for (const list of out.values()) list.sort((a, b) => b.s.created_at - a.s.created_at);
  return out;
}

/** Live sessions on a card, as status-light classes with a count each; order is stable (needs-you first). */
export function liveLights(list: readonly OnTicket[] | undefined): { cls: string; n: number }[] {
  const n = new Map<string, number>();
  for (const { s } of list ?? []) if (!s.archived && (s.alive || isActive(s))) n.set(dotClass(s), (n.get(dotClass(s)) ?? 0) + 1);
  return ["waiting", "running", "background", "idle", "failed"].filter((c) => n.has(c)).map((cls) => ({ cls, n: n.get(cls)! }));
}

/** The status "Start" moves a ticket to: the first in-flight one, unless the ticket is already in flight or done. */
export function doingStatus(statuses: readonly string[], current: string): string | undefined {
  if (statusTone(current)) return undefined;
  return statuses.find((s) => statusTone(s) === "live");
}

/** The prompt a ticket-started session gets. */
export const ticketPrompt = (id: string, note: string): string =>
  `Implement ${id} from .atelier/tickets/${id}.md.${note.trim() ? `\n\n${note.trim()}` : ""}`;
