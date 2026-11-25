import { describe, expect, it } from "vitest";
import type { SessionRow } from "../gen/SessionRow";
import { doingStatus, groupByTicket, liveLights, ticketPrompt } from "./ticketSessions";

const row = (o: Partial<SessionRow>): SessionRow =>
  ({ id: "s", project: "p", status: "idle", alive: false, background: 0, archived: false, created_at: 0, ticket: null, ticket_guesses: [], ...o }) as SessionRow;

describe("groupByTicket", () => {
  const ids = new Set(["AT-1", "AT-2"]);
  it("prefers the tag, falls back to a guess that names a real ticket, newest first", () => {
    const g = groupByTicket(
      [
        row({ id: "a", ticket: "AT-1", created_at: 1 }),
        row({ id: "b", ticket_guesses: ["UTF-8", "AT-1"], created_at: 2 }),
        row({ id: "c", ticket_guesses: ["AT-9"] }),
        row({ id: "d", project: "other", ticket: "AT-1" }),
      ],
      "p",
      ids,
    );
    expect(g.get("AT-1")!.map((x) => [x.s.id, x.probable])).toEqual([["b", true], ["a", false]]);
    expect(g.size).toBe(1);
  });
});

describe("liveLights", () => {
  it("counts live, unarchived sessions per light", () => {
    const l = (s: Partial<SessionRow>) => ({ s: row(s), probable: false });
    expect(
      liveLights([l({ status: "running" }), l({ status: "running" }), l({ status: "waiting" }), l({ archived: true, status: "running" }), l({})]),
    ).toEqual([{ cls: "waiting", n: 1 }, { cls: "running", n: 2 }]);
    expect(liveLights(undefined)).toEqual([]);
  });
});

describe("doingStatus", () => {
  const cols = ["Backlog", "Up next", "In progress", "Done"];
  it("moves only tickets that haven't started", () => {
    expect(doingStatus(cols, "Up next")).toBe("In progress");
    expect(doingStatus(cols, "In progress")).toBeUndefined();
    expect(doingStatus(cols, "Done")).toBeUndefined();
    expect(doingStatus(["Todo", "Done"], "Todo")).toBeUndefined();
  });
});

it("ticketPrompt", () => {
  expect(ticketPrompt("AT-1", " ")).toBe("Implement AT-1 from .atelier/tickets/AT-1.md.");
  expect(ticketPrompt("AT-1", "Go slow")).toBe("Implement AT-1 from .atelier/tickets/AT-1.md.\n\nGo slow");
});
