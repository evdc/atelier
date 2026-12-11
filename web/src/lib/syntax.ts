// Highlighting and folding for the file viewer. Small on purpose: a regex per language family, tokenized a line at a
// time with the multi-line state (inside a block comment or a triple-quoted string) carried between lines, so a
// viewer can highlight any stretch of a file once it knows the state at its first line.

import type { Token, TokenKind } from "../agents/tools";

interface Def {
  /** Line comment, as regex source. */
  line?: string;
  block?: [string, string];
  /** String openers, longest first. Each closes with itself; a backslash escapes. */
  quotes: string[];
  /** Of `quotes`, those that may run over several lines. */
  multi?: string[];
  /** `'` starts a one-character literal rather than a string, so Rust lifetimes stay plain. */
  char?: boolean;
  kw: string;
  /** Keywords match in any case (SQL). */
  ci?: boolean;
}

export interface Lang {
  re: RegExp;
  block?: [string, string];
  multi: Set<string>;
  kw: Set<string>;
  ci: boolean;
}

/** `""` at the top level; else `c` or `s` (comment or string) and the delimiter that ends it. */
export type State = string;

const Q2 = ['"', "'"];
const DEFS: Record<string, Def> = {
  js: {
    line: "//",
    block: ["/*", "*/"],
    quotes: ['"', "'", "`"],
    multi: ["`"],
    kw: "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function if implements import in instanceof interface keyof let new null of private protected public readonly return satisfies static super switch this throw true try type typeof undefined var void while yield",
  },
  rust: {
    line: "//",
    block: ["/*", "*/"],
    quotes: ['"'],
    multi: ['"'],
    char: true,
    kw: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while",
  },
  go: {
    line: "//",
    block: ["/*", "*/"],
    quotes: ['"', "`"],
    multi: ["`"],
    char: true,
    kw: "break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var",
  },
  c: {
    line: "//",
    block: ["/*", "*/"],
    quotes: ['"""', '"'],
    multi: ['"""'],
    char: true,
    kw: "abstract auto bool break case catch char class const continue default delete do double else enum extern false final finally float for fun func goto if implements import in inline int interface let long namespace new nil null override package private protected public return short signed sizeof static struct super switch template this throw throws true try typedef typename union unsigned using val var virtual void volatile when while",
  },
  py: {
    line: "#",
    quotes: ['"""', "'''", '"', "'"],
    multi: ['"""', "'''"],
    kw: "and as assert async await break case class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return self True try while with yield",
  },
  // `#` mid-word (`${#a}`, `a#b`) isn't a comment; lookbehind would say so best, but Safari 16.0 can't parse it.
  sh: {
    line: String.raw`(?:^|\s)#`,
    quotes: Q2,
    kw: "case do done elif else esac export fi for function if in local return then until while",
  },
  rb: {
    line: "#",
    quotes: Q2,
    kw: "alias and begin break case class def defined do else elsif end ensure false for if in module next nil not or redo require rescue retry return self super then true undef unless until when while yield",
  },
  sql: {
    line: "--",
    block: ["/*", "*/"],
    quotes: Q2,
    ci: true,
    kw: "add all alter and as asc begin between by case check column commit constraint create database default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null on or order outer primary references returning right rollback select set table then transaction union unique update values view when where with",
  },
  lua: {
    line: "--",
    block: ["--[[", "]]"],
    quotes: Q2,
    kw: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while",
  },
  json: { line: "//", block: ["/*", "*/"], quotes: ['"'], kw: "true false null" },
  conf: { line: "#", quotes: ['"""', "'''", '"', "'"], multi: ['"""', "'''"], kw: "true false null yes no" },
  css: { line: "//", block: ["/*", "*/"], quotes: Q2, kw: "" },
  markup: { block: ["<!--", "-->"], quotes: Q2, kw: "" },
};

const EXT: Record<string, string> = {};
const map = (lang: string, exts: string) => exts.split(" ").forEach((e) => (EXT[e] = lang));
map("js", "js jsx mjs cjs ts tsx mts cts");
map("rust", "rs");
map("go", "go");
map("c", "c h cc cpp cxx hh hpp hxx java cs kt kts swift scala dart zig m mm groovy gradle proto");
map("py", "py pyi");
map("sh", "sh bash zsh fish ksh makefile mk dockerfile gitignore env");
map("rb", "rb gemfile rakefile");
map("sql", "sql");
map("lua", "lua");
map("json", "json jsonc json5");
map("conf", "yaml yml toml");
map("css", "css scss less");
map("markup", "html htm xml svg vue svelte plist");

const reEsc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const compiled = new Map<string, Lang>();

