import { describe, expect, it } from "vitest";
import { href, parentDir, parse, type Route } from "./routes";

describe("session routes", () => {
  it("round-trips a position in the session (`?at=<seq>`)", () => {
    const r = {
      name: "sessions",
      project: "p1",
      session: "s1",
      at: 42,
    } as const;
    expect(href(r)).toBe("#/p/p1/s/s1?at=42");
    expect(parse("#/p/p1/s/s1?at=42")).toEqual(r);
  });
  it("ignores a missing or bad position", () => {
    expect(parse("#/p/p1/s/s1")).toEqual({
      name: "sessions",
      project: "p1",
      session: "s1",
    });
    expect(parse("#/p/p1/s/s1?at=x")).toEqual({
      name: "sessions",
      project: "p1",
      session: "s1",
    });
  });
});

describe("tickets route", () => {
  it("round-trips", () => {
    expect(href({ name: "tickets", project: "p 1" })).toBe("#/p/p%201/tickets");
    expect(parse("#/p/p%201/tickets")).toEqual({
      name: "tickets",
      project: "p 1",
    });
  });
  it("opens a ticket's details", () => {
    expect(href({ name: "tickets", project: "p", ticket: "AT-042" })).toBe(
      "#/p/p/tickets/AT-042",
    );
    expect(parse("#/p/p/tickets/AT-042")).toEqual({
      name: "tickets",
      project: "p",
      ticket: "AT-042",
    });
    expect(parse("#/p/p/tickets/")).toEqual({ name: "tickets", project: "p" });
  });
});

describe("doc routes", () => {
  it("round-trips a path, a session and an anchor", () => {
    const r = {
      name: "doc",
      project: "p 1",
      path: "docs/my notes/a b.md",
    } as const;
    expect(href(r)).toBe("#/p/p%201/doc/docs/my%20notes/a%20b.md");
    expect(parse(href(r))).toEqual(r);
    const s = {
      name: "doc",
      project: "p",
      path: "DESIGN.md",
      session: "s1",
      anchor: "log",
    } as const;
    expect(href(s)).toBe("#/p/p/doc/DESIGN.md?session=s1&h=log");
    expect(parse(href(s))).toEqual(s);
  });
  it("carries a line range", () => {
    const r: Route = {
      name: "doc",
      project: "p",
      path: "src/a.rs",
      lines: [3, 9],
    };
    expect(href(r)).toBe("#/p/p/doc/src/a.rs?L=3-9");
    expect(parse(href(r))).toEqual(r);
    expect(parse("#/p/p/doc/a.rs?L=4")).toEqual({
      name: "doc",
      project: "p",
      path: "a.rs",
      lines: [4, 4],
    });
    expect(parse("#/p/p/doc/a.rs?L=0")).toEqual({
      name: "doc",
      project: "p",
      path: "a.rs",
    });
  });
  it("without a path it is the list", () => {
    expect(href({ name: "docs", project: "p" })).toBe("#/p/p/doc");
    expect(parse("#/p/p/doc")).toEqual({ name: "docs", project: "p" });
    expect(parse("#/p/p/doc/")).toEqual({ name: "docs", project: "p" });
    expect(href({ name: "docs", project: "p", dir: "a b/c" })).toBe(
      "#/p/p/doc?dir=a+b%2Fc",
    );
    expect(parse("#/p/p/doc?dir=a+b%2Fc")).toEqual({
      name: "docs",
      project: "p",
      dir: "a b/c",
    });
    expect(parse("#/p/p/doc?dir=")).toEqual({
      name: "docs",
      project: "p",
      dir: "",
    });
    expect(parentDir("a/b/c.md")).toBe("a/b");
    expect(parentDir("c.md")).toBe("");
  });
});

describe("search routes", () => {
  it("round-trips a query, across projects or in one", () => {
    const all = { name: "search", q: "wal checkpoint & co" } as const;
    expect(href(all)).toBe("#/search?q=wal+checkpoint+%26+co");
    expect(parse(href(all))).toEqual(all);
    const scoped = { name: "search", q: "a/b?c", project: "p 1" } as const;
    expect(parse(href(scoped))).toEqual(scoped);
  });
  it("an empty query is the bare screen", () => {
    expect(href({ name: "search", q: "" })).toBe("#/search");
    expect(href({ name: "search", q: "", project: "p" })).toBe("#/p/p/search");
    expect(parse("#/search")).toEqual({ name: "search", q: "" });
    expect(parse("#/p/p/search")).toEqual({
      name: "search",
      q: "",
      project: "p",
    });
  });
});
