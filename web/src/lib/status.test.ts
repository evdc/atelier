import { describe, expect, test } from "vitest";
import { backgroundLabel, dotClass, isActive } from "./status";

describe("session status display", () => {
  test("an idle session with background tasks is waiting on them, and active", () => {
    const s = { status: "idle", background: 2 } as const;
    expect(dotClass(s)).toBe("background");
    expect(backgroundLabel(s)).toBe("2 background tasks");
    expect(isActive(s)).toBe(true);
  });

  test("a turn in progress or a question outranks background tasks", () => {
    expect(dotClass({ status: "running", background: 1 })).toBe("running");
    expect(dotClass({ status: "waiting", background: 1 })).toBe("waiting");
    expect(backgroundLabel({ status: "running", background: 1 })).toBe("1 background task");
  });

  test("idle with nothing running is plain idle", () => {
    const s = { status: "idle", background: 0 } as const;
    expect([dotClass(s), backgroundLabel(s), isActive(s)]).toEqual(["idle", "", false]);
  });
});
