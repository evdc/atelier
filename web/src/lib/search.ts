// Search results, the pure parts: matching only the newest answer, and reading snippets.

/** Numbers requests so that only the newest one's answer is used: a slow answer to an older query must not
 *  replace a quick answer to the newer one. Taking a new id also abandons the one before. */
export function latest() {
  let n = 0;
  return { next: () => ++n, isLatest: (id: number) => id === n };
}

export interface Part {
  text: string;
  mark: boolean;
}

/** A server snippet, where `\u{2}` … `\u{3}` surround each matched term, as plain-text parts. */
export function snippetParts(s: string): Part[] {
  const parts: Part[] = [];
  let mark = false;
  for (const text of s.split(/([\u0002\u0003])/)) {
    if (text === "\u0002") mark = true;
    else if (text === "\u0003") mark = false;
    else if (text) parts.push({ text, mark });
  }
  return parts;
}

/** The snippet without its markers. */
export const plain = (s: string) => s.replace(/[\u0002\u0003]/g, "");
