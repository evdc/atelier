import { describe, expect, it } from "vitest";
import { withDefaults } from "./view";

describe("withDefaults", () => {
  it("fills what an older server leaves out of a session row", () => {
    const r = withDefaults("sessions", { id: "s", model: "opus" }) as Record<string, unknown>;
    expect(r).toMatchObject({ id: "s", model: "opus", effort: null, ticket: null, ticket_guesses: [] });
  });

  it("keeps what the server sent", () => {
    const r = withDefaults("sessions", { id: "s", effort: "high", ticket_guesses: ["AT-1"] });
    expect(r).toMatchObject({ effort: "high", ticket_guesses: ["AT-1"] });
  });

  it("gives each row its own arrays", () => {
    const a = withDefaults("sessions", { id: "a" } as { id: string; ticket_guesses?: string[] }) as { ticket_guesses: string[] };
    const b = withDefaults("sessions", { id: "b" } as { id: string; ticket_guesses?: string[] }) as { ticket_guesses: string[] };
    expect(a.ticket_guesses).not.toBe(b.ticket_guesses);
  });

  it("leaves other views alone", () => {
    const row = { id: "p" };
    expect(withDefaults("projects", row)).toBe(row);
  });
});
