import { describe, expect, it } from "vitest";
import type { TermRow } from "../gen/TermRow";
import { inScope, labels, pick, termScope } from "./terminal";

const row = (id: number, title: string, session?: string): TermRow => ({
  id,
  project: "p",
  session,
  cwd: "/x",
  title,
  busy: false,
  created_at: id,
});

describe("termScope", () => {
  it("is the worktree in a session, the checkout elsewhere in a project, nothing outside one", () => {
    expect(termScope({ name: "sessions", project: "p", session: "s" })).toEqual({ project: "p", session: "s" });
    expect(termScope({ name: "sessions", project: "p" })).toEqual({ project: "p" });
    expect(termScope({ name: "tickets", project: "p", ticket: "AT-1" })).toEqual({ project: "p" });
    expect(termScope({ name: "doc", project: "p", path: "a.md", session: "s" })).toEqual({ project: "p", session: "s" });
    expect(termScope({ name: "docs", project: "p" })).toEqual({ project: "p" });
    expect(termScope({ name: "projects" })).toBeNull();
    expect(termScope({ name: "waiting" })).toBeNull();
  });
});

describe("inScope", () => {
  it("keeps a session's shells and the checkout's apart", () => {
    expect(inScope(row(1, "zsh"), { project: "p" })).toBe(true);
    expect(inScope(row(1, "zsh", "s"), { project: "p" })).toBe(false);
    expect(inScope(row(1, "zsh", "s"), { project: "p", session: "s" })).toBe(true);
    expect(inScope(row(1, "zsh"), { project: "q" })).toBe(false);
  });
});

describe("labels", () => {
  it("numbers repeats only", () => {
    expect(labels([row(1, "zsh"), row(2, "cargo"), row(3, "zsh"), row(4, "zsh")])).toEqual([
      "zsh",
      "cargo",
      "zsh 2",
      "zsh 3",
    ]);
  });
});

describe("pick", () => {
  it("keeps the picked tab while it exists, else the newest", () => {
    const rows = [row(1, "a"), row(2, "b")];
    expect(pick(rows, 1)?.id).toBe(1);
    expect(pick(rows, 9)?.id).toBe(2);
    expect(pick(rows, undefined)?.id).toBe(2);
    expect(pick([], 1)).toBeUndefined();
  });
});
