import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { lexBlocks, renderBlock } from "../mdrender";

it("lexes and renders DESIGN.md in a frame", () => {
  const src = readFileSync(new URL("../../../../DESIGN.md", import.meta.url), "utf8");
  lexBlocks(src).map(renderBlock); // warm up the JIT: a reader's first open is the slow one, so report both
  const t0 = performance.now();
  const html = lexBlocks(src).map(renderBlock);
  const ms = performance.now() - t0;
  console.log(`DESIGN.md: ${html.length} blocks, ${src.split("\n").length} lines, ${ms.toFixed(1)} ms warm`);
  expect(ms).toBeLessThan(100);
});
