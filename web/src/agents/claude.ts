// Claude Code adapter: `cc.*` events → transcript items.
//
// CC emits one `assistant` event per content block (all sharing the message
// id), and tool results as `user` events carrying `tool_result` blocks.

import type { Event } from "../gen/Event";
import type { Adapter, StreamDelta } from "./fold";
import type { Transcript } from "./model";

interface Block {
  type: string;
  text?: string;
  thinking?: string;
  id?: string;
  name?: string;
  input?: unknown;
  tool_use_id?: string;
  content?: string | { type: string; text?: string }[];
  is_error?: boolean;
}

interface CcMessage {
  type: string;
  subtype?: string;
  model?: string;
  message?: { id?: string; content?: Block[] | string; usage?: unknown };
  parent_tool_use_id?: string | null;
  isMeta?: boolean;
  isCompactSummary?: boolean;
  /** `task_notification`: the task's tool call, how it ended and CC's one-line summary. */
  tool_use_id?: string;
  status?: string;
  summary?: string;
}

const TASK_ENDED: Record<string, string> = { completed: "finished", failed: "failed", stopped: "stopped" };

// A slash command arrives as two `user` entries: `<command-name>` (what was typed), then the
// `<local-command-stdout>` (or `-stderr`) it printed. Neither is something the person typed.
const COMMAND_TAG = /<command-name>([\s\S]*?)<\/command-name>/;
const OUTPUT_TAG = /<local-command-(?:stdout|stderr)>([\s\S]*?)<\/local-command-(?:stdout|stderr)>/;

/** Output attaches to the command entry just before it. Output with no command before it has no label to show, so it's dropped. */
function foldCommand(t: Transcript, id: string, ts: number, name: string | undefined, output: string | undefined) {
  const last = t.items[t.items.length - 1];
  if (name === undefined) {
    if (last?.k === "control" && !last.text) last.text = output ?? "";
    return;
  }
  t.items.push({ k: "control", id, ts, name, text: output ?? "" });
}

/** The text a person typed in a `user` entry; tool results carry none. */
function typedText(content: Block[] | string | undefined): string {
  if (typeof content === "string") return content.trim();
  if (!Array.isArray(content)) return "";
  return content
    .filter((b) => b.type === "text" && b.text)
    .map((b) => b.text!.trim())
    .filter(Boolean)
    .join("\n\n");
}

export const claude: Adapter = {
  ns: "cc",
  fold(t: Transcript, ev: Event) {
    const m = ev.body as CcMessage;
    const sub = m.parent_tool_use_id ?? undefined;
    const blocks = Array.isArray(m.message?.content) ? m.message.content : [];

    if (ev.kind === "cc.assistant") {
      // A message's usage is that one request's; a subagent's requests have their own window.
      if (!sub) t.context = contextTokens(m.message?.usage) ?? t.context;
      blocks.forEach((b, i) => {
        const id = `e${ev.seq}.${i}`;
        if (b.type === "text" && b.text) {
          t.items.push({ k: "text", id, ts: ev.ts, text: b.text, sub });
        } else if (b.type === "thinking" && b.thinking) {
          t.items.push({ k: "thinking", id, ts: ev.ts, text: b.thinking, sub });
        } else if (b.type === "tool_use" && b.id) {
          t.tools[b.id] = t.items.length;
          t.items.push({ k: "tool", id: b.id, ts: ev.ts, name: b.name ?? "tool", input: b.input, sub });
        }
      });
    } else if (ev.kind === "cc.user") {
      // Live sessions show the person's typing as `user.message`; imported history only has this
      // entry, so its typed text has to surface here. Meta entries are CC bookkeeping, not typing.
      let typed = m.isMeta ? "" : typedText(m.message?.content);
      // After /compact, Claude Code injects its summary as a user entry the person never typed.
      if (m.isCompactSummary) {
        t.items.push({ k: "control", id: `e${ev.seq}`, ts: ev.ts, name: "Compaction summary", text: typedText(m.message?.content) });
        typed = "";
      }
      // Another session's message reaches the agent as an envelope; the card for it comes from `agent.message`.
      if (typed.startsWith("<atelier-message ")) typed = "";
      const cmd = COMMAND_TAG.exec(typed)?.[1];
      const out = OUTPUT_TAG.exec(typed)?.[1];
      if (cmd !== undefined || out !== undefined) foldCommand(t, `e${ev.seq}`, ev.ts, cmd?.trim(), out?.trim());
      else if (typed) t.items.push({ k: "user", id: `e${ev.seq}`, ts: ev.ts, text: typed, images: [] });
      for (const b of blocks) {
        if (b.type !== "tool_result" || !b.tool_use_id) continue;
        const item = t.items[t.tools[b.tool_use_id] ?? -1];
        if (item?.k === "tool") item.result = { text: resultText(b.content), error: !!b.is_error };
      }
    } else if (ev.kind === "cc.control_response") {
      // Only refusals of our own requests are logged: a model Claude Code doesn't know.
      const r = (ev.body as { response?: { error?: string } }).response;
      t.items.push({ k: "note", id: `e${ev.seq}`, ts: ev.ts, text: `Claude Code refused the change: ${r?.error ?? "unknown error"}`, tone: "warn" });
    } else if (ev.kind === "cc.system" && m.subtype === "init") {
      if (m.model) t.model = m.model;
    } else if (ev.kind === "cc.system" && m.subtype === "task_notification") {
      // Foreground commands notify too, just before their result. A task whose call already has its result was
      // running in the background, and its ending is what the agent wakes up to.
      const call = t.items[t.tools[m.tool_use_id ?? ""] ?? -1];
      if (call?.k === "tool" && call.result) {
        const how = TASK_ENDED[m.status ?? ""] ?? m.status ?? "ended";
        const text = `Background task ${how}${m.summary ? `: ${m.summary}` : ""}`;
        t.items.push({ k: "note", id: `e${ev.seq}`, ts: ev.ts, text, tone: m.status === "failed" ? "warn" : "quiet" });
      }
    }
    // Other cc.system (hooks…) and cc.rate_limit_event: not part of the transcript.
  },
  stream(kind, body): StreamDelta {
    if (kind !== "cc.stream_event") return {};
    const e = body as { type?: string; delta?: { type?: string; text?: string } };
    if (e.type === "content_block_start" || e.type === "message_stop") return { reset: true };
    if (e.type === "content_block_delta" && e.delta?.type === "text_delta") return { text: e.delta.text ?? "" };
    return {};
  },
};

/**
 * Context one API request sent: input plus both cache counts, from that request's
 * `usage`. Output tokens are excluded: they don't occupy the window yet.
 * Not the `result` message's usage: that sums cache reads over every request in
 * the turn, so a long tool-using turn reads as millions of tokens.
 */
export function contextTokens(usage: unknown): number | null {
  const u = usage as Record<string, unknown> | null | undefined;
  if (!u || typeof u.input_tokens !== "number") return null;
  const cache = ["cache_creation_input_tokens", "cache_read_input_tokens"].reduce(
    (sum, k) => sum + (typeof u[k] === "number" ? (u[k] as number) : 0),
    0,
  );
  return u.input_tokens + cache;
}

function resultText(c: Block["content"]): string {
  if (typeof c === "string") return c;
  if (!Array.isArray(c)) return "";
  return c.map((p) => (p.type === "text" ? p.text ?? "" : `[${p.type}]`)).join("\n");
}
