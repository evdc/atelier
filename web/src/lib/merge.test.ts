import { describe, expect, it } from "vitest";
import { merge3 } from "./merge";

const L = (...l: string[]) => l.map((x) => x + "\n").join("");
const base = L("a", "b", "c", "d", "e");

describe("merge3", () => {
  it("takes the side that changed", () => {
    const mine = L("a", "B", "c", "d", "e");
    expect(merge3(base, mine, base)).toEqual({ text: mine });
    expect(merge3(base, base, mine)).toEqual({ text: mine });
  });
  it("merges hunks that don't overlap, including neighbours", () => {
    expect(merge3(base, L("a", "B", "c", "d", "e"), L("a", "b", "c", "d", "E"))).toEqual({
      text: L("a", "B", "c", "d", "E"),
    });
    expect(merge3(base, L("a", "B", "c", "d", "e"), L("a", "b", "C", "d", "e"))).toEqual({
      text: L("a", "B", "C", "d", "e"),
    });
  });
  it("accepts identical changes on both sides", () => {
    const same = L("a", "X", "c", "d", "e");
    expect(merge3(base, same, same)).toEqual({ text: same });
    expect(merge3(base, L("a", "X", "c", "d", "e"), L("a", "X", "c", "d", "e", "f"))).toEqual({
      text: L("a", "X", "c", "d", "e", "f"),
    });
  });
  it("conflicts on overlapping different changes", () => {
    const r = merge3(base, L("a", "X", "c", "d", "e"), L("a", "Y", "c", "d", "e"));
    expect(r).toEqual({ conflicts: [{ from: 1, to: 2 }] });
  });
  it("handles insertions and deletions", () => {
    expect(merge3(base, L("a", "b", "new", "c", "d", "e"), L("a", "b", "c", "e"))).toEqual({
      text: L("a", "b", "new", "c", "e"),
    });
    // Both insert at the same place: different text conflicts.
    expect(merge3(base, L("a", "m", "b", "c", "d", "e"), L("a", "t", "b", "c", "d", "e"))).toHaveProperty("conflicts");
    // One deletes a line the other edits.
    expect(merge3(base, L("a", "c", "d", "e"), L("a", "B", "c", "d", "e"))).toHaveProperty("conflicts");
  });
  it("keeps a missing final newline and line endings", () => {
    expect(merge3("a\nb", "A\nb", "a\nB")).toEqual({ text: "A\nB" });
    expect(merge3("a\r\nb\r\n", "A\r\nb\r\n", "a\r\nb\r\nc\r\n")).toEqual({ text: "A\r\nb\r\nc\r\n" });
  });
  it("copes with empty texts", () => {
    expect(merge3("", "x\n", "")).toEqual({ text: "x\n" });
    expect(merge3("", "x\n", "y\n")).toHaveProperty("conflicts");
  });
});

describe("merge3 on big inputs", () => {
  const doc = (n: number) => Array.from({ length: n }, (_, i) => `line ${i}\n`);
  it("returns quickly when both ends are rewritten", () => {
    const base = doc(3000);
    const mine = base.slice();
    mine[1500] = "mine\n";
    const theirs = base.slice();
    theirs[1] = "theirs\n";
    theirs[2990] = "theirs\n";
    const t0 = performance.now();
    const r = merge3(base.join(""), mine.join(""), theirs.join(""));
    expect(performance.now() - t0).toBeLessThan(500);
    // Coarser than ideal (their two edits are one capped region, which mine falls inside), but never a wrong merge.
    expect(r).toHaveProperty("conflicts");
    // A one-sided big change still merges.
    expect(merge3(base.join(""), mine.join(""), base.join(""))).toEqual({ text: mine.join("") });
  });
});
