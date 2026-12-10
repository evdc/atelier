import { expect, test } from "vitest";
import type { SessionRow } from "../gen/SessionRow";
import { changedHere, guessRepo, syncName } from "./synclocal";

const row = (branch: string | null) => ({ id: "01a2588e-47df-70a5-a334-5da73ac3d92c", workspace: { branch } }) as unknown as SessionRow;

test("sync names", () => {
  expect(syncName(row("atelier/fix-the-bug-3ac3d92c"))).toBe("fix-the-bug-3ac3d92c");
  expect(syncName(row(null))).toBe("session-3ac3d92c");
});

test("repo guess", () => {
  expect(guessRepo("/home/me/code/atelier/")).toBe("~/atelier");
  expect(guessRepo("/")).toBe("");
});

test("changed-here refusals", () => {
  expect(changedHere("CHANGED_HERE\na.txt\nsrc/b.rs")).toEqual(["a.txt", "src/b.rs"]);
  expect(changedHere("git fetch: boom")).toBeNull();
});
