// Conn's heartbeat against a fake socket: a connection that stops answering is dropped and reopened.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

class FakeSocket {
  static all: FakeSocket[] = [];
  sent: { t: string; n?: number }[] = [];
  closed = false;
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  constructor(readonly url: string) {
    FakeSocket.all.push(this);
  }
  send(s: string) {
    this.sent.push(JSON.parse(s));
  }
  close() {
    this.closed = true; // like a dead link: no close event comes back
  }
  serve(m: object) {
    this.onmessage?.({ data: JSON.stringify(m) });
  }
  pings() {
    return this.sent.filter((m) => m.t === "ping");
  }
}

const listeners = new Map<string, () => void>();
const doc = { visibilityState: "visible", addEventListener: (k: string, f: () => void) => listeners.set(k, f) };

beforeEach(() => {
  vi.useFakeTimers();
  FakeSocket.all = [];
  listeners.clear();
  doc.visibilityState = "visible";
  vi.stubGlobal("WebSocket", FakeSocket);
  vi.stubGlobal("document", doc);
  vi.stubGlobal("window", { addEventListener: (k: string, f: () => void) => listeners.set(k, f) });
  vi.stubGlobal("navigator", { userAgent: "test" });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function connected(schema: number) {
  const { Conn } = await import("./conn");
  const conn = new Conn({ url: "ws://x/ws" });
  const ws = FakeSocket.all[0]!;
  ws.onopen?.();
  ws.serve({ t: "welcome", protocol: 1, schema, server: "test", head: 0 });
  expect(conn.state()).toBe("open");
  return { conn, ws };
}

describe("liveness", () => {
  it("drops a connection whose pong doesn't come, and reconnects", async () => {
    const { conn, ws } = await connected(6);
    vi.advanceTimersByTime(15_000);
    expect(ws.pings()).toHaveLength(1);
    vi.advanceTimersByTime(14_999);
    expect(conn.state()).toBe("open");
    vi.advanceTimersByTime(1);
    expect(conn.state()).toBe("offline");
    expect(ws.closed).toBe(true);
    vi.advanceTimersByTime(1_000);
    expect(FakeSocket.all).toHaveLength(2);
  });

  it("keeps a connection that answers", async () => {
    const { conn, ws } = await connected(6);
    for (let i = 1; i <= 4; i++) {
      vi.advanceTimersByTime(15_000);
      ws.serve({ t: "pong", n: ws.pings().at(-1)!.n });
    }
    vi.advanceTimersByTime(14_000);
    expect(ws.pings()).toHaveLength(4);
    expect(conn.state()).toBe("open");
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("checks at once on coming back, with a shorter wait", async () => {
    const { conn, ws } = await connected(6);
    listeners.get("visibilitychange")!();
    expect(ws.pings()).toHaveLength(1);
    vi.advanceTimersByTime(5_000);
    expect(conn.state()).toBe("offline");
  });

  it("doesn't ping servers that can't answer", async () => {
    // Schema 5 is comments, not pongs.
    const { conn, ws } = await connected(5);
    listeners.get("visibilitychange")!();
    vi.advanceTimersByTime(60_000);
    expect(ws.pings()).toHaveLength(0);
    expect(conn.state()).toBe("open");
  });

  it("gives up on a connect that hangs", async () => {
    const { Conn } = await import("./conn");
    const conn = new Conn({ url: "ws://x/ws" });
    vi.advanceTimersByTime(10_000);
    expect(conn.state()).toBe("offline");
    expect(FakeSocket.all[0]!.closed).toBe(true);
    vi.advanceTimersByTime(1_000);
    expect(FakeSocket.all).toHaveLength(2);
  });
});
