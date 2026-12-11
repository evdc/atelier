// The one connection to atelierd. See crates/atelier-proto for the protocol.
//
// Everything is resumable: subs remember the next seq they need and watches
// re-snapshot, so a reconnect (network blip, laptop sleep, phone backgrounded)
// is invisible to the views built on top.

import { batch, createSignal, type Accessor } from "solid-js";
import type { Call } from "../gen/Call";
import type { ClientMsg } from "../gen/ClientMsg";
import type { Event } from "../gen/Event";
import type { ServerMsg } from "../gen/ServerMsg";
import type { StreamFilter } from "../gen/StreamFilter";
import type { ViewName } from "../gen/ViewName";
import { savedServer } from "./server";

export const PROTOCOL = 1;
/** atelier_proto::SCHEMA, which says when it is bumped (conn.test.ts keeps the two equal). */
export const SCHEMA = 6;
/** First schema whose servers answer `ping`. Against older ones there is no heartbeat (they'd never answer it). */
const PONG_SCHEMA = 6;

/** atelier_proto::DEFLATED: a binary frame with this prefix is one deflated JSON message, not terminal output. */
export const DEFLATED = 0xffffffff;
const canInflate = typeof DecompressionStream !== "undefined";

/** How often an open connection is checked while the page is visible. */
const HEARTBEAT_MS = 15_000;
/** How long a pong may take. The server sends it ahead of its queue, but behind the frame it is writing, which can
 *  be a large history page on a slow link: generous, or a slow download looks dead and restarts forever. */
const PONG_TIMEOUT_MS = 15_000;
/** After coming back (page shown, network back), a dead socket is the likely case and nothing big is in flight. */
const RESUME_PONG_TIMEOUT_MS = 5_000;
/** From opening the socket to `welcome`. */
const CONNECT_TIMEOUT_MS = 10_000;

export type ConnState = "connecting" | "open" | "offline" | "rejected";

export interface ServerConfig {
  url: string;
  /** Not needed on the server's tailnet address from one of its owner's devices. */
  token?: string;
}

export interface SubHandler {
  /** Persisted events, in seq order. Called for history first, then live. */
  events(events: Event[]): void;
  /** History has been delivered. */
  live?(): void;
  /** Ephemeral events (token deltas). Live only; may be dropped. */
  eph?(kind: string, body: unknown, stream: string): void;
}

/** One attached terminal. Output arrives in order; `replay` means "clear, what follows starts afresh". */
export interface TermHandler {
  /** About to (re)attach: counting of drawn bytes for acks starts again from zero. */
  attaching(): void;
  data(bytes: Uint8Array): void;
  replay(): void;
  exit(code: number | null): void;
}

interface Term {
  size: () => { cols: number; rows: number };
  h: TermHandler;
}

export interface WatchHandler<Row> {
  snapshot(rows: Row[]): void;
  patch(upsert: Row[], remove: string[]): void;
}

type Method = Call["method"];
export type Params<M extends Method> = Extract<Call, { method: M }>["params"];

interface Sub {
  filter: StreamFilter;
  next: number;
  h: SubHandler;
}
interface Watch {
  view: ViewName;
  scope: string | undefined;
  h: WatchHandler<unknown>;
}
interface Pending {
  resolve(v: unknown): void;
  reject(e: Error): void;
}

export class Conn {
  readonly state: Accessor<ConnState>;
  readonly error: Accessor<string | null>;
  /** The server is older than this client: some of what the UI shows or asks for may be missing. */
  readonly outdated: Accessor<boolean>;
  private setState: (s: ConnState) => void;
  private setError: (e: string | null) => void;
  private setOutdated: (v: boolean) => void;

