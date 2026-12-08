import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { SCHEMA } from "./conn";

describe("SCHEMA", () => {
  it("is the server's", () => {
    const rust = readFileSync(new URL("../../../crates/atelier-proto/src/lib.rs", import.meta.url), "utf8");
    expect(Number(/pub const SCHEMA: u32 = (\d+);/.exec(rust)?.[1])).toBe(SCHEMA);
  });
});
