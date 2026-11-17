import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { lexBlocks, renderBlock } from "../ui/mdrender";
import { setField, split, toggleCheck } from "./frontmatter";

const dir = new URL("../../../.atelier/tickets/", import.meta.url);
const tickets = readdirSync(dir)
  .filter((n) => /^AT-\d+\.md$/.test(n))
  .map((n) => [n, readFileSync(new URL(n, dir), "utf8")] as const);

const diffCount = (a: string, b: string) => {
  const x = a.split("\n");
  const y = b.split("\n");
  let lo = 0;
  while (x[lo] === y[lo] && lo < x.length && lo < y.length) lo++;
  let ex = x.length;
  let ey = y.length;
  while (ex > lo && ey > lo && x[ex - 1] === y[ey - 1]) (ex--, ey--);
  return [ex - lo, ey - lo];
};

describe("setField", () => {
  const t = '---\r\nid: AT-1\r\ntitle: "One"\r\nstatus: open\r\n---\r\nbody\r\n';
  it("replaces the value and keeps key and line ending", () => {
    expect(setField(t, "status", "done")).toBe(t.replace("open", "done"));
  });
  it("inserts after title when absent, in the file's line ending", () => {
    expect(setField(t, "size", "M")).toBe(t.replace('"One"\r\n', '"One"\r\nsize: M\r\n'));
    expect(setField("---\nid: x\n---\n", "size", "M")).toBe("---\nid: x\nsize: M\n---\n");
  });
  it("quotes when needed and writes lists", () => {
    expect(setField(t, "title", 'A: "b"')).toContain('title: "A: \\"b\\""\r\n');
    expect(setField(t, "depends", ["AT-1", "AT-2"])).toContain("depends: [AT-1, AT-2]\r\n");
    expect(setField(t, "depends", [])).toContain("depends: []\r\n");
  });
  it("keeps indentation and a BOM", () => {
    expect(setField("\u{feff}---\n  status: a\n---\n", "status", "b")).toBe("\u{feff}---\n  status: b\n---\n");
  });
  it("refuses without front matter", () => {
    expect(() => setField("# hi\n", "status", "x")).toThrow();
    expect(() => setField("---\nstatus: a\n", "status", "x")).toThrow();
  });

  it("changes exactly one line of every real ticket", () => {
    expect(tickets.length).toBeGreaterThan(10);
    for (const [name, text] of tickets) {
      for (const [key, value] of [["status", "in-progress"], ["size", "L"], ["title", 'x: "y"'], ["depends", ["AT-1"]]] as const) {
        const next = setField(text, key, value as string | string[]);
        const [removed, added] = diffCount(text, next);
        // One line replaced or inserted, or none when the file already says it.
        expect(next === text ? [0, 0] : [added], `${name} ${key}`).toEqual(next === text ? [0, 0] : [1]);
        expect(removed, `${name} ${key}`).toBeLessThanOrEqual(1);
      }
    }
  });
});

describe("toggleCheck", () => {
  const t = "---\nid: A\n---\n# T\n- [ ] one\n  - [x] two\n```\n- [ ] fenced\n```\n- [ ] three\n";
  it("flips the index-th item outside fences", () => {
    expect(toggleCheck(t, 0, "one")).toBe(t.replace("- [ ] one", "- [x] one"));
    expect(toggleCheck(t, 1, "two")).toBe(t.replace("- [x] two", "- [ ] two"));
    expect(toggleCheck(t, 2, "three")).toBe(t.replace("- [ ] three", "- [x] three"));
  });
  it("refuses when the item moved or changed", () => {
    expect(toggleCheck(t, 0, "two")).toBeNull();
    expect(toggleCheck(t, 3, "x")).toBeNull();
  });
  it("ignores checkbox-looking lines in the front matter", () => {
    expect(toggleCheck("---\nnote: - [ ] a\n---\n- [ ] b\n", 0, "b")).toBe("---\nnote: - [ ] a\n---\n- [x] b\n");
  });
  it("changes exactly one line of every real ticket, and counts like the server", () => {
    for (const [name, text] of tickets) {
      const body = split(text).body;
      const total = body.split("\n").filter((l) => /^\s*- \[[ xX]\]/.test(l)).length;
      let n = 0;
      for (let i = 0; i < total; i++) {
        const line = body.split("\n").filter((l) => /^\s*- \[[ xX]\]/.test(l))[i]!;
        const next = toggleCheck(text, i, line.replace(/^\s*- \[[ xX]\]/, "").trim());
        if (next === null) continue; // a fenced example the renderer doesn't show
        n++;
        expect(diffCount(text, next), `${name} #${i}`).toEqual([1, 1]);
      }
      expect(n, name).toBeGreaterThanOrEqual(total - 3);
    }
  });
});

describe("toggleCheck through the renderer", () => {
  const src = [
    "---\nid: A\n---\n# T\n",
    "* [ ] star item",
    "+ [x] plus item",
    "- [ ] same",
    "- [ ] same",
    "  - [ ] nested",
    "",
    "1. [ ] first",
    "2) [x] second",
    "",
    "```",
    "- [ ] fenced",
    "```",
    "- [ ] last",
    "",
  ].join("\n");
  it("flips exactly the line of each rendered item", () => {
    const html = lexBlocks(split(src).body).map(renderBlock).join("");
    const un = (s: string) => s.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
    const items = [...html.matchAll(/<li data-t="([^"]*)"/g)].map((m) => un(m[1]!));
    expect(items).toEqual(["star item", "plus item", "same", "same", "nested", "first", "second", "last"]);
    const lines = src.split("\n");
    const want = [1, 2, 3, 4, 5, 7, 8, 13].map((n) => n + 4);
    items.forEach((t, i) => {
      const next = toggleCheck(src, i, t);
      expect(next, `item ${i}`).not.toBeNull();
      const out = next!.split("\n");
      const changed = out.map((l, k) => (l !== lines[k] ? k : -1)).filter((k) => k >= 0);
      expect(changed, `item ${i}`).toEqual([want[i]]);
    });
  });
});

describe("split", () => {
  it("separates fields from body", () => {
    expect(split("---\nid: A\ntitle: \"x\"\n---\n# hi\n")).toEqual({
      fields: [["id", "A"], ["title", '"x"']],
      body: "# hi\n",
    });
    expect(split("# hi\n")).toEqual({ fields: [], body: "# hi\n" });
  });
});
