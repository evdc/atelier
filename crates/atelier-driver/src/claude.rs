//! Claude Code, driven headless over `stream-json` on stdin/stdout.
//!
//! Protocol notes (verified against CC 2.1.x, see `spikes/claude-stream-json`):
//! - One long-lived process per session; each stdin `{"type":"user"}` line
//!   starts a turn, which ends with a `{"type":"result"}` line. Every turn
//!   opens with `{"type":"system","subtype":"init"}`, including turns CC starts
//!   itself when a background task finishes.
//! - `--permission-prompt-tool stdio` routes permission prompts (and
//!   AskUserQuestion) to us as `control_request{subtype:"can_use_tool"}`; we
//!   answer with `control_response`. Without it, prompts are auto-denied.
//! - `control_request{subtype:"interrupt"}` ends the current turn.
//! - `control_request{subtype:"set_model", model}` and `{subtype:"apply_flag_settings",
//!   settings:{effortLevel}}` switch model and effort for later requests; `"default"` / `null` go back
//!   to CC's own choice. An unknown model is refused; an unknown effort is not, so callers check it.
//! - `--resume <id> --fork-session [--resume-session-at <msg uuid>]` forks.
//!   (`--resume-session-at` is undocumented; keep its use here.)

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use atelier_core::domain::{
    AgentBackground, AgentKind, BackgroundTask, Effort, ExitReason, PermissionDecision, PermissionRequested,
    ProcessExited, TurnEnded, TurnStarted,
};
use serde_json::{Value, json, value::RawValue};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

use crate::{AgentCmd, AgentDriver, AgentHandle, DriverEvent, Resume, StartSpec};

/// Event kinds are namespaced `cc.<type>`.
pub const NS: &str = "cc";

/// The MCP server name; tools show up as `mcp__atelier__<tool>`.
pub const ATELIER_SERVER: &str = "atelier";
/// Atelier tools an agent may call without asking. Add a row when the server gains a (safe) tool.
const ATELIER_TOOL_NAMES: &[&str] = &["sessions", "read", "send", "links", "comments", "comment", "resolve"];

fn atelier_tools() -> String {
    ATELIER_TOOL_NAMES.iter().map(|t| format!("mcp__{ATELIER_SERVER}__{t}")).collect::<Vec<_>>().join(",")
}

const READ_ONLY_NOTE: &str =
    "You are in another session's worktree, read-only. Don't modify tracked files; build and test output is fine.";

/// How long a stopping process gets before it is killed.
const GRACE: Duration = Duration::from_secs(3);
const STDERR_TAIL_LINES: usize = 20;
/// How long a settings change may hold up the message after it. CC answers at once when idle.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ClaudeCode {
    /// The `claude` executable.
    pub bin: PathBuf,
    /// `--permission-mode`. `auto` lets CC decide and ask only when it wants a person.
    pub permission_mode: String,
    pub extra_args: Vec<String>,
}

impl Default for ClaudeCode {
    fn default() -> Self {
        Self { bin: "claude".into(), permission_mode: "auto".into(), extra_args: Vec::new() }
    }
}

impl ClaudeCode {
    fn command(&self, spec: &StartSpec) -> (Command, Option<String>) {
        let mut cmd = Command::new(&self.bin);
        cmd.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            &self.permission_mode,
        ]);
        let native_id = match &spec.resume {
            Resume::New => {
                cmd.args(["--session-id", spec.session.as_str()]);
                Some(spec.session.to_string())
            }
            Resume::Continue { native_id } => {
                cmd.args(["--resume", native_id]);
                Some(native_id.clone())
            }
            Resume::Fork { native_id, at } => {
                cmd.args(["--resume", native_id, "--fork-session"]);
                if let Some(at) = at {
                    cmd.args(["--resume-session-at", at]);
                }
                None // learned from the init message
            }
        };
        if let Some(model) = &spec.model {
            cmd.args(["--model", model]);
        }
        if let Some(effort) = spec.effort {
            cmd.args(["--effort", effort.as_str()]);
        }
        let mut append: Vec<&str> = Vec::new();
        if spec.read_only {
            // A convention backed by the permission mode, not a sandbox: Bash can still write.
            cmd.args(["--disallowedTools", "Edit,Write,NotebookEdit"]);
            append.push(READ_ONLY_NOTE);
        }
        if let Some(mcp) = &spec.mcp {
            // Alongside the user's own MCP servers (no --strict-mcp-config). The tools are Atelier's own and
            // read-only, so they run without a prompt.
            let config = json!({ "mcpServers": { ATELIER_SERVER: {
                "type": "http",
                "url": mcp.url,
                "headers": { "Authorization": format!("Bearer {}", mcp.token) },
            } } });
            cmd.args(["--mcp-config", &config.to_string(), "--allowedTools", &atelier_tools()]);
        }
        if let Some(extra) = &spec.system_append {
            append.push(extra);
        }
        if !append.is_empty() {
            // One flag: a repeated one may replace the earlier value.
            cmd.args(["--append-system-prompt", &append.join("\n\n")]);
        }
        // Agents run in their own worktree; build-tool env inherited from wherever atelierd was started
        // would point their cargo runs back at another checkout.
        cmd.env_remove("TS_RS_EXPORT_DIR");
        cmd.args(&self.extra_args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        (cmd, native_id)
    }
}