  private ws: WebSocket | null = null;
  private ids = 1;
  private retry = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private subs = new Map<number, Sub>();
  private watches = new Map<number, Watch>();
  private calls = new Map<number, Pending>();
  private terms = new Map<number, Term>();
  /** The server answers pings. */
  private canPing = false;
  private pings = 0;
  /** The ping awaiting its pong, and when to give up on it. */
  private awaiting: { n: number; timer: ReturnType<typeof setTimeout> } | null = null;
  private heartbeat: ReturnType<typeof setInterval> | undefined;

  constructor(private cfg: ServerConfig) {
    const [state, setState] = createSignal<ConnState>("connecting");
    const [error, setError] = createSignal<string | null>(null);
    this.state = state;
    this.error = error;
    this.setState = setState;
    this.setError = setError;
    const [outdated, setOutdated] = createSignal(false);
    this.outdated = outdated;
    this.setOutdated = setOutdated;
    this.open();
    // A socket can die while the page is hidden or the machine sleeps without either end being told: it still
    // says "open", and whatever is sent on it vanishes. On the way back, don't trust it; ask.
    const resume = () => {
      if (document.visibilityState !== "visible") return;
      if (this.state() === "offline") this.reconnectNow();
      else if (this.state() === "open") this.probe(RESUME_PONG_TIMEOUT_MS);
    };
    document.addEventListener("visibilitychange", resume);
    window.addEventListener("pageshow", resume);
    window.addEventListener("online", resume);
  }

  /** Raw events of a stream (or prefix) from `from`, then live. */
  subscribe(filter: StreamFilter, h: SubHandler, from = 1): () => void {
    const id = this.ids++;
    this.subs.set(id, { filter, next: from, h });
    this.sendIfOpen({ t: "sub", id, filter, from });
    return () => {
      this.subs.delete(id);
      this.sendIfOpen({ t: "unsub", id });
    };
  }

  /** A server view: snapshot, then patches. */
  watch<Row>(view: ViewName, scope: string | null, h: WatchHandler<Row>): () => void {
    const id = this.ids++;
    const w = { view, scope: scope ?? undefined, h: h as WatchHandler<unknown> };
    this.watches.set(id, w);
    this.sendIfOpen({ t: "watch", id, view, scope: w.scope });
    return () => {
      this.watches.delete(id);
      this.sendIfOpen({ t: "unwatch", id });
    };
  }

  /** Stream a server terminal, re-attaching (with a replay) after reconnects. `size` is read at each attach:
   *  the last device to attach sets the terminal's size. */
  attachTerm(term: number, size: () => { cols: number; rows: number }, h: TermHandler): () => void {
    const t = { size, h };
    this.terms.set(term, t);
    if (this.state() === "open") this.sendAttach(term, t);
    return () => {
      if (this.terms.get(term) !== t) return;
      this.terms.delete(term);
      this.sendIfOpen({ t: "term_detach", term });
    };
  }

  /** Keystrokes. Dropped while offline, like everything typed into a dead terminal. */
  termInput(term: number, data: string) {
    this.sendIfOpen({ t: "term_input", term, data });
  }

  termResize(term: number, cols: number, rows: number) {
    this.sendIfOpen({ t: "term_resize", term, cols, rows });
  }

  /** `bytes`: output drawn since the last attach, in all. */
  termAck(term: number, bytes: number) {
    this.sendIfOpen({ t: "term_ack", term, bytes });
  }

  private sendAttach(term: number, t: Term) {
    t.h.attaching();
    this.send({ t: "term_attach", term, ...t.size() });
  }

  /** Run a command. Rejects if offline: commands are never queued, so they
   *  can't fire unexpectedly later. */
  call<M extends Method>(method: M, params: Params<M>): Promise<unknown> {
    if (this.state() !== "open") return Promise.reject(new Error("Not connected to the server"));
    const id = this.ids++;
    return new Promise((resolve, reject) => {
      this.calls.set(id, { resolve, reject });
      this.send({ t: "rpc", id, call: { method, params } as Call });
    });
  }

