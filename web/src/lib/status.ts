// How a session's state reads at a glance. The server's status says whether a turn is running; between turns
// an agent may still be waiting on its own background work (a test run, a monitor), which is neither idle nor
// running.

import type { SessionRow } from "../gen/SessionRow";

type Row = Pick<SessionRow, "status" | "background">;

/** Status-dot class: the status, or `background` for an idle agent waiting on its own tasks. */
export const dotClass = (s: Row): string => (s.status === "idle" && s.background > 0 ? "background" : s.status);

/** "2 background tasks", or "" when there are none. */
export const backgroundLabel = (s: Row): string =>
  s.background > 0 ? `${s.background} background task${s.background === 1 ? "" : "s"}` : "";

/** Work in progress: a turn, a question for you, or the agent's background tasks. */
export const isActive = (s: Row): boolean => s.status === "running" || s.status === "waiting" || s.background > 0;
