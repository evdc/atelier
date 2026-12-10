import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { deflateSync } from "node:zlib";
import { DEFLATED, inbox, SCHEMA } from "./conn";

describe("SCHEMA", () => {
  it("is the server's", () => {
    const rust = readFileSync(new URL("../../../crates/atelier-proto/src/lib.rs", import.meta.url), "utf8");
    expect(Number(/pub const SCHEMA: u32 = (\d+);/.exec(rust)?.[1])).toBe(SCHEMA);
  });
});

describe("inbox", () => {
  const packed = (s: string) => {
    const z = deflateSync(Buffer.from(s));
    const f = new Uint8Array(4 + z.length);
    new DataView(f.buffer).setUint32(0, DEFLATED);
    f.set(z, 4);
    return f.buffer;
  };
  const flush = () => new Promise((r) => setTimeout(r, 20));

  it("inflates deflated frames and keeps arrival order", async () => {
    const got: unknown[] = [];
    const on = inbox((f) => got.push(f), () => got.push("failed"));
    on({ data: "a" });
    expect(got).toEqual(["a"]); // nothing inflating: delivered at once
    on({ data: packed("b".repeat(50_000)) });
    on({ data: "c" });
    const term = new Uint8Array([0, 0, 0, 1, 9]).buffer;
    on({ data: term });
    expect(got).toEqual(["a"]);
    await flush();
    expect(got).toEqual(["a", "b".repeat(50_000), "c", term]);
    on({ data: "d" });
    expect(got.at(-1)).toBe("d");
  });

  it("stops after a frame that won't inflate", async () => {
    const got: unknown[] = [];
    const on = inbox((f) => got.push(f), () => got.push("failed"));
    const junk = new Uint8Array([0xff, 0xff, 0xff, 0xff, 1, 2, 3]).buffer;
    on({ data: junk });
    on({ data: "after" });
    await flush();
    on({ data: "later" });
    expect(got).toEqual(["failed"]);
  });
});