function compile(d: Def): Lang {
  const alts: string[] = [];
  if (d.block) alts.push(`(?<bo>${reEsc(d.block[0])})`);
  if (d.line) alts.push(`(?<lc>${d.line})`);
  if (d.char) alts.push(String.raw`(?<ch>'(?:[^'\\]|\\(?:u\{\w+\}|x\w\w|.))')`);
  alts.push(`(?<q>${d.quotes.map(reEsc).join("|")})`);
  alts.push(String.raw`(?<num>\b(?:0[xXbBoO][\da-fA-F_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)\w*)`);
  alts.push(String.raw`(?<call>[A-Za-z_$][\w$]*!?(?=\())`);
  alts.push(String.raw`(?<id>[A-Za-z_$][\w$]*)`);
  return {
    re: new RegExp(alts.join("|"), "g"),
    block: d.block,
    multi: new Set(d.multi),
    kw: new Set(d.ci ? d.kw.toLowerCase().split(" ") : d.kw.split(" ")),
    ci: !!d.ci,
  };
}

/** The language of `path` by its extension (or name, for `Makefile` and the like); null for prose and the unknown. */
export function langOf(path: string): Lang | null {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  const dot = name.lastIndexOf(".");
  const id = EXT[dot < 0 ? name : name.slice(dot + 1)];
  if (!id) return null;
  let l = compiled.get(id);
  if (!l) compiled.set(id, (l = compile(DEFS[id]!)));
  return l;
}

/** Index just past the `close` that ends what starts at `from`, or -1 if the line ends first. */
function closeAt(line: string, from: number, close: string, escapes: boolean): number {
  if (!escapes) {
    const i = line.indexOf(close, from);
    return i < 0 ? -1 : i + close.length;
  }
  for (let i = from; i < line.length; i++) {
    if (line[i] === "\\") i++;
    else if (line.startsWith(close, i)) return i + close.length;
  }
  return -1;
}

/** Tokens of one line, starting in `state`, and the state the next line starts in. */
export function tokenize(lang: Lang, line: string, state: State): { toks: Token[]; state: State } {
  const toks: Token[] = [];
  const push = (kind: TokenKind | null, from: number, to: number) => {
    if (to > from) toks.push({ kind, text: line.slice(from, to) });
  };
  let at = 0;
  if (state) {
    const kind = state[0] === "c" ? "com" : "str";
    const end = closeAt(line, 0, state.slice(1), kind === "str");
    if (end < 0) {
      push(kind, 0, line.length);
      return { toks, state };
    }
    push(kind, 0, end);
    at = end;
  }
  let next: State = "";
  const re = lang.re;
  re.lastIndex = at;
  for (let m; (m = re.exec(line)); ) {
    const g = m.groups!;
    const start = m.index;
    let end = start + m[0].length;
    let kind: TokenKind | null = null;
    if (g.bo) {
      kind = "com";
      end = closeAt(line, end, lang.block![1], false);
      if (end < 0) next = "c" + lang.block![1];
    } else if (g.lc) {
      kind = "com";
      end = line.length;
    } else if (g.q) {
      kind = "str";
      end = closeAt(line, end, g.q, true);
      if (end < 0 && lang.multi.has(g.q)) next = "s" + g.q;
    } else if (g.ch) kind = "str";
    else if (g.num) kind = "num";
    else {
      const word = g.call ?? g.id!;
      // After a dot it's a member (`x.type`, `xs.map(…)`), whatever its name.
      if (line[start - 1] !== "." && lang.kw.has(lang.ci ? word.toLowerCase() : word)) kind = "kw";
      else if (g.call) kind = "fn";
    }
    if (!kind) continue;
    if (end < 0) end = line.length;
    push(null, at, start);
    push(kind, start, end);
    at = re.lastIndex = end;
  }
  push(null, at, line.length);
  return { toks, state: next };
}

/** Columns of leading whitespace (tabs to the next multiple of 4), or -1 for a blank line. */
function indent(line: string): number {
  let n = 0;
  for (const c of line) {
    if (c === " ") n++;
    else if (c === "\t") n += 4 - (n % 4);
    else return n;
  }
  return -1;
}

/**
 * Folds by indentation: a line followed by deeper ones opens a block that runs to the last deeper line before the
 * indentation comes back. Covers functions and indented blocks in any language; a closing brace stays outside.
 * `end[i]` is the block's last line (0-based) or -1 when line `i` opens none.
 */
export function folds(lines: readonly string[]): Int32Array {
  const end = new Int32Array(lines.length).fill(-1);
  const open: number[] = [];
  const depth: number[] = [];
  let last = -1;
  const close = (d: number) => {
    while (open.length && depth[depth.length - 1]! >= d) {
      const s = open.pop()!;
      depth.pop();
      if (last > s) end[s] = last;
    }
  };
  for (let i = 0; i < lines.length; i++) {
    const d = indent(lines[i]!);
    if (d < 0) continue;
    close(d);
    open.push(i);
    depth.push(d);
    last = i;
  }
  close(-1);
  return end;
}
