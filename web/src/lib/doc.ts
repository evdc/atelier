import { createEffect, onCleanup } from "solid-js";
import type { DocRow } from "../gen/DocRow";
import type { Conn } from "./conn";
import type { DocHandle } from "./docwrite";
import { createView } from "./view";

const WAIT_MS = 5000;

/** Watches one mirrored file. Must be called inside a reactive owner. */
export function createDoc(conn: Conn, project: string, path: string) {
  const key = `${project}/${path}`;
  const view = createView<DocRow>(conn, "doc", key, () => 0, "key");
  const row = () => view.get(key);

  const waiting = new Set<{ than: string; done: (r: DocRow | Error) => void }>();
  createEffect(() => {
    const r = row();
    if (r) for (const w of waiting) if (r.hash !== w.than) w.done(r);
  });
  onCleanup(() => waiting.forEach((w) => w.done(new Error("Closed"))));

  const handle: DocHandle = {
    project,
    path,
    row,
    changed(than) {
      const r = row();
      if (r && r.hash !== than) return Promise.resolve(r);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => done(new Error("Timed out waiting for the file's new text")), WAIT_MS);
        const w = {
          than,
          done(x: DocRow | Error) {
            clearTimeout(timer);
            waiting.delete(w);
            x instanceof Error ? reject(x) : resolve(x);
          },
        };
        const done = w.done;
        waiting.add(w);
      });
    },
  };
  return { row, ready: view.ready, handle };
}

/** "you", "the file on disk", or the session's title: who a change is credited to. */
export function whoChanged(actor: string, sessionTitle?: string): string {
  if (actor === "user") return "you";
  if (actor.startsWith("agent:")) return sessionTitle ?? "an agent";
  return "an edit on disk";
}
