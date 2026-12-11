import { describe, expect, it } from "vitest";
import type { CommentRow } from "../gen/CommentRow";
import { authorOf, commentAnchor, linesOf, stack, threadOf, threadsOf } from "./comments";

const row = (id: number, thread = id): CommentRow => ({
  key: String(id),
  id,
  project: "P",
  path: "a.md",
  thread,
  actor: "user",
  text: `c${id}`,
  quote: null,
  resolved: false,
  resolved_by: null,
  at: id,
});

describe("comments", () => {
  it("groups replies under their thread, in order", () => {
    const ts = threadsOf([row(5, 1), row(3), row(1), row(4, 3), row(2, 1), row(9, 8)]);
    expect(ts.map((t) => [t.root.id, t.replies.map((r) => r.id)])).toEqual([
      [1, [2, 5]],
      [3, [4]],
    ]);
    expect(threadOf(ts, 4)?.root.id).toBe(3);
    expect(threadOf(ts, 7)).toBeUndefined();
  });

  it("reads comment anchors", () => {
    expect(commentAnchor("comment-12")).toBe(12);
    expect(commentAnchor("comments")).toBeUndefined();
    expect(commentAnchor(undefined)).toBeUndefined();
  });

  it("stacks margin cards without overlap, around a pinned one", () => {
    expect(stack([0, 10, 100], [50, 50, 20], 8)).toEqual([0, 58, 116]);
    // The pinned card keeps its place; the one above moves up out of its way.
    expect(stack([100, 120], [50, 30], 10, 1)).toEqual([60, 120]);
    // Not past the top: then the run flows down from there.
    expect(stack([10, 20], [50, 30], 10, 1)).toEqual([0, 60]);
    expect(stack([], [], 8)).toEqual([]);
  });

  it("counts lines from one", () => {
    const t = "a\nbb\nccc";
    expect(linesOf(t, 2, 4)).toEqual([2, 2]);
    expect(linesOf(t, 0, t.length)).toEqual([1, 3]);
    expect(linesOf(t, 3, 6)).toEqual([2, 3]);
  });

  it("names authors", () => {
    const title = (id: string) => (id === "s1" ? "Plan the store" : undefined);
    expect(authorOf("user", title)).toBe("You");
    expect(authorOf("agent:s1", title)).toBe("Plan the store");
    expect(authorOf("agent:0123456789", title)).toBe("session 01234567");
  });
});
