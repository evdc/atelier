import { Marked, type Token, type Tokens } from "marked";
import {
  findAll,
  formatAddress,
  labelOf,
  parseAddress,
  SCHEME,
  type Address,
} from "../lib/address";

const ESC: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};
export const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ESC[c]!);

/** Only http(s) and mailto survive; everything else (javascript:, data:, relative) is dropped. */
export function safeHref(href: string): string | null {
  // Browsers ignore control chars/whitespace inside the scheme ("java\nscript:"), so test the normalized form.
  const norm = href.replace(/[\u0000- \u007f-\u009f]/g, "");
  return /^(https?:|mailto:)/i.test(norm) ? href.trim() : null;
}

/** An `at://` link. No `href`: the host follows `data-at` in the app (it knows the project). */
const chip = (a: Address, inner: string) => {
  const url = formatAddress(a);
  return `<a class="at" data-at="${esc(url)}" title="${esc(url)}" tabindex="0">${inner}</a>`;
};

/** Plain text with its `at://` addresses as links; `rest` renders the text between them (already escaped). */
function linkAddresses(
  raw: string,
  escaped: boolean,
  rest: (s: string) => string,
): string {
  const e = (x: string) => rest(escaped ? x : esc(x));
  if (!raw.includes(SCHEME)) return e(raw);
  let out = "";
  let i = 0;
  for (const [start, end, a] of findAll(raw)) {
    out += e(raw.slice(i, start)) + chip(a, esc(labelOf(a)));
    i = end;
  }
  return out + e(raw.slice(i));
}

const tickets = (s: string) =>
  s.replace(
    /\bAT-\d+\b/g,
    (id) => `<a data-ticket="${id}" tabindex="0">${id}</a>`,
  );
const same = (s: string) => s;

export const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");

/** Both kinds turn `at://` addresses (bare, in a code span, or as a link's target) into in-app links. `doc` adds what
 *  a document needs over a chat message: heading anchors, in-app links (ticket ids, relative `.md` paths,
 *  `#anchors`) and task items the reader can tick. The in-app links carry `data-*` attributes and no `href`; the
 *  host resolves them (a project, a current path) on click. */
function make(doc: boolean) {
  let inLink = false;
  return new Marked({
    gfm: true,
    async: false,
    renderer: {
      // Raw HTML is never passed through: it is escaped and shown as text. Images are not fetched; shown as their alt text.
      html: ({ text }: Tokens.HTML | Tokens.Tag) => esc(text),
      image: ({ text }: Tokens.Image) => esc(text),
      link({ href, title, tokens }: Tokens.Link) {
        const was = inLink;
        inLink = true;
        const inner = this.parser.parseInline(tokens);
        inLink = was;
        const at = parseAddress(href);
        if (at) return chip(at, inner);
        if (doc && /^#[^/]/.test(href))
          return `<a data-anchor="${esc(href.slice(1))}" tabindex="0">${inner}</a>`;
        if (doc && /^[^:?]*\.md(#.*)?$/i.test(href))
          return `<a data-doc="${esc(href)}" tabindex="0">${inner}</a>`;
        const safe = safeHref(href);
        if (!safe) return inner;
        const t = title ? ` title="${esc(title)}"` : "";
        return `<a href="${esc(safe)}"${t} target="_blank" rel="noreferrer noopener">${inner}</a>`;
      },
      codespan({ text }: Tokens.Codespan) {
        const at = !inLink && parseAddress(text.trim());
        return at ? chip(at, esc(labelOf(at))) : `<code>${esc(text)}</code>`;
      },
      text(t: Tokens.Text | Tokens.Escape) {
        if ("tokens" in t && t.tokens) return this.parser.parseInline(t.tokens);
        const escaped = "escaped" in t && !!t.escaped;
        if (inLink) return escaped ? t.text : esc(t.text);
        return linkAddresses(t.text, escaped, doc ? tickets : same);
      },
      ...(doc && {
        heading({ tokens, depth, text }: Tokens.Heading) {
          return `<h${depth} id="${esc(slug(text))}">${this.parser.parseInline(tokens)}</h${depth}>\n`;
        },
        listitem(item: Tokens.ListItem) {
          // The item's first line is what a click is checked against, so a tick can't land on a moved item.
          const first = item.task
            ? ` data-t="${esc(item.text.split("\n", 1)[0]!.trim())}"`
            : "";
          return `<li${first}>${this.parser.parse(item.tokens)}</li>\n`;
        },
        checkbox: ({ checked }: Tokens.Checkbox) =>
          `<input type="checkbox"${checked ? " checked" : ""}> `,
      }),
    },
  });
}

const chat = make(false);
const docMd = make(true);

export function renderMarkdown(src: string): string {
  return chat.parse(src) as string;
}

export interface Heading {
  depth: number;
  /** Plain enough to show in an outline. */
  text: string;
  /** The element id the heading gets, so `#id` links and the outline can find it. */
  id: string;
}

/** A top-level block of a document. */
export interface Block {
  heading?: Heading;
  /** Identity across edits: the source, plus how many identical blocks came before it. */
  key: string;
  raw: string;
  token: Token;
}

export function lexBlocks(src: string): Block[] {
  const seen = new Map<string, number>();
  const out: Block[] = [];
  for (const token of docMd.lexer(src)) {
    if (token.type === "space") continue;
    const n = seen.get(token.raw) ?? 0;
    seen.set(token.raw, n + 1);
    const b: Block = { key: `${n}:${token.raw}`, raw: token.raw, token };
    if (token.type === "heading") {
      const h = token as Tokens.Heading;
      b.heading = {
        depth: h.depth,
        text: h.text.replace(/[`*_]/g, ""),
        id: slug(h.text),
      };
    }
    out.push(b);
  }
  return out;
}

export function renderBlock(b: Block): string {
  return docMd.parser([b.token]);
}
