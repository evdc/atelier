import { createSignal } from "solid-js";

/** How many tickets the open board has, for the sidebar. The board view owns the watch; null when none is open. */
export const [ticketCount, setTicketCount] = createSignal<number | null>(null);

/** Which of the palette a status borrows, by name (statuses are free-form): done reads green, work in flight blue. */
export function statusTone(status: string): "done" | "live" | "" {
  const s = status.toLowerCase();
  return /^(done|closed|complete)/.test(s) ? "done" : /progress|doing|active|review/.test(s) ? "live" : "";
}

export const SIZES = ["S", "M", "L"] as const;
