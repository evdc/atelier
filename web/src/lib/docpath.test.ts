import { describe, expect, it } from "vitest";
import {
  buildTree,
  byFolder,
  isLive,
  lineSpan,
  resolveLink,
  treeRows,
} from "./docpath";

describe("resolveLink", () => {
  it("resolves against the document's directory", () => {
    expect(resolveLink("docs/a.md", "b.md")).toEqual({ path: "docs/b.md" });
    expect(resolveLink("docs/a.md", "./sub/b.md")).toEqual({
      path: "docs/sub/b.md",
    });
    expect(resolveLink("docs/a.md", "../DESIGN.md")).toEqual({
      path: "DESIGN.md",
    });
    expect(resolveLink("README.md", "docs/a.md")).toEqual({
      path: "docs/a.md",
    });
  });
  it("keeps the anchor and decodes", () => {
    expect(resolveLink(".atelier/n/a.md", "my%20b.md#the-log")).toEqual({
      path: ".atelier/n/my b.md",
      anchor: "the-log",
    });
    expect(resolveLink("a.md", "b.md#")).toEqual({ path: "b.md" });
  });
  it("takes a leading slash from the root, and refuses to leave it", () => {
    expect(resolveLink("docs/a.md", "/DESIGN.md")).toEqual({
      path: "DESIGN.md",
    });
    expect(resolveLink("a.md", "../x.md")).toBeNull();
    expect(resolveLink("docs/a.md", "../../x.md")).toBeNull();
  });
});

describe("docs", () => {
  it("knows what is live", () => {
    expect(isLive(".atelier/notes/n.md")).toBe(true);
    expect(isLive(".atelier/notes/n.md", "s1")).toBe(false);
    expect(isLive("DESIGN.md")).toBe(false);
  });
  it("groups by folder, root first", () => {
    expect(
      byFolder(["docs/b.md", "README.md", ".atelier/n/x.md", "docs/a.md"]),
    ).toEqual([
      ["", ["README.md"]],
      [".atelier/n", [".atelier/n/x.md"]],
      ["docs", ["docs/a.md", "docs/b.md"]],
    ]);
  });
});

describe("file tree", () => {
  const t = buildTree([
    "README.md",
    "web/src/a.ts",
    "crates/x/lib.rs",
    "web/b.md",
    "crates/x/lib.rs",
    "Cargo.toml",
  ]);
  const show = (open: string[]) =>
    treeRows(t, new Set(open)).map(
      (r) => `${"  ".repeat(r.depth)}${r.name}${r.dir ? "/" : ""}`,
    );
  it("lists folders first, closed by default", () => {
    expect(show([])).toEqual(["crates/", "web/", "Cargo.toml", "README.md"]);
  });
  it("shows the children of open folders only", () => {
    expect(show(["web", "web/src", "crates/x"])).toEqual([
      "crates/",
      "web/",
      "  src/",
      "    a.ts",
      "  b.md",
      "Cargo.toml",
      "README.md",
    ]);
  });
});

describe("lineSpan", () => {
  const t = "one\ntwo\nthree\nfour";
  const span = (a: number, b: number) => t.slice(...lineSpan(t, a, b));
  it("covers whole lines, newline included", () => {
    expect(span(2, 3)).toBe("two\nthree\n");
    expect(span(1, 1)).toBe("one\n");
    expect(span(4, 4)).toBe("four");
  });
  it("clamps past the end", () => {
    expect(span(3, 99)).toBe("three\nfour");
    expect(span(50, 60)).toBe("");
  });
});