  private open() {
    clearTimeout(this.timer);
    this.setState("connecting");
    const ws = new WebSocket(this.cfg.url);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    // A connect can hang (a route that went away, a tunnel still waking) far longer than a retry takes.
    this.timer = setTimeout(() => {
      if (this.ws === ws && this.state() === "connecting") this.lost(ws);
    }, CONNECT_TIMEOUT_MS);
    ws.onopen = () => {
      const hello: ClientMsg = { t: "hello", protocol: PROTOCOL, client: navigator.userAgent, token: this.cfg.token || undefined, deflate: canInflate || undefined };
      ws.send(JSON.stringify(hello));
    };
    // A failed frame leaves a gap; reconnecting resumes from the last seq actually handled.
    ws.onmessage = inbox(
      (data) => {
        if (this.ws !== ws) return;
        if (typeof data === "string") batch(() => this.receive(JSON.parse(data) as ServerMsg));
        else this.termData(data);
      },
      () => ws.close(),
    );
    ws.onclose = () => this.lost(ws);
  }

  /** `ws` is finished with, whether it closed or we gave up on it. Its late events are ignored (`this.ws !== ws`):
   *  a socket given up on may not report its close for minutes. */
  private lost(ws: WebSocket) {
    if (this.ws !== ws) return;
    this.ws = null;
    ws.close();
    this.stopHeartbeat();
    clearTimeout(this.timer);
    for (const p of this.calls.values()) p.reject(new Error("Connection lost"));
    this.calls.clear();
    if (this.state() === "rejected") return;
    this.setState("offline");
    // 250ms, 500ms, … capped at 5s, with jitter so devices don't stampede.
    const delay = Math.min(5000, 250 * 2 ** this.retry++) * (0.75 + Math.random() * 0.5);
    this.timer = setTimeout(() => this.open(), delay);
  }

  /** Ask the server whether this connection still works; drop it if no pong comes within `timeout`. */
  private probe(timeout: number) {
    const ws = this.ws;
    if (!ws || !this.canPing) return;
    // One ping at a time; a probe on return may only shorten the wait of one already out.
    if (this.awaiting) {
      if (timeout >= PONG_TIMEOUT_MS) return;
      clearTimeout(this.awaiting.timer);
    }
    const n = this.awaiting?.n ?? ++this.pings;
    if (!this.awaiting) this.send({ t: "ping", n });
    this.awaiting = { n, timer: setTimeout(() => this.lost(ws), timeout) };
  }

  private startHeartbeat() {
    this.stopHeartbeat();
    if (!this.canPing) return;
    // Hidden pages skip it: timers are throttled there anyway, and the server's own pings reap dead peers.
    this.heartbeat = setInterval(() => {
      if (document.visibilityState === "visible") this.probe(PONG_TIMEOUT_MS);
    }, HEARTBEAT_MS);
  }

  private stopHeartbeat() {
    clearInterval(this.heartbeat);
    if (this.awaiting) clearTimeout(this.awaiting.timer);
    this.awaiting = null;
  }

  private reconnectNow() {
    this.retry = 0;
    this.open();
  }

