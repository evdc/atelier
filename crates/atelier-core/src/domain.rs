//! Bodies of the events Atelier itself writes.
//!
//! Vendor output is stored as-is under its own namespace (e.g. `cc.assistant`
//! for Claude Code) and interpreted by projections; it is not modelled here.
//!
//! Rules for changing this file: the log is immutable, so a body type may
//! only gain *optional* fields (`#[serde(default)]`). Anything else is a new
//! kind.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::{EventBody, ProjectId, Seq, SessionId};

macro_rules! kind {
    ($t:ty, $k:literal) => {
        impl EventBody for $t {
            const KIND: &'static str = $k;
        }
    };
}

// ─── projects (stream: global) ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectAdded {
    pub id: ProjectId,
    pub name: String,
    /// Absolute path on the server.
    pub path: String,
    pub is_git: bool,
}
kind!(ProjectAdded, "project.added");

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRemoved {
    pub id: ProjectId,
}
kind!(ProjectRemoved, "project.removed");

/// The project directory became (or stopped being) a git work tree after it was added, e.g. `git init` later.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectGitChanged {
    pub id: ProjectId,
    pub is_git: bool,
}
kind!(ProjectGitChanged, "project.git_changed");

// ─── project files (stream: p/<project>) ────────────────────────────────────

/// A file under the project's `.atelier/` was created, edited or deleted. Carries the whole new text so a
/// projection can fold the latest content from the event alone.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileChanged {
    /// Relative to the project root, `/`-separated (e.g. `.atelier/tickets/AT-035.md`).
    pub path: String,
    /// `None` means the file was deleted.
    pub text: Option<String>,
}
kind!(FileChanged, "file.changed");

// ─── sessions (stream: p/<project>/s/<session>) ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "kebab-case")]
pub enum AgentKind {
    ClaudeCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceMode {
    /// A fresh git worktree on its own branch (the default).
    #[default]
    Worktree,
    /// The project directory itself.
    Direct,
    /// Another session's worktree, read-only.
    Shared,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Workspace {
    pub mode: WorkspaceMode,
    /// Where the agent runs.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Commit the worktree was created from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The session this workspace came from: the owner for `Shared`, the snapshot source for a branched `Worktree`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SessionId>,
    /// For a branched `Worktree`, the snapshot commit it started from (also its `base`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionCreated {
    pub id: SessionId,
    pub project: ProjectId,
    pub title: String,
    pub agent: AgentKind,
    pub workspace: Workspace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `None`: the agent's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    /// Where the session came from, when Atelier didn't start it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Unix ms the conversation really began, for imports (an event's `ts` is
    /// when it was appended, not when it happened).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    /// The session that started this one (`spawn`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionId>,
    /// The ticket (its id) this session works on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
}
kind!(SessionCreated, "session.created");

/// How hard the agent thinks. Not every model supports every level; the agent falls back where it doesn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh, Effort::Max].into_iter().find(|e| e.as_str() == s)
    }
}

/// The person changed the model or effort for this message and the ones after it. Both fields are the whole
/// new setting (`None`: the agent's default), not a patch. Logged just before the message that asked for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionConfigured {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}
kind!(SessionConfigured, "session.configured");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Origin {
    /// Read from the agent's own history on disk.
    Imported {
        /// The agent's session id (what `claude --resume` takes).
        native_id: String,
        /// The history file it was read from.
        path: String,
    },
}

/// Part of an imported history file was copied into the session's stream.
/// `offset` is the byte position just past the last line imported, so a later
/// import continues from there.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportProgressed {
    pub path: String,
    #[ts(type = "number")]
    pub offset: u64,
    /// Unix ms of the newest message copied, so the session sorts by when it was last active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | null")]
    pub at: Option<i64>,
}
kind!(ImportProgressed, "import.progressed");

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionRenamed {
    pub title: String,
}
kind!(SessionRenamed, "session.renamed");

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionArchived {}
kind!(SessionArchived, "session.archived");

/// The person put an archived session back in their list. It does not restore a worktree
/// that archiving removed.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionUnarchived {}
kind!(SessionUnarchived, "session.unarchived");

/// A session's branch was deleted and it let go of its worktree (on archive, when nothing
/// would be lost). The directory is deleted too unless `pooled`, in which case it waits,
/// detached, for the next session.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkspaceRemoved {
    pub path: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pooled: bool,
}
kind!(WorkspaceRemoved, "workspace.removed");

/// A message from the person to the agent. Starts a turn.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UserMessage {
    pub text: String,
    /// Pasted or dropped pictures (screenshots), sent to the agent with the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Image>>", optional)]
    pub images: Vec<Image>,
}

/// A picture attached to a message. Stored inline, so the log alone replays the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Image {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`: what the model accepts.
    pub media_type: String,
    /// Base64, without a `data:` prefix.
    pub data: String,
}
kind!(UserMessage, "user.message");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "kebab-case")]
pub enum MessageMode {
    /// Fire and forget: the target may reply with its own `send`.
    Tell,
    /// The sender is waiting for the target's answer (`ask`).
    Ask,
}

