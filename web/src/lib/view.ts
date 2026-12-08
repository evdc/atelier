// A watched server view as a reactive, keyed store.

import { createMemo, createSignal, onCleanup, type Accessor } from "solid-js";
import { createStore, produce, reconcile } from "solid-js/store";
import type { ViewName } from "../gen/ViewName";
import type { Conn } from "./conn";

export interface View<Row> {
  /** Rows in display order. */
  list: Accessor<Row[]>;
  get(id: string): Row | undefined;
  /** The first snapshot has arrived. */
  ready: Accessor<boolean>;
}

/** Row fields a server older than this client may leave out, with what they mean when absent. The UI relies on
 *  the generated types, so a row missing one would crash whatever reads it. When a row type gains a field, add it
 *  here (and bump SCHEMA in conn.ts). */
const ROW_DEFAULTS: Partial<Record<ViewName, () => Record<string, unknown>>> = {
  sessions: () => ({ effort: null, ticket: null, ticket_guesses: [] }),
};

/** `row` with the fields an older server left out filled in. */
export function withDefaults<Row>(view: ViewName, row: Row): Row {
  const d = ROW_DEFAULTS[view];
  return d ? { ...d(), ...row } : row;
}

/** Must be called inside a reactive owner (component or createRoot). */
export function createView<Row extends { id?: string | number; key?: string }>(
  conn: Conn,
  view: ViewName,
  scope: string | null,
  order: (a: Row, b: Row) => number,
  /** The property rows are identified by, and that patches' `remove` lists carry. Tickets use `key`
   *  (`id` is only unique within a project). */
  idKey: "id" | "key" = "id",
): View<Row> {
  const [rows, setRows] = createStore<Record<string, Row>>({});
  const [ready, setReady] = createSignal(false);

  const stop = conn.watch<Row>(view, scope, {
    snapshot(all) {
      const next: Record<string, Row> = {};
      for (const r of all) next[r[idKey] as string] = withDefaults(view, r);
      // reconcile keeps object identity for unchanged rows → no re-render.
      setRows(reconcile(next, { key: idKey }));
      setReady(true);
    },
    patch(upsert, remove) {
      for (const r of upsert) setRows(r[idKey] as string, reconcile(withDefaults(view, r)));
      if (remove.length) setRows(produce((d) => remove.forEach((id) => delete d[id])));
    },
  });
  onCleanup(stop);

  const list = createMemo(() => Object.values(rows).sort(order));
  return { list, get: (id) => rows[id], ready };
}

export const byRecent = <Row extends { updated_at: number }>(a: Row, b: Row) => b.updated_at - a.updated_at;
