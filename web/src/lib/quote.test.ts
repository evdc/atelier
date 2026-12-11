import { describe, expect, it } from "vitest";
import type { Quote } from "../gen/Quote";
import { find, prepare, quoteAt } from "./quote";

const q = (exact: string, prefix = "", suffix = ""): Quote => ({ exact, prefix, suffix, hash: "" });
const at = (text: string, quote: Quote) => {
  const f = find(prepare(text), quote);
  return f && [text.slice(f.start, f.end), f.exact];
};

// The same cases as crates/atelier-core/src/quote.rs: the two must agree.
describe("quote", () => {
  it("finds rendered quotes in source and back", () => {
    const src = "## Plan\n\n- Use **SQLite** for the log,\n  not files.\n";
    expect(at(src, q("SQLite for the log, not files"))).toEqual(["SQLite** for the log,\n  not files", true]);
    const rendered = "Plan\nUse SQLite for the log, not files.";
    expect(at(rendered, q("**SQLite** for", "- Use "))).toEqual(["SQLite for", true]);
  });

  it("lets context break ties", () => {
    const text = "the cat sat. the cat ran. the cat hid.";
    expect(find(prepare(text), q("the cat", "ran. ", " hid"))!.start).toBe(26);
    expect(find(prepare(text), q("the cat"))!.start).toBe(0);
  });

  it("survives unrelated edits and small edits to the quote", () => {
    const quote = q("comments survive edits by quoting the text", "Anchors: ", " they are about.");
    const edited = "New intro.\n\nAnchors: comments survive most edits by quoting the text they are about.";
    expect(at(edited, quote)).toEqual(["comments survive most edits by quoting the text", false]);
    expect(at("Totally different words in this document now, nothing in common at all.", quote)).toBeNull();
  });

  it("takes context around a selection, and finds punctuation only literally", () => {
    const text = "one\ntwo three\nfour";
    const s = text.indexOf("three");
    expect(quoteAt(text, s, s + 5, "h")).toEqual({ exact: "three", prefix: "one\ntwo ", suffix: "\nfour", hash: "h" });
    expect(at(text, q("--"))).toBeNull();
    expect(at("a => b", q("=>"))).toEqual(["=>", true]);
  });

  it("maps offsets back through characters outside the BMP", () => {
    const text = "😀 héllo wörld 😀";
    expect(at(text, q("wörld"))).toEqual(["wörld", true]);
  });
});