impl AgentDriver for ClaudeCode {
    fn kind(&self) -> AgentKind {
        AgentKind::ClaudeCode
    }

    fn start(&self, spec: StartSpec) -> Result<AgentHandle> {
        let (mut cmd, native_id) = self.command(&spec);
        let mut child = cmd.spawn().with_context(|| format!("spawning {}", self.bin.display()))?;
        let pid = child.id();
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");

        let (ev_tx, ev_rx) = mpsc::channel(256);
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (line_tx, line_rx) = mpsc::unbounded_channel::<String>();
        let (kill_tx, kill_rx) = oneshot::channel::<()>();
        let stopping = Arc::new(AtomicBool::new(false));
        // Inputs of pending permission requests: CC wants `updatedInput` on allow.
        let pending: Pending = Arc::default();
        let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();

        // Our own control requests waiting for CC's answer (request id → waiter).
        let acks: Acks = Arc::default();
        let applied = Applied { model: spec.model.clone(), effort: spec.effort };
        let stdin = Stdin { stdin, lines: line_rx, acks: acks.clone(), applied };
        tokio::spawn(write_stdin(stdin, cmd_rx, pending.clone(), stopping.clone(), kill_tx));

        let tail_w = tail.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(target: "claude.stderr", "{line}");
                let mut t = tail_w.lock().unwrap();
                if t.len() == STDERR_TAIL_LINES {
                    t.pop_front();
                }
                t.push_back(line);
            }
        });

        let reader = {
            let ev_tx = ev_tx.clone();
            let known = native_id.clone();
            tokio::spawn(read_stdout(stdout, ev_tx, line_tx, pending, acks, known))
        };

        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s,
                _ = kill_rx => {
                    tokio::select! {
                        s = child.wait() => s,
                        _ = tokio::time::sleep(GRACE) => {
                            let _ = child.start_kill();
                            child.wait().await
                        }
                    }
                }
            };
            // Deliver everything it printed before reporting the exit.
            let _ = reader.await;
            let reason = if stopping.load(Ordering::Acquire) { ExitReason::Stopped } else { ExitReason::Exited };
            let stderr_tail = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
            let code = status.ok().and_then(|s| s.code());
            let _ = ev_tx.send(DriverEvent::Exited(ProcessExited { reason, code, stderr_tail, detail: None })).await;
        });

        Ok(AgentHandle { pid, native_id, cmds: cmd_tx, events: ev_rx })
    }
}

type Pending = Arc<Mutex<HashMap<String, Value>>>;
/// Waiters for the `control_response` to one of our requests; told whether it succeeded.
type Acks = Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>;

/// The model and effort CC is using, as far as we've told it.
#[derive(Debug, Clone, PartialEq)]
struct Applied {
    model: Option<String>,
    effort: Option<Effort>,
}

/// The writing end: stdin, the replies the reader wants written, and our requests awaiting answers.
struct Stdin {
    stdin: ChildStdin,
    lines: mpsc::UnboundedReceiver<String>,
    acks: Acks,
    applied: Applied,
}

impl Stdin {
    /// Send what differs from `want` and wait (bounded) for CC to take it, so the message written next runs
    /// with it. Replies the reader queues meanwhile still go out: CC may be mid-turn and waiting on one.
    async fn configure(&mut self, want: Applied) -> std::io::Result<()> {
        let mut requests = Vec::new();
        if want.model != self.applied.model {
            let model = want.model.clone().unwrap_or_else(|| "default".into());
            requests.push((json!({ "subtype": "set_model", "model": model }), true));
        }
        if want.effort != self.applied.effort {
            let effort = want.effort.map(Effort::as_str);
            requests.push((json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } }), false));
        }
        let deadline = tokio::time::sleep(ACK_TIMEOUT);
        tokio::pin!(deadline);
        for (request, is_model) in requests {
            let id = uuid::Uuid::now_v7().to_string();
            let (tx, mut rx) = oneshot::channel();
            self.acks.lock().unwrap().insert(id.clone(), tx);
            let line = json!({ "type": "control_request", "request_id": id, "request": request });
            write_line(&mut self.stdin, &line.to_string()).await?;
            let ok = loop {
                tokio::select! {
                    ok = &mut rx => break ok.unwrap_or(false),
                    Some(line) = self.lines.recv() => write_line(&mut self.stdin, &line).await?,
                    _ = &mut deadline => {
                        tracing::warn!("claude: no answer to {request}");
                        self.acks.lock().unwrap().remove(&id);
                        break false;
                    }
                }
            };
            // A refused change leaves CC as it was; the next message tries again.
            match (ok, is_model) {
                (true, true) => self.applied.model = want.model.clone(),
                (true, false) => self.applied.effort = want.effort,
                (false, _) => {}
            }
        }
        Ok(())
    }
}