/// A message from another session, in the *target's* stream. The sender's side is already in its own
/// transcript as the tool call. Starts a turn, like `user.message`, but is not the person and not a reason
/// to notify them. `actor` is `agent:<from>`; `cause` is the sender's `cc.assistant` event that made the call.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentMessage {
    pub from: SessionId,
    /// What the sender wrote, without the envelope the target sees.
    pub text: String,
    pub mode: MessageMode,
    /// One more than the hops of the input that started the sender's turn; a person's message counts as 0.
    pub hops: u32,
    /// Events in the sender's stream the text points at.
    #[serde(default)]
    #[ts(type = "Array<number>")]
    pub refs: Vec<Seq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_id: Option<String>,
}
kind!(AgentMessage, "agent.message");

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UserInterrupt {}
kind!(UserInterrupt, "user.interrupt");

/// The agent process started. `native_id` is the agent's own session id
/// (what `claude --resume` takes), when known at spawn.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProcessStarted {
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub native_id: Option<String>,
}
kind!(ProcessStarted, "process.started");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "kebab-case")]
pub enum ExitReason {
    /// Atelier stopped it (idle, user stop, shutdown).
    Stopped,
    /// It exited on its own.
    Exited,
    /// The server went away while it was running; found on restart.
    ServerRestart,
    /// It failed to start.
    SpawnFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProcessExited {
    pub reason: ExitReason,
    #[serde(default)]
    pub code: Option<i32>,
    /// Last lines of stderr, for diagnosing crashes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stderr_tail: String,
    /// Why, beyond `reason`: `"idle"` when the supervisor reaped an idle process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
kind!(ProcessExited, "process.exited");

/// The agent learned (or changed) its own session id, e.g. after a fork.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentBound {
    pub native_id: String,
}
kind!(AgentBound, "agent.bound");

/// The agent's background work (shells, monitors, subagents) changed. `tasks` is everything still running,
/// not a delta, so the latest one is the state. The vendor's own record is logged alongside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentBackground {
    pub tasks: Vec<BackgroundTask>,
}
kind!(AgentBackground, "agent.background");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BackgroundTask {
    /// The vendor's task id.
    pub id: String,
    #[serde(default)]
    pub description: String,
    /// The vendor's task type (e.g. `local_bash`, `local_agent`).
    #[serde(default)]
    pub kind: Option<String>,
}

/// The agent began a turn. Most follow a message, but an agent may start one itself, e.g. when a background
/// task it was waiting on finishes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnStarted {}
kind!(TurnStarted, "turn.started");

/// A turn finished (successfully, with an error, or interrupted).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TurnEnded {
    pub is_error: bool,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub duration_ms: Option<u64>,
    /// The vendor's own end-of-turn record, verbatim.
    #[ts(type = "unknown")]
    pub raw: Value,
}
kind!(TurnEnded, "turn.ended");

/// The agent wants a person: a tool permission, or a question for the user.
///
/// Pending permission requests are void once their process exits
/// (`process.exited`); there is no separate cancellation event.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PermissionRequested {
    /// Opaque id used to answer it.
    pub request_id: String,
    pub tool: String,
    #[ts(type = "unknown")]
    pub input: Value,
    /// The vendor's request, verbatim (carries e.g. permission suggestions).
    #[ts(type = "unknown")]
    pub raw: Value,
}
kind!(PermissionRequested, "permission.requested");

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "behavior", rename_all = "kebab-case")]
pub enum PermissionDecision {
    Allow {
        /// Replaces the tool input (e.g. AskUserQuestion answers).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(type = "unknown")]
        updated_input: Option<Value>,
        /// Permission rules to apply with this allow, verbatim from the request's
        /// `permission_suggestions` ("always allow"). Forwarded as `updatedPermissions`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(type = "unknown")]
        updated_permissions: Option<Value>,
    },
    Deny {
        /// Shown to the agent as the reason the tool was refused.
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PermissionAnswered {
    pub request_id: String,
    pub decision: PermissionDecision,
}
kind!(PermissionAnswered, "permission.answered");

// ─── comments (stream: p/<project>) ─────────────────────────────────────────

/// A comment on a file, by the person or an agent. Its id is this event's seq. Comments live in the log, not in
/// the file: they don't touch the text, and they hold through edits by quoting what they are about
/// ([`crate::quote`]). Any file can have them, mirrored or not.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CommentAdded {
    /// Relative to the project root, `/`-separated.
    pub path: String,
    /// The text it is about. `None` for a reply, or for a comment on the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
    /// Markdown; `at://` addresses in it are links.
    pub text: String,
    /// The thread this answers: the id of its first comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | null")]
    pub reply_to: Option<Seq>,
}
kind!(CommentAdded, "comment.added");

/// Where a comment points: the W3C Web Annotation `TextQuoteSelector` (the selected text and a little on either
/// side), plus the version of the file it was made on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Quote {
    pub exact: String,
    /// Up to 32 characters just before `exact`.
    #[serde(default)]
    pub prefix: String,
    /// Up to 32 characters just after it.
    #[serde(default)]
    pub suffix: String,
    /// `hash` (as in `DocRow`) of the text it was made on; empty if unknown.
    #[serde(default)]
    pub hash: String,
}

/// A thread was marked done, or (with `reopened`) not done after all.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CommentResolved {
    /// The thread: its first comment's id.
    #[ts(type = "number")]
    pub id: Seq,
    #[serde(default)]
    pub reopened: bool,
}
kind!(CommentResolved, "comment.resolved");

/// A comment was taken back. Deleting a thread's first comment deletes the thread.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CommentDeleted {
    #[ts(type = "number")]
    pub id: Seq,
}
kind!(CommentDeleted, "comment.deleted");
