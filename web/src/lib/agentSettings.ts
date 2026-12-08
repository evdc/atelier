// Model and effort choices for Claude Code. `null` is the agent's own default for either.

import type { AgentSettings } from "../gen/AgentSettings";
import type { Effort } from "../gen/Effort";

/** Aliases Claude Code resolves to the latest of each family. A session may hold any other name too. */
export const MODELS: { value: string; label: string }[] = [
  { value: "fable", label: "Fable" },
  { value: "opus", label: "Opus" },
  { value: "sonnet", label: "Sonnet" },
  { value: "haiku", label: "Haiku" },
];

export const EFFORTS: Effort[] = ["low", "medium", "high", "xhigh", "max"];

export const DEFAULT_SETTINGS: AgentSettings = { model: null, effort: null };

// `== null` rather than `=== null`: a row from an older server may not carry the field at all.
export const modelLabel = (m: string | null | undefined) => (m == null ? "Default" : (MODELS.find((x) => x.value === m)?.label ?? m));

export const effortLabel = (e: Effort | null | undefined) => (e == null ? "Default" : e === "xhigh" ? "Extra high" : e.charAt(0).toUpperCase() + e.slice(1));

/** Short, for the composer's button: what differs from the defaults, or nothing. */
export function settingsBrief(s: AgentSettings): string {
  const parts: string[] = [];
  if (s.model != null) parts.push(modelLabel(s.model));
  if (s.effort != null) parts.push(s.effort);
  return parts.join(" · ");
}

/** For the transcript: what a `session.configured` switched to. */
export function settingsSentence(s: AgentSettings): string {
  const model = s.model == null ? "the default model" : modelLabel(s.model);
  const effort = s.effort == null ? "default effort" : `${effortLabel(s.effort).toLowerCase()} effort`;
  return `Switched to ${model}, ${effort}`;
}

export const sameSettings = (a: AgentSettings, b: AgentSettings) => a.model === b.model && a.effort === b.effort;