/// A plain string for text alone; content blocks (images first, as the API prefers) when there are pictures.
fn user_content(text: String, images: &[atelier_core::domain::Image]) -> serde_json::Value {
    if images.is_empty() {
        return json!(text);
    }
    let mut blocks: Vec<_> = images
        .iter()
        .map(|i| json!({ "type": "image", "source": { "type": "base64", "media_type": i.media_type, "data": i.data } }))
        .collect();
    if !text.trim().is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    json!(blocks)
}

async fn write_stdin(
    mut w: Stdin,
    mut cmds: mpsc::UnboundedReceiver<AgentCmd>,
    pending: Pending,
    stopping: Arc<AtomicBool>,
    kill: oneshot::Sender<()>,
) {
    loop {
        let line = tokio::select! {
            Some(line) = w.lines.recv() => line,
            cmd = cmds.recv() => match cmd {
                Some(AgentCmd::Send { text, images }) => json!({
                    "type": "user",
                    "message": { "role": "user", "content": user_content(text, &images) },
                })
                .to_string(),
                Some(AgentCmd::Configure { model, effort }) => {
                    if w.configure(Applied { model, effort }).await.is_err() {
                        break;
                    }
                    continue;
                }
                Some(AgentCmd::Interrupt) => json!({
                    "type": "control_request",
                    "request_id": uuid::Uuid::now_v7().to_string(),
                    "request": { "subtype": "interrupt" },
                })
                .to_string(),
                Some(AgentCmd::Answer { request_id, decision }) => {
                    let original = pending.lock().unwrap().remove(&request_id);
                    permission_response(&request_id, decision, original)
                }
                Some(AgentCmd::Shutdown) | None => break,
            },
        };
        if write_line(&mut w.stdin, &line).await.is_err() {
            break; // process is gone; the exit is reported by the wait task
        }
    }
    // Closing stdin asks CC to finish; the wait task kills it after GRACE.
    stopping.store(true, Ordering::Release);
    drop(w);
    let _ = kill.send(());
}

/// The `control_response` answering a `can_use_tool` request. `original` is the request's
/// input, echoed back when an allow doesn't replace it.
fn permission_response(request_id: &str, decision: PermissionDecision, original: Option<Value>) -> String {
    let response = match decision {
        PermissionDecision::Allow { updated_input, updated_permissions } => {
            let mut r = json!({
                "behavior": "allow",
                "updatedInput": updated_input.or(original).unwrap_or(json!({})),
            });
            if let Some(perms) = updated_permissions {
                r["updatedPermissions"] = perms;
            }
            r
        }
        PermissionDecision::Deny { message } => json!({
            "behavior": "deny",
            "message": message,
        }),
    };
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response },
    })
    .to_string()
}

async fn write_line(stdin: &mut ChildStdin, line: &str) -> std::io::Result<()> {
    stdin.write_all(line.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await
}

async fn read_stdout(
    stdout: tokio::process::ChildStdout,
    events: mpsc::Sender<DriverEvent>,
    replies: mpsc::UnboundedSender<String>,
    pending: Pending,
    acks: Acks,
    mut known_id: Option<String>,
) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!("claude stdout: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                tracing::warn!("claude: non-JSON line: {}", truncate(&line, 200));
                continue;
            }
        };
        for ev in classify(msg, &mut known_id, &pending, &acks, &replies) {
            if events.send(ev).await.is_err() {
                return; // nobody is listening any more
            }
        }
    }
}

