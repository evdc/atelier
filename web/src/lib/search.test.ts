import { describe, expect, it } from "vitest";
import { latest, plain, snippetParts } from "./search";

describe("latest", () => {
  it("keeps only the newest request's answer", () => {
    const ids = latest();
    const a = ids.next();
    const b = ids.next();
    expect(ids.isLatest(a)).toBe(false);
    expect(ids.isLatest(b)).toBe(true);
    // Abandoning (e.g. the query was cleared) drops b's answer too.
    ids.next();
    expect(ids.isLatest(b)).toBe(false);
  });
});

describe("snippetParts", () => {
  it("splits marked terms out of the text", () => {
    expect(snippetParts("…the \u0002WAL\u0003 never \u0002truncates\u0003")).toEqual([
      { text: "…the ", mark: false },
      { text: "WAL", mark: true },
      { text: " never ", mark: false },
      { text: "truncates", mark: true },
    ]);
  });
  it("treats markup as text", () => {
    expect(snippetParts("<b>\u0002x\u0003</b>")).toEqual([
      { text: "<b>", mark: false },
      { text: "x", mark: true },
      { text: "</b>", mark: false },
    ]);
  });
  it("strips markers", () => {
    expect(plain("a \u0002b\u0003")).toBe("a b");
  });
});
