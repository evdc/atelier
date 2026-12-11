import { describe, expect, it } from "vitest";
import {
  findAll,
  formatAddress,
  itemOf,
  labelOf,
  parseAddress,
  routeOf,
} from "./address";

describe("addresses", () => {
  it("parse like the server and print canonically", () => {
    for (const [s, canon] of [
      ["at://ticket/AT-1", "at://ticket/AT-1"],
      ["at://code/a.rs", "at://doc/a.rs"],
      ["at://doc/a.rs#L9-L3", "at://code/a.rs#L3-9"],
      ["at://code/a.rs#L3-3", "at://code/a.rs#L3"],
      ["at://doc/d/x.md#some-heading", "at://doc/d/x.md#some-heading"],
      ["at://session/01a2-ff#m4", "at://session/01a2-ff#4"],
      ["at://commit/4BE81A", "at://commit/4be81a"],
      ["at://doc/my%20notes.md", "at://doc/my%20notes.md"],
    ] as const) {
      const a = parseAddress(s);
      expect(a && formatAddress(a)).toBe(canon);
      expect(parseAddress(canon)).toEqual(a);
    }
    for (const s of [
      "at://",
      "at://ticket/a/b",
      "at://doc/../x",
      "at://doc//x",
      "at://session/x#0",
      "at://commit/zz12",
      "at://note/x",
      "http://x",
    ]) {
      expect(parseAddress(s)).toBeNull();
    }
  });

  it("group a file's spellings, and a ticket's file with the ticket", () => {
    const item = (s: string) => itemOf(parseAddress(s)!, "P");
    expect(item("at://code/a.rs#L1")).toBe("p/P/file/a.rs");
    expect(item("at://doc/a.rs")).toBe("p/P/file/a.rs");
    expect(item("at://doc/.atelier/tickets/AT-3.md")).toBe("p/P/ticket/AT-3");
    expect(item("at://session/x#2")).toBe("s/x");
  });

  it("route to the thing", () => {
    const projectOf = (id: string) => (id === "s1" ? "Q" : undefined);
    const route = (s: string) => routeOf(parseAddress(s)!, "P", projectOf);
    expect(route("at://ticket/AT-1")).toEqual({
      name: "tickets",
      project: "P",
      ticket: "AT-1",
    });
    expect(route("at://doc/.atelier/tickets/AT-1.md")).toEqual({
      name: "tickets",
      project: "P",
      ticket: "AT-1",
    });
    expect(route("at://code/src/a.rs#L2-4")).toEqual({
      name: "doc",
      project: "P",
      path: "src/a.rs",
      lines: [2, 4],
    });
    expect(route("at://doc/D.md#h")).toEqual({
      name: "doc",
      project: "P",
      path: "D.md",
      anchor: "h",
    });
    expect(route("at://session/s1#7")).toEqual({
      name: "sessions",
      project: "Q",
      session: "s1",
      at: 7,
    });
    // A comment on a ticket opens its file, where the comment shows.
    expect(route("at://doc/.atelier/tickets/AT-1.md#comment-12")).toEqual({
      name: "doc",
      project: "P",
      path: ".atelier/tickets/AT-1.md",
      anchor: "comment-12",
    });
    expect(route("at://session/gone")).toBeNull();
    expect(route("at://commit/abcd")).toBeNull();
  });

  it("label briefly", () => {
    const label = (s: string) =>
      labelOf(parseAddress(s)!, (id) =>
        id === "s1" ? "Fix login" : undefined,
      );
    expect(label("at://code/src/lib.rs#L20-41")).toBe("lib.rs:20–41");
    expect(label("at://doc/DESIGN.md#source-of-truth")).toBe(
      "DESIGN.md § source of truth",
    );
    expect(label("at://doc/.atelier/tickets/AT-2.md")).toBe("AT-2");
    expect(label("at://doc/notes/plan.md#comment-12")).toBe(
      "comment #12 on plan.md",
    );
    expect(label("at://session/s1#3")).toBe("“Fix login” #3");
    expect(label("at://session/01a25889-2d40")).toBe("session 01a25889");
  });

  it("are found in text like the server finds them", () => {
    const text =
      'See at://ticket/AT-1, and [r](at://code/src/a.rs#L2-3). Also <at://session/abc#9>.\n`at://doc/DESIGN.md` and "at://commit/abcdef"; at://nope/x at:// at://ticket/AT-2.';
    expect(findAll(text).map(([, , a]) => formatAddress(a))).toEqual([
      "at://ticket/AT-1",
      "at://code/src/a.rs#L2-3",
      "at://session/abc#9",
      "at://doc/DESIGN.md",
      "at://commit/abcdef",
      "at://ticket/AT-2",
    ]);
    expect(findAll("x at://ticket/A.").map(([s, e]) => [s, e])).toEqual([
      [2, 15],
    ]);
  });
});
