import { describe, expect, it } from "vitest";
import type { AgentSettings } from "../gen/AgentSettings";
import { effortLabel, modelLabel, settingsBrief, settingsSentence } from "./agentSettings";

describe("agent settings labels", () => {
  it("read a field an older server never sent as the default", () => {
    expect(effortLabel(undefined)).toBe("Default");
    expect(modelLabel(undefined)).toBe("Default");
    const missing = { model: "opus" } as AgentSettings;
    expect(settingsBrief(missing)).toBe("Opus");
    expect(settingsSentence(missing)).toBe("Switched to Opus, default effort");
  });

  it("name what is set", () => {
    expect(effortLabel("xhigh")).toBe("Extra high");
    expect(settingsBrief({ model: null, effort: "high" })).toBe("high");
  });
});
