// Saving a small edit to a file other writers (agents, editors) may be changing too. The edit is made on the text
// we last saw and written with that text's hash as its `base`; if the file moved on, the server says `stale`, we
// wait for the new text, merge our edit into it three ways, and write again.

import type { DocRow } from "../gen/DocRow";
import type { Conn } from "./conn";
import { merge3 } from "./merge";

/** What `saveEdit` needs of a watched document: tests give it a fake. */
export interface DocHandle {
  project: string;
  path: string;
  row(): DocRow | undefined;
  /** The first row whose hash isn't `than` (at once if it already is). Rejects if none comes in time. */
  changed(than: string): Promise<DocRow>;
}

export const MAX_TRIES = 3;

const isStale = (e: unknown) => e instanceof Error && e.message.startsWith("stale");

/** Applies `edit` to the document's text and writes it. `edit` returns `null` to say it no longer applies (the
 *  thing it meant to change is gone). Rejects with a message fit to show: on a conflict, on a null edit, when
 *  the file kept changing, and on whatever the server refuses. Does nothing if the edit changes nothing. */
export async function saveEdit(
  conn: Pick<Conn, "call">,
  doc: DocHandle,
  edit: (text: string) => string | null,
): Promise<void> {
  let base = doc.row();
  if (!base) throw new Error("The file isn't loaded yet");
  let text = edit(base.text);
  for (let tries = 0; ; tries++) {
    if (text === null) throw new Error("The file changed; that edit no longer applies");
    if (text === base.text) return;
    try {
      await conn.call("file.write", { project: doc.project, path: doc.path, text, base: base.hash });
      return;
    } catch (e) {
      if (e instanceof Error && e.message === "stale: gone") throw new Error("The file was deleted");
      if (!isStale(e) || tries + 1 >= MAX_TRIES) throw isStale(e) ? new Error("The file keeps changing; try again") : e;
    }
    const theirs = await doc.changed(base.hash);
    const merged = merge3(base.text, text, theirs.text);
    if (!("text" in merged)) throw new Error("Changed elsewhere in the same place; reload to see it");
    base = theirs;
    text = merged.text;
  }
}
