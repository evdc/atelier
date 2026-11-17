import { describe, expect, it } from "vitest";
import { lexBlocks, renderBlock, renderMarkdown, safeHref } from "./mdrender";

describe("renderMarkdown sanitizer", () => {
  it("escapes script tags", () => {
    const h = renderMarkdown("hi <script>alert(1)</script>");
    expect(h).not.toContain("<script");
    expect(h).toContain("&lt;script&gt;");
  });
  it("escapes block-level html and on* attributes", () => {
    const h = renderMarkdown('<img src=x onerror="alert(1)">\n\n<div onclick="x()">a</div>');
    expect(h).not.toMatch(/<img|<div/);
    expect(h).toContain("&lt;img");
  });
  it("drops javascript: links but keeps text", () => {
    for (const src of ["[x](javascript:alert(1))", "[x](JaVaScRiPt:alert(1))", "[x](data:text/html;base64,AAAA)", "[x](/rel)"]) {
      const h = renderMarkdown(src);
      expect(h).not.toContain("<a");
      expect(h).toContain("x");
    }
  });
  it("allows http(s) and mailto, opened safely", () => {
    const h = renderMarkdown("[a](https://e.com/?q=1&r=\"2\") [m](mailto:a@b.c)");
    expect(h).toContain('rel="noreferrer noopener"');
    expect(h).toContain('target="_blank"');
    expect(h).toContain("mailto:a@b.c");
    expect(h).not.toContain('"2"');
  });
  it("rejects control-char scheme obfuscation", () => {
    expect(safeHref("java\nscript:alert(1)")).toBeNull();
    expect(safeHref(" javascript:alert(1)")).toBeNull();
  });
  it("does not emit images", () => {
    expect(renderMarkdown("![alt](https://e.com/x.png)")).not.toContain("<img");
  });
  it("renders fences, lists and tables", () => {
    expect(renderMarkdown("```js\nlet a<b\n```")).toContain("<pre><code");
    expect(renderMarkdown("- a\n- b")).toContain("<ul>");
    expect(renderMarkdown("|a|b|\n|-|-|\n|1|2|")).toContain("<table>");
  });
});

describe("document rendering", () => {
  const html = (src: string) => lexBlocks(src).map(renderBlock).join("");
  it("gives headings anchors and ticket ids in-app links, but not inside code or links", () => {
    expect(html("## Why AT-042?")).toBe(
      '<h2 id="why-at-042">Why <a data-ticket="AT-042" tabindex="0">AT-042</a>?</h2>\n',
    );
    expect(html("`AT-1` and [AT-2](https://x.test)")).not.toContain("data-ticket");
  });
  it("turns relative .md and #anchor links into in-app links, drops other relative ones", () => {
    expect(html("[a](AT-1.md) [b](#why) [c](x/y.png)")).toBe(
      '<p><a data-doc="AT-1.md" tabindex="0">a</a> <a data-anchor="why" tabindex="0">b</a> c</p>\n',
    );
    expect(html("[x](javascript:alert(1))")).toBe("<p>x</p>\n");
  });
  it("enables task items and records each one's text", () => {
    const h = html("- [ ] one **b**\n- [x] two\n");
    expect(h).toContain('<li data-t="one **b**"><input type="checkbox"> ');
    expect(h).toContain('<input type="checkbox" checked> ');
    expect(renderMarkdown("- [ ] a")).toContain("disabled");
  });
  it("keys blocks by source, telling repeats apart", () => {
    const keys = (s: string) => lexBlocks(s).map((b) => b.key);
    const a = keys("# T\n\n---\n\ntext\n\n---\n");
    expect(new Set(a).size).toBe(a.length);
    const b = keys("# T\n\n---\n\nTEXT\n\n---\n");
    expect(a.filter((k) => b.includes(k)).length).toBe(a.length - 1);
  });
});

describe("block headings", () => {
  it("marks heading blocks with the id their element gets", () => {
    const bs = lexBlocks("# One `x`\n\ntext\n\n### Two words\n");
    expect(bs.map((b) => b.heading)).toEqual([
      { depth: 1, text: "One x", id: "one-x" },
      undefined,
      { depth: 3, text: "Two words", id: "two-words" },
    ]);
  });
});
