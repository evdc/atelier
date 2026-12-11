import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { folds, type Lang, langOf, type State, tokenize } from "./syntax";

/** `kind:text` for each coloured token of each line, carrying state down. */
function kinds(lang: Lang, src: string): string[][] {
  let state: State = "";
  return src.split("\n").map((l) => {
    const r = tokenize(lang, l, state);
    state = r.state;
    return r.toks.filter((t) => t.kind).map((t) => `${t.kind}:${t.text}`);
  });
}

describe("langOf", () => {
  it("goes by extension, or by name", () => {
    expect(langOf("web/src/a.tsx")).toBe(langOf("b.js"));
    expect(langOf("Makefile")).toBe(langOf("x.sh"));
    expect(langOf("crates/x/src/lib.rs")).not.toBeNull();
  });
  it("leaves prose and the unknown plain", () => {
    expect(langOf("README.md")).toBeNull();
    expect(langOf("notes.txt")).toBeNull();
    expect(langOf("LICENSE")).toBeNull();
  });
});

describe("tokenize", () => {
  const ts = langOf("a.ts")!;
  const rs = langOf("a.rs")!;
  const py = langOf("a.py")!;

  it("colours keywords, calls, strings, numbers and comments", () => {
    expect(kinds(ts, `const x = f("a\\"b", 0x1f); // done`)).toEqual([
      ["kw:const", "fn:f", 'str:"a\\"b"', "num:0x1f", "com:// done"],
    ]);
  });
  it("keeps a member plain whatever its name", () => {
    expect(kinds(ts, "e.type; xs.map(f); type T = 1")).toEqual([["fn:map", "kw:type", "num:1"]]);
  });
  it("carries block comments and template strings across lines", () => {
    expect(kinds(ts, "a /* one\ntwo */ b\nlet s = `x\ny` + 1")).toEqual([
      ["com:/* one"],
      ["com:two */"],
      ["kw:let", "str:`x"],
      ["str:y`", "num:1"],
    ]);
  });
  it("closes one-line strings at the end of the line", () => {
    expect(kinds(ts, `x = "open\nnext`)).toEqual([['str:"open'], []]);
  });
  it("tells Rust lifetimes from char literals", () => {
    expect(kinds(rs, "fn f<'a>(x: &'a str) -> char { '\\n' }")).toEqual([["kw:fn", "str:'\\n'"]]);
    expect(kinds(rs, "println!(\"hi\");")).toEqual([["fn:println!", 'str:"hi"']]);
  });
  it("carries Python triple quotes", () => {
    expect(kinds(py, 'def f():\n    """doc\n    more"""\n    return 1 # one')).toEqual([
      ["kw:def", "fn:f"],
      ['str:"""doc'],
      ['str:    more"""'],
      ["kw:return", "num:1", "com:# one"],
    ]);
  });
  it("only takes # as a shell comment at a word start", () => {
    const sh = langOf("a.sh")!;
    expect(kinds(sh, "echo ${#xs} # n")).toEqual([["com: # n"]]);
  });
  it("matches SQL keywords in any case", () => {
    const sql = langOf("q.sql")!;
    expect(kinds(sql, "SELECT a FROM t -- x")).toEqual([["kw:SELECT", "kw:FROM", "com:-- x"]]);
  });
  it("gives back the line exactly", () => {
    const line = `  if (a < b) { return "x" + 'y'; } /* c */ z`;
    expect(
      tokenize(ts, line, "")
        .toks.map((t) => t.text)
        .join(""),
    ).toBe(line);
  });
});

describe("folds", () => {
  const ends = (src: string) => {
    const e = folds(src.split("\n"));
    return Object.fromEntries([...e].flatMap((v, i) => (v >= 0 ? [[i, v]] : [])));
  };

  it("folds a braced function, leaving the closing brace out", () => {
    expect(ends("fn a() {\n    let x = 1;\n\n    x\n}\nfn b() {}")).toEqual({ 0: 3 });
  });
  it("nests, and doesn't swallow trailing blank lines", () => {
    expect(ends("def f():\n    if x:\n        y()\n    z()\n\n\ndef g():\n    pass\n")).toEqual({
      0: 3,
      1: 2,
      6: 7,
    });
  });
  it("counts tabs as indentation", () => {
    expect(ends("a:\n\tb\n\tc\nd")).toEqual({ 0: 2 });
  });
  it("has nothing to fold in flat text", () => {
    expect(ends("one\ntwo\n\nthree")).toEqual({});
  });
});

it("highlights and folds a big file in a few frames", () => {
  const src = readFileSync(new URL("../ui/SessionView.tsx", import.meta.url), "utf8");
  const lines = Array.from({ length: 10 }, () => src).join("\n").split("\n");
  const lang = langOf("x.tsx")!;
  const run = () => {
    let state: State = "";
    for (const l of lines) state = tokenize(lang, l, state).state;
    folds(lines);
  };
  run(); // warm up the JIT
  const t0 = performance.now();
  run();
  const ms = performance.now() - t0;
  console.log(`${lines.length} lines: ${ms.toFixed(1)} ms warm`);
  expect(ms).toBeLessThan(200);
});
