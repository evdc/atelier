import { describe, expect, it } from "vitest";
import type { DocRow } from "../gen/DocRow";
import { saveEdit, type DocHandle } from "./docwrite";

const row = (text: string, hash: string): DocRow => ({ key: "P/f.md", project: "P", path: "f.md", text, hash, seq: 1, actor: "user", at: 0 });

/** A document whose file lives in `disk`; `writes` get checked against its hash, like the server does. */
function fake(initial: string, onWrite?: () => void) {
  let n = 0;
  const disk = { text: initial, hash: "h0" };
  let seen = row(initial, "h0");
  const calls: { text: string; base: string | null }[] = [];
  const conn = {
    async call(_m: string, p: { text: string; base: string | null }) {
      calls.push({ text: p.text, base: p.base });
      onWrite?.();
      if (p.base !== disk.hash) throw new Error(`stale: ${disk.hash}`);
      disk.text = p.text;
      disk.hash = `h${++n + 100}`;
      seen = row(disk.text, disk.hash);
      return null;
    },
  };
  const doc: DocHandle = {
    project: "P",
    path: "f.md",
    row: () => seen,
    changed: async (than) => {
      if (disk.hash === than) throw new Error("timed out");
      seen = row(disk.text, disk.hash);
      return seen;
    },
  };
  /** Someone else writes to the disk; our view hasn't heard yet. */
  const elsewhere = (text: string) => ((disk.text = text), (disk.hash = `x${++n}`));
  return { conn, doc, disk, calls, elsewhere };
}

describe("saveEdit", () => {
  it("writes the edit with the row's hash as base", async () => {
    const f = fake("a\nb\n");
    await saveEdit(f.conn as never, f.doc, (t) => t.replace("a", "A"));
    expect(f.calls).toEqual([{ text: "A\nb\n", base: "h0" }]);
    expect(f.disk.text).toBe("A\nb\n");
  });
  it("does nothing for an edit that changes nothing", async () => {
    const f = fake("a\n");
    await saveEdit(f.conn as never, f.doc, (t) => t);
    expect(f.calls).toEqual([]);
  });
  it("rejects a null edit without writing", async () => {
    const f = fake("a\n");
    await expect(saveEdit(f.conn as never, f.doc, () => null)).rejects.toThrow(/no longer applies/);
    expect(f.calls).toEqual([]);
  });
  it("on stale, merges into the new text and retries", async () => {
    const f = fake("a\nb\nc\n");
    f.elsewhere("a\nb\nC\n");
    await saveEdit(f.conn as never, f.doc, (t) => t.replace("a", "A"));
    expect(f.calls.length).toBe(2);
    expect(f.disk.text).toBe("A\nb\nC\n");
  });
  it("rejects when the changes overlap", async () => {
    const f = fake("a\nb\n");
    f.elsewhere("X\nb\n");
    await expect(saveEdit(f.conn as never, f.doc, (t) => t.replace("a", "A"))).rejects.toThrow(/same place/);
    expect(f.disk.text).toBe("X\nb\n");
  });
  it("gives up when the file keeps changing", async () => {
    const f = fake("a\nb\nc\nd\n", () => f.elsewhere(f.disk.text + "+\n"));
    await expect(saveEdit(f.conn as never, f.doc, (t) => t.replace("a", "A"))).rejects.toThrow(/keeps changing/);
    expect(f.calls.length).toBe(3);
  });
  it("treats a deleted file as final", async () => {
    const f = fake("a\n");
    f.conn.call = async () => {
      throw new Error("stale: gone");
    };
    await expect(saveEdit(f.conn as never, f.doc, () => "b\n")).rejects.toThrow("The file was deleted");
  });
  it("passes other errors through", async () => {
    const f = fake("a\n");
    f.conn.call = async () => {
      throw new Error("no such project");
    };
    await expect(saveEdit(f.conn as never, f.doc, () => "b\n")).rejects.toThrow("no such project");
  });
});