/// Map one stdout message to driver events. Pure apart from bookkeeping, so
/// it is unit-testable without a process.
fn classify(
    mut msg: Value,
    known_id: &mut Option<String>,
    pending: &Pending,
    acks: &Acks,
    replies: &mpsc::UnboundedSender<String>,
) -> Vec<DriverEvent> {
    let ty = msg.get("type").and_then(Value::as_str).unwrap_or("unknown").to_owned();
    let subtype = msg.get("subtype").and_then(Value::as_str).unwrap_or("").to_owned();
    let mut out = Vec::with_capacity(1);

    match ty.as_str() {
        "stream_event" => {
            let event = msg.get_mut("event").map(Value::take).unwrap_or(Value::Null);
            out.push(DriverEvent::Ephemeral { kind: format!("{NS}.stream_event"), body: raw(&event) });
        }
        "system" if matches!(subtype.as_str(), "status" | "thinking_tokens") => {
            out.push(DriverEvent::Ephemeral { kind: format!("{NS}.system"), body: raw(&msg) });
        }
        "system" if subtype == "init" => {
            if let Some(id) = msg.get("session_id").and_then(Value::as_str)
                && known_id.as_deref() != Some(id)
            {
                *known_id = Some(id.to_owned());
                out.push(DriverEvent::Bound { native_id: id.to_owned() });
            }
            out.push(DriverEvent::Raw { kind: format!("{NS}.system"), body: raw(&msg) });
            out.push(DriverEvent::TurnStarted(TurnStarted {}));
        }
        "system" if subtype == "background_tasks_changed" => {
            out.push(DriverEvent::Raw { kind: format!("{NS}.system"), body: raw(&msg) });
            out.push(DriverEvent::Background(background_tasks(&msg)));
        }
        "assistant" => {
            strip_signatures(&mut msg);
            out.push(DriverEvent::Raw { kind: format!("{NS}.assistant"), body: raw(&msg) });
        }
        "result" => {
            let is_error = msg.get("is_error").and_then(Value::as_bool).unwrap_or(false) || subtype != "success";
            out.push(DriverEvent::TurnEnded(TurnEnded {
                is_error,
                cost_usd: msg.get("total_cost_usd").and_then(Value::as_f64),
                duration_ms: msg.get("duration_ms").and_then(Value::as_u64),
                raw: msg,
            }));
        }
        "control_request" => {
            let request_id = msg.get("request_id").and_then(Value::as_str).unwrap_or_default().to_owned();
            let request = msg.get_mut("request").map(Value::take).unwrap_or(Value::Null);
            match request.get("subtype").and_then(Value::as_str) {
                Some("can_use_tool") => {
                    let tool = request.get("tool_name").and_then(Value::as_str).unwrap_or("?").to_owned();
                    let input = request.get("input").cloned().unwrap_or(Value::Null);
                    pending.lock().unwrap().insert(request_id.clone(), input.clone());
                    out.push(DriverEvent::Permission(PermissionRequested { request_id, tool, input, raw: request }));
                }
                other => {
                    // Unhandled host callbacks must still be answered, or CC waits forever.
                    tracing::warn!("claude: unhandled control_request {other:?}");
                    let _ = replies.send(
                        json!({
                            "type": "control_response",
                            "response": { "subtype": "error", "request_id": request_id,
                                          "error": "not supported by Atelier" },
                        })
                        .to_string(),
                    );
                }
            }
        }
        "control_response" => {
            let response = msg.get("response");
            let id = response.and_then(|r| r.get("request_id")).and_then(Value::as_str).unwrap_or_default();
            let ok = response.and_then(|r| r.get("subtype")).and_then(Value::as_str) == Some("success");
            if let Some(waiter) = acks.lock().unwrap().remove(id) {
                // A refused settings change (an unknown model) is worth showing; acks of the rest are noise.
                if !ok {
                    out.push(DriverEvent::Raw { kind: format!("{NS}.control_response"), body: raw(&msg) });
                }
                let _ = waiter.send(ok);
            }
        }
        "keep_alive" => {}
        _ => out.push(DriverEvent::Raw { kind: format!("{NS}.{ty}"), body: raw(&msg) }),
    }
    out
}

/// `tasks` of a `background_tasks_changed` message: the full list of what is still running.
fn background_tasks(msg: &Value) -> AgentBackground {
    let field = |t: &Value, k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
    let tasks = msg
        .get("tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some(BackgroundTask {
                id: field(t, "task_id")?,
                description: field(t, "description").unwrap_or_default(),
                kind: field(t, "task_type"),
            })
        })
        .collect();
    AgentBackground { tasks }
}

/// Thinking-block signatures are large opaque blobs only the API needs
/// (CC keeps its own transcript for resuming). Don't store or ship them.
pub fn strip_signatures(msg: &mut Value) {
    if let Some(blocks) = msg.pointer_mut("/message/content").and_then(Value::as_array_mut) {
        for b in blocks {
            if let Some(o) = b.as_object_mut() {
                o.remove("signature");
                if o.get("type").and_then(Value::as_str) == Some("redacted_thinking") {
                    o.remove("data");
                }
            }
        }
    }
}

fn raw(v: &Value) -> Box<RawValue> {
    serde_json::value::to_raw_value(v).expect("Value always serializes")
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

#[cfg(test)]
mod tests;