  private receive(m: ServerMsg) {
    switch (m.t) {
      case "welcome":
        this.retry = 0;
        clearTimeout(this.timer);
        this.setError(null);
        // Servers from before `schema` existed are schema 1.
        this.setOutdated((m.schema ?? 1) < SCHEMA);
        this.canPing = (m.schema ?? 1) >= PONG_SCHEMA;
        this.setState("open");
        this.startHeartbeat();
        for (const [id, s] of this.subs) this.send({ t: "sub", id, filter: s.filter, from: s.next });
        for (const [id, w] of this.watches) this.send({ t: "watch", id, view: w.view, scope: w.scope });
        for (const [id, t] of this.terms) this.sendAttach(id, t);
        break;
      case "events": {
        const s = this.subs.get(m.sub);
        const last = m.events[m.events.length - 1];
        if (!s || !last) break;
        s.next = last.seq + 1;
        s.h.events(m.events);
        break;
      }
      case "live":
        this.subs.get(m.sub)?.h.live?.();
        break;
      case "pong":
        if (this.awaiting?.n === m.n) {
          clearTimeout(this.awaiting.timer);
          this.awaiting = null;
        }
        break;
      case "eph":
        this.subs.get(m.sub)?.h.eph?.(m.kind, m.body, m.stream);
        break;
      case "snapshot":
        this.watches.get(m.watch)?.h.snapshot(m.rows);
        break;
      case "patch":
        this.watches.get(m.watch)?.h.patch(m.upsert, m.remove);
        break;
      case "result":
      case "error": {
        const p = this.calls.get(m.id);
        this.calls.delete(m.id);
        if (m.t === "result") p?.resolve(m.ok);
        else p?.reject(new Error(m.error));
        break;
      }
      case "term_replay":
        this.terms.get(m.term)?.h.replay();
        break;
      case "term_exit": {
        const t = this.terms.get(m.term);
        this.terms.delete(m.term);
        t?.h.exit(m.code ?? null);
        break;
      }
      case "fatal":
        this.setError(m.error);
        this.setState("rejected");
        this.ws?.close();
        break;
    }
  }

  /** A terminal's output: its id as a big-endian u32, then the bytes. */
  private termData(buf: ArrayBuffer) {
    if (buf.byteLength < 4) return;
    this.terms.get(new DataView(buf).getUint32(0))?.h.data(new Uint8Array(buf, 4));
  }

  private send(m: ClientMsg) {
    this.ws?.send(JSON.stringify(m));
  }

  private sendIfOpen(m: ClientMsg) {
    if (this.state() === "open") this.send(m);
  }
}

type Frame = string | ArrayBuffer;

const isDeflated = (f: Frame): f is ArrayBuffer => typeof f !== "string" && f.byteLength >= 4 && new DataView(f).getUint32(0) === DEFLATED;

async function inflate(f: ArrayBuffer): Promise<string> {
  const body = new Blob([new Uint8Array(f, 4)]).stream().pipeThrough(new DecompressionStream("deflate"));
  return new Response(body).text();
}

/** A socket's `onmessage`: hands frames to `deliver` in arrival order, inflating deflated ones first. Synchronous
 *  while nothing is inflating, so live traffic pays nothing. After a failure (`fail`), delivers nothing more. */
export function inbox(deliver: (f: Frame) => void, fail: () => void): (e: { data: unknown }) => void {
  let tail = Promise.resolve();
  let inflating = 0;
  let broken = false;
  return (e) => {
    const f = e.data as Frame;
    if (broken) return;
    if (!inflating && !isDeflated(f)) {
      deliver(f);
      return;
    }
    inflating++;
    // Inflate now, in parallel with whatever is ahead; deliver in turn.
    const ready = isDeflated(f) ? inflate(f) : Promise.resolve(f);
    tail = tail
      .then(() => ready)
      .then((g) => {
        if (!broken) deliver(g);
      })
      .catch(() => {
        if (!broken) fail();
        broken = true;
      })
      .finally(() => inflating--);
  };
}

declare const __ATELIER_DEV__: ServerConfig | null;
declare global {
  interface Window {
    /** Injected by the desktop/mobile host before the page loads. */
    __ATELIER__?: ServerConfig;
  }
}

/** Where to connect: a saved override, then host-injected, then
 *  dev-server-injected, then saved (Settings writes the saved choice). */
export function serverConfig(): ServerConfig | null {
  const saved = savedServer();
  return saved?.override ? saved : (hostServer() ?? saved);
}

/** The server the host (desktop app, dev server) provides, if any. */
export function hostServer(): ServerConfig | null {
  return window.__ATELIER__ ?? (__ATELIER_DEV__?.token ? __ATELIER_DEV__ : null);
}
