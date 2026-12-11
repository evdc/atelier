//! The client ⇄ server protocol, spoken as JSON text frames over one
//! WebSocket per client. TypeScript types are generated from this file
//! (`make gen`); `web/src/lib/conn.ts` is the client side.
//!
//! Three primitives, all resumable:
//!
//! - **sub** — raw events of a stream (or stream prefix) from a seq, then
//!   live. A reconnecting client re-subscribes from `last_seen + 1`.
//!   Ephemeral events (token deltas) are delivered live only.
//! - **watch** — a server-side view (a projection table): a full snapshot,
//!   then row upserts/removals as they change. Cheap for lists.
//! - **rpc** — commands. They never return state; state arrives through
//!   subs and watches, so every client converges on the same log.

pub mod local;

use std::sync::Arc;

use atelier_core::domain::{AgentKind, Effort, PermissionDecision, Quote, Workspace, WorkspaceMode};
use atelier_core::stream::StreamFilter;
use atelier_core::{Event, ProjectId, Seq, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use ts_rs::TS;

/// Bump on any incompatible change to this file.
pub const PROTOCOL: u32 = 1;

/// Bump whenever a view row, call or result gains something a client relies on. Old and new still talk (it isn't
/// [`PROTOCOL`]): a client newer than its server fills the missing row fields with defaults and says the server
/// needs updating. `web/src/lib/conn.ts` holds the client's copy; a test keeps them equal.
pub const SCHEMA: u32 = 6;

/// Binary frames starting with this big-endian u32 hold one server message as zlib-deflated JSON, instead of
/// terminal output (whose ids are small counters). Only sent to clients that asked for them in `hello`; large
/// history pages shrink ~7x, which is most of the wait for a long session on a phone.
pub const DEFLATED: u32 = u32::MAX;

pub type SubId = u32;
pub type WatchId = u32;
pub type RpcId = u32;

// ─── client → server ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Must be the first frame.
    Hello {
        protocol: u32,
        /// Free-form client description, for logs.
        client: String,
        #[serde(default)]
        #[ts(optional)]
        token: Option<String>,
        /// The client can inflate [`DEFLATED`] frames. Without it, every message stays a text frame.
        #[serde(default)]
        #[ts(optional)]
        deflate: Option<bool>,
    },
    Sub {
        id: SubId,
        filter: StreamFilter,
        /// First seq wanted (1 = from the beginning).
        #[ts(type = "number")]
        from: Seq,
    },
    Unsub {
        id: SubId,
    },
    Watch {
        id: WatchId,
        view: ViewName,
        /// Narrow to one partition (e.g. a project id for `sessions`).
        #[serde(default)]
        #[ts(optional)]
        scope: Option<String>,
    },
    Unwatch {
        id: WatchId,
    },
    Rpc {
        id: RpcId,
        call: Call,
    },
    /// Stream a terminal's output to this connection: what the server still holds of it (a replay, preceded by
    /// `term_replay`), then live, as binary frames. Also sets its size, so the last device to attach decides it.
    TermAttach {
        term: TermId,
        cols: u16,
        rows: u16,
    },
    TermDetach {
        term: TermId,
    },
    /// Keystrokes and pastes, as the terminal emulator produced them.
    TermInput {
        term: TermId,
        data: String,
    },
    TermResize {
        term: TermId,
        cols: u16,
        rows: u16,
    },
    /// How many output bytes of this attachment the client has drawn, in all. The server keeps at most a window
    /// of bytes unacknowledged, so a flood of output (`yes`, a huge `cat`) can't outrun the client.
    TermAck {
        term: TermId,
        #[ts(type = "number")]
        bytes: u64,
    },
    /// Is this connection still alive? Answered with `pong` ahead of anything already queued, so the reply waits for
    /// at most the frame being written. A socket can die without either end being told (a laptop sleeping, a phone
    /// suspending the app); a missing pong is how the client finds out in seconds instead of minutes. Since schema 6.
    Ping {
        n: u32,
    },
}

/// A session's model and effort. `None` is the agent's own default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSettings {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
}

/// A live terminal on the server. Numbers rather than uuids: they prefix every binary output frame.
pub type TermId = u32;

/// Commands. Each is one method; the server replies with `result` or `error`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "method", content = "params")]
pub enum Call {
    /// Add a directory on the server as a project.
    #[serde(rename = "project.add")]
    ProjectAdd {
        path: String,
        #[serde(default)]
        #[ts(optional)]
        name: Option<String>,
    },
    #[serde(rename = "project.remove")]
    ProjectRemove { project: ProjectId },

    /// Create a session and send its first message. Result: `{ id }`.
    #[serde(rename = "session.create")]
    SessionCreate {
        project: ProjectId,
        prompt: String,
        #[serde(default)]
        workspace: WorkspaceMode,
        #[serde(default)]
        #[ts(optional)]
        title: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        model: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        effort: Option<Effort>,
        /// The session whose worktree this one shares (`workspace: shared`) or branches from
        /// (`workspace: worktree`). Required for `shared`; refused for `direct`.
        #[serde(default)]
        #[ts(optional)]
        from: Option<SessionId>,
        /// The session starting this one (an agent's `spawn`). Subject to the spawn limits.
        #[serde(default)]
        #[ts(optional)]
        parent: Option<SessionId>,
        /// The ticket (its id) this session works on.
        #[serde(default)]
        #[ts(optional)]
        ticket: Option<String>,
    },
    /// Send a message; starts (or resumes) the agent process if needed.
    #[serde(rename = "session.send")]
    ///
    /// From an agent (through the MCP server) it becomes an `agent.message` in the target instead, and
    /// `refs` (events in the sender's stream) travel with it. A person's `refs` are ignored.
    SessionSend {
        session: SessionId,
        text: String,
        #[serde(default)]
        #[ts(type = "Array<number>", optional)]
        refs: Vec<i64>,
        /// Pictures to show the agent. A person's only; an agent's are ignored.
        #[serde(default)]
        #[ts(as = "Option<Vec<atelier_core::domain::Image>>", optional)]
        images: Vec<atelier_core::domain::Image>,
        /// The model and effort for this message and the ones after it; absent keeps the session's.
        /// A person's only, like `images`.
        #[serde(default)]
        #[ts(optional)]
        settings: Option<AgentSettings>,
    },
    #[serde(rename = "session.interrupt")]
    SessionInterrupt { session: SessionId },
    #[serde(rename = "session.answer")]
    SessionAnswer { session: SessionId, request_id: String, decision: PermissionDecision },
    /// Set a session's title (the person's rename). Result: none.
    #[serde(rename = "session.rename")]
    SessionRename { session: SessionId, title: String },
    /// Stop the agent process. The session stays and can be resumed.
    #[serde(rename = "session.stop")]
    SessionStop { session: SessionId },
    /// Archive a session and, when it's safe, remove its worktree and branch.
    /// Result: [`Archived`].
    #[serde(rename = "session.archive")]
    SessionArchive { session: SessionId },
    /// Put an archived session back in the list. Does not restore a removed worktree.
    /// Result: none.
    #[serde(rename = "session.unarchive")]
    SessionUnarchive { session: SessionId },
    /// What the session changed in its workspace. Result: [`Changes`].
    #[serde(rename = "session.changes")]
    SessionChanges { session: SessionId },
    /// Commit everything in the session's worktree and merge it into the
    /// project's checked-out branch. On conflicts the agent is told to resolve
    /// them; call again once it has. Result: [`MergeResult`].
    #[serde(rename = "session.merge")]
    SessionMerge { session: SessionId },
    /// The session's workspace as it is now, uncommitted and untracked files included, as a git bundle for a
    /// client to unpack into a clone of its own ("sync to this computer"). `have`: commits that clone already has
    /// (its newest refs), left out of the bundle. A read: nothing is logged. Result: [`SessionExport`].
    #[serde(rename = "session.export")]
    SessionExport {
        session: SessionId,
        #[serde(default)]
        #[ts(as = "Option<Vec<String>>", optional)]
        have: Vec<String>,
    },
    /// The unified diff of one changed file. Result: `{ patch }`.
    #[serde(rename = "session.diff")]
    SessionDiff { session: SessionId, path: String },
    /// Copy the project's existing Claude Code sessions (and new lines of ones
    /// already copied) into the log. Only runs when asked. Result: [`Imported`].
    #[serde(rename = "project.import")]
    ProjectImport { project: ProjectId },
    /// Set a ticket's `status:` in `.atelier/tickets/<ticket>.md` (`ticket` is the id, the filename stem).
    /// `expect` is the status the client last saw: if the file says otherwise the call is refused and
    /// nothing is written. Result: none.
    #[serde(rename = "ticket.update")]
    TicketUpdate {
        project: ProjectId,
        ticket: String,
        status: String,
        #[serde(default)]
        #[ts(optional)]
        expect: Option<String>,
    },
    /// Replace a project's board config (`.atelier/board.json`). Refused if it has problems, so the UI
    /// shows them rather than writing a half-fixed file. Keys the file has and `config` doesn't are kept.
    /// Result: none.
    #[serde(rename = "board.update")]
    BoardUpdate { project: ProjectId, config: BoardConfig },
    /// Write a mirrored file under `.atelier/` if it still reads `base` on disk: `base` is the `hash` of a
    /// [`DocRow`], or null to create (refused if the file exists). A mismatch is refused as
    /// `stale: <current hash>` with nothing written; the client merges and retries. Result: none.
    #[serde(rename = "file.write")]
    FileWrite { project: ProjectId, path: String, text: String, base: Option<String> },
    /// Read a text file inside the project checkout, or inside `session`'s worktree when given. A read, not a
    /// command (like `session.diff`): nothing is logged. `path` is relative; anything that resolves outside the
    /// root (`..`, an absolute path, a symlink out) is refused, as are files over 1 MB or with NUL bytes.
    /// Result: [`FileText`].
    #[serde(rename = "file.read")]
    FileRead {
        project: ProjectId,
        path: String,
        #[serde(default)]
        #[ts(optional)]
        session: Option<SessionId>,
    },
    /// The Markdown files anywhere in the project checkout (or `session`'s worktree), or every file with `all`, for
    /// the Files view. Git's ignore rules apply in a repository; elsewhere dependency/build folders are skipped.
    /// Dot-paths other than `.atelier/` are left out. A read. Result: [`FilePaths`].
    #[serde(rename = "file.list")]
    FileList {
        project: ProjectId,
        #[serde(default)]
        #[ts(optional)]
        session: Option<SessionId>,
        #[serde(default)]
        #[ts(optional)]
        all: Option<bool>,
    },
    /// Directories inside `path` on the server (default: its user's home), for
    /// the add-project picker. Result: [`DirListing`].
    #[serde(rename = "fs.list")]
    FsList {
        #[serde(default)]
        #[ts(optional)]
        path: Option<String>,
        /// Include dot-directories.
        #[serde(default)]
        #[ts(optional)]
        hidden: Option<bool>,
    },
    /// Recently changed git repositories in the usual places under the
    /// server's home. Result: [`Suggestions`].
    #[serde(rename = "fs.suggest")]
    FsSuggest {},
    /// Search sessions by what was said in them, across all projects or within `project`. A read: nothing is
    /// logged. Result: `Vec<SearchHit>`, best first.
    #[serde(rename = "search.query")]
    SearchQuery {
        q: String,
        #[serde(default)]
        #[ts(optional)]
        project: Option<ProjectId>,
        /// Sessions to return (default 30, at most 100).
        #[serde(default)]
        #[ts(optional)]
        limit: Option<u32>,
    },
    /// Start a shell on the server in the project checkout, or in `session`'s worktree. Terminals aren't
    /// logged; they show in the `terminals` view and end when the shell exits, on `terminal.close`, when their
    /// session is archived, or when the server stops. Result: `{ id }`.
    #[serde(rename = "terminal.open")]
    TerminalOpen {
        project: ProjectId,
        #[serde(default)]
        #[ts(optional)]
        session: Option<SessionId>,
        cols: u16,
        rows: u16,
    },
    /// Hang up a terminal's shell. Result: none.
    #[serde(rename = "terminal.close")]
    TerminalClose { term: TermId },
    /// Comment on a file (`quote` is the text it is about; none for the whole file), or answer a thread with
    /// `reply_to` (its first comment's id; the reply goes on the thread's file, whatever `path` says).
    /// Result: `{ id }`, the new comment's id.
    #[serde(rename = "comment.add")]
    CommentAdd {
        project: ProjectId,
        path: String,
        text: String,
        #[serde(default)]
        #[ts(optional)]
        quote: Option<Quote>,
        #[serde(default)]
        #[ts(type = "number", optional)]
        reply_to: Option<Seq>,
    },
    /// Mark a thread done (or, with `resolved: false`, not done). Result: none.
    #[serde(rename = "comment.resolve")]
    CommentResolve {
        project: ProjectId,
        #[ts(type = "number")]
        id: Seq,
        resolved: bool,
    },
    /// Take a comment back; a thread's first comment takes the thread with it. Result: none.
    #[serde(rename = "comment.delete")]
    CommentDelete {
        project: ProjectId,
        #[ts(type = "number")]
        id: Seq,
    },
}

impl Call {
    /// Whether an agent (through the MCP server) may make this call. Removing projects and browsing the
    /// server's filesystem are for the person at the keyboard. An agent edits its board's file directly. An agent
    /// may comment and resolve, but not take back what anyone wrote.
    pub fn agent_allowed(&self) -> bool {
        !matches!(
            self,
            Call::ProjectRemove { .. }
                | Call::FsList { .. }
                | Call::FsSuggest {}
                | Call::BoardUpdate { .. }
                | Call::TerminalOpen { .. }
                | Call::TerminalClose { .. }
                | Call::CommentDelete { .. }
        )
    }
}

/// Result of `project.import`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Imported {
    /// Sessions newly added.
    pub sessions: u32,
    /// Messages copied, across new and continued sessions.
    pub messages: u32,
}

/// Result of `session.export`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionExport {
    /// The worktree's HEAD commit.
    pub head: String,
    /// A commit whose tree is the worktree as it is now, with `head` as its parent; `head` itself when clean.
    pub snapshot: String,
    /// The ref in the bundle that points at `snapshot`.
    pub bundle_ref: String,
    /// The bundle, base64. Empty when the client already has `snapshot`.
    pub bundle: String,
}

/// Result of `file.read`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileText {
    pub text: String,
    /// FNV-1a of `text` as 16 hex digits, like [`DocRow::hash`].
    pub hash: String,
}

/// Result of `file.list`: project-relative paths, sorted.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FilePaths {
    pub paths: Vec<String>,
    /// The listing stopped at its cap; more files exist.
    #[serde(default)]
    pub truncated: bool,
}

/// One session found by `search.query`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SearchHit {
    pub session: SessionId,
    pub project: ProjectId,
    /// The session's current title.
    pub title: String,
    pub archived: bool,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// The best-matching event.
    #[ts(type = "number")]
    pub seq: Seq,
    /// What matched there: `title`, `user`, `agent` or `tool`.
    pub role: String,
    /// Text around the match; `\u{2}` and `\u{3}` surround each matched term. Plain text, never HTML.
    pub snippet: String,
    /// Matching messages in this session (among the best 200 overall).
    pub hits: u32,
    /// Higher is better. Only comparable within one result list.
    pub score: f64,
}

/// Result of `fs.list`. Directories only, capped at 500 entries.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirListing {
    pub path: String,
    /// `None` at the filesystem root.
    pub parent: Option<String>,
    pub entries: Vec<DirEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    /// Has a `.git` entry (a repository, or a worktree).
    pub is_git: bool,
}

/// Result of `fs.suggest`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Suggestions {
    pub entries: Vec<Suggestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Suggestion {
    pub path: String,
    pub name: String,
}

/// Result of `session.archive`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Archived {
    /// The worktree and branch were deleted.
    pub removed: bool,
    /// Why they were kept, when they were.
    #[serde(default)]
    #[ts(optional)]
    pub kept: Option<String>,
}

/// Result of `session.merge`.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MergeResult {
    /// The branch the session's work was merged into (or tried to be).
    pub target: String,
    pub merged: bool,
    /// Files left conflicted in the worktree; the agent has been asked to fix them.
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    /// Not tracked by git yet.
    Untracked,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FileChange {
    pub path: String,
    pub status: ChangeStatus,
    pub added: u32,
    pub removed: u32,
}

/// Result of `session.changes`: a snapshot of the workspace against its base.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Changes {
    pub base: String,
    pub files: Vec<FileChange>,
}

// ─── server → client ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        protocol: u32,
        /// [`SCHEMA`]. Always sent; optional because servers from before it was added leave it out (read: 1).
        #[ts(optional)]
        schema: Option<u32>,
        server: String,
        #[ts(type = "number")]
        head: Seq,
    },
    /// A batch of persisted events for a sub, in seq order.
    Events {
        sub: SubId,
        events: Vec<Arc<Event>>,
    },
    /// The sub has delivered all history; what follows is live.
    Live {
        sub: SubId,
    },
    /// Answers `ping`.
    Pong {
        n: u32,
    },
    /// An ephemeral event (not persisted, never replayed).
    Eph {
        sub: SubId,
        stream: String,
        kind: String,
        #[ts(type = "unknown")]
        body: Arc<RawValue>,
    },
    /// The full current contents of a watched view (also re-sent after a lag).
    Snapshot {
        watch: WatchId,
        #[ts(type = "unknown[]")]
        rows: Vec<Value>,
    },
    /// Rows that changed since the last snapshot/patch.
    Patch {
        watch: WatchId,
        #[ts(type = "unknown[]")]
        upsert: Vec<Value>,
        remove: Vec<String>,
    },
    Result {
        id: RpcId,
        #[ts(type = "unknown")]
        ok: Value,
    },
    Error {
        id: RpcId,
        error: String,
    },
    /// The connection is about to close (bad hello, protocol mismatch…).
    Fatal {
        error: String,
    },
    /// Clear the terminal: the output that follows starts afresh from what the server still holds. Sent on
    /// attach, and if the client fell so far behind that output it hadn't drawn was dropped.
    TermReplay {
        term: TermId,
    },
    /// The shell exited; nothing more will come. (Output itself arrives as binary frames: the terminal id as a
    /// big-endian u32, then the bytes.)
    TermExit {
        term: TermId,
        #[ts(optional)]
        code: Option<i32>,
    },
}

// ─── views ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ViewName {
    /// Rows: [`ProjectRow`]. Unscoped.
    Projects,
    /// Rows: [`SessionRow`]. Scope: project id.
    Sessions,
    /// Rows: [`UsageRow`], at most one. Unscoped.
    Usage,
    /// Rows: [`TicketRow`]. Scope: project id.
    Tickets,
    /// Rows: [`BoardRow`], one per project (defaults if it has no `board.json`). Scope: project id.
    Board,
    /// Rows: [`DocRow`], at most one. Scope (required): `<project>/<path>` of a mirrored `.atelier/` file.
    Doc,
    /// Rows: [`DocEntry`], the project's Markdown documents under `.atelier/` outside `tickets/`. Scope: project id.
    Docs,
    /// Rows: [`TermRow`], every live terminal. Unscoped. Not a projection: terminals aren't in the log.
    Terminals,
    /// Rows: [`LinkRow`], the links from and to one thing, newest first. Scope (required): its item key
    /// (`s/<session>`, `p/<project>/ticket/<id>`, `p/<project>/file/<path>`, `p/<project>/commit/<sha>`).
    Links,
    /// Rows: [`CommentRow`], every comment on one file, oldest first. Scope (required): `<project>/<path>`.
    Comments,
}

impl ViewName {
    pub fn as_str(self) -> &'static str {
        match self {
            ViewName::Projects => "projects",
            ViewName::Sessions => "sessions",
            ViewName::Usage => "usage",
            ViewName::Tickets => "tickets",
            ViewName::Board => "board",
            ViewName::Doc => "doc",
            ViewName::Docs => "docs",
            ViewName::Terminals => "terminals",
            ViewName::Links => "links",
            ViewName::Comments => "comments",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRow {
    pub id: ProjectId,
    pub name: String,
    pub path: String,
    pub is_git: bool,
    #[ts(type = "number")]
    pub added_at: i64,
    /// Last activity in any of its sessions.
    #[ts(type = "number")]
    pub updated_at: i64,
    pub sessions: u32,
    /// Sessions currently running a turn.
    pub running: u32,
    /// Sessions blocked on a person.
    pub waiting: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// A turn is in progress.
    Running,
    /// Blocked on a permission request or question.
    Waiting,
    /// Ready for the next message.
    Idle,
    /// The last turn errored or the process died mid-turn.
    Failed,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Running => "running",
            SessionStatus::Waiting => "waiting",
            SessionStatus::Idle => "idle",
            SessionStatus::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "failed" => Self::Failed,
            _ => Self::Idle,
        }
    }
}

/// A live terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TermRow {
    pub id: TermId,
    pub project: ProjectId,
    /// Whose worktree it runs in; none for the project checkout.
    #[ts(optional)]
    pub session: Option<SessionId>,
    pub cwd: String,
    /// The foreground program's name: the shell, or what it's running.
    pub title: String,
    /// Something other than the shell is in the foreground.
    pub busy: bool,
    #[ts(type = "number")]
    pub created_at: i64,
}

/// One ticket file. Free-form strings throughout: which statuses exist is project configuration.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TicketRow {
    /// `<project>/<path>`: what patches' `remove` lists carry. (`id` is only unique within a project.)
    pub key: String,
    pub project: ProjectId,
    /// Relative to the project root, e.g. `.atelier/tickets/AT-036.md`.
    pub path: String,
    /// The filename stem, whatever the front matter says.
    pub id: String,
    pub title: String,
    /// Verbatim and trimmed; `""` when the ticket has none.
    pub status: String,
    pub size: String,
    pub milestone: String,
    pub area: String,
    pub depends: Vec<String>,
    /// `- [x]` items and all checklist items in the body.
    pub checks_done: u32,
    pub checks_total: u32,
    /// Something the file got wrong (bad front matter, id mismatch); shown as a quiet warning.
    #[ts(optional)]
    pub problem: Option<String>,
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionRow {
    pub id: SessionId,
    pub project: ProjectId,
    /// The session's event stream (`p/<project>/s/<id>`).
    pub stream: String,
    pub title: String,
    pub agent: AgentKind,
    pub workspace: Workspace,
    /// The model and effort the next message runs with (`None`: the agent's default).
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub status: SessionStatus,
    /// Whether an agent process is attached right now.
    pub alive: bool,
    /// Unanswered permission requests / questions.
    pub pending: u32,
    pub turns: u32,
    pub cost_usd: f64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub archived: bool,
    /// Read from the agent's own history rather than started here.
    pub imported: bool,
    /// The session that spawned this one.
    pub parent: Option<SessionId>,
    /// Background tasks (shells, monitors…) the agent has running. Its process is kept while there are any.
    pub background: u32,
    /// The ticket this session was started on.
    pub ticket: Option<String>,
    /// Ticket-like ids (`AT-045`) the title, first prompt or branch mention, for sessions that predate `ticket`.
    /// Only a guess: the client keeps those that name a real ticket and shows them as "probably".
    pub ticket_guesses: Vec<String>,
}

/// Subscription usage, from the latest `cc.rate_limit_event` per window across
/// all sessions. The row is absent until a window has been reported.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageRow {
    /// Always `global`: the view has a single row.
    pub id: String,
    pub five_hour: Option<LimitWindow>,
    pub seven_day: Option<LimitWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LimitWindow {
    /// Fraction of the window's allowance used, when the vendor reports it.
    #[ts(type = "number | null")]
    pub utilization: Option<f64>,
    /// Unix milliseconds when the window resets, when reported.
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
}

/// One mirrored file's current text. Rows: at most one per watch.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DocRow {
    /// `<project>/<path>`.
    pub key: String,
    pub project: ProjectId,
    /// Relative to the project root, e.g. `.atelier/tickets/AT-036.md`.
    pub path: String,
    pub text: String,
    /// FNV-1a of `text` as 16 hex digits (a u64 doesn't fit a JS number): the `base` of the next `file.write`.
    pub hash: String,
    /// The `file.changed` event this text is from.
    #[ts(type = "number")]
    pub seq: i64,
    /// Who made that change: `user`, `atelier`, or `agent:<session id>`.
    pub actor: String,
    /// When, in unix milliseconds.
    #[ts(type = "number")]
    pub at: i64,
}

/// One document in the Docs list: a mirrored Markdown file, without its text.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DocEntry {
    /// `<project>/<path>`.
    pub key: String,
    pub project: ProjectId,
    pub path: String,
    #[ts(type = "number")]
    pub len: i64,
}

/// A project's board config (`.atelier/board.json`), effective: the file's contents once validated, or defaults.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BoardConfig {
    /// Every known status, in the order a status picker offers them.
    #[serde(default)]
    pub statuses: Vec<String>,
    #[serde(default)]
    pub columns: Vec<BoardColumn>,
    /// Keys this version doesn't know, kept so a rewrite doesn't drop a newer client's additions.
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BoardColumn {
    pub title: String,
    /// Tickets whose status is in here are shown in this column. Dropping a ticket here sets the first one.
    #[serde(default)]
    pub statuses: Vec<String>,
    /// Rendered narrow by default.
    #[serde(default)]
    pub collapsed: bool,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: serde_json::Map<String, Value>,
}

/// Rows: one per project. The view answers for every project, with defaults where there is no file.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BoardRow {
    /// The project (the row key and the watch scope).
    pub id: ProjectId,
    pub config: BoardConfig,
    /// What was fixed or ignored while validating the file, one line each. Empty for defaults.
    pub problems: Vec<String>,
    /// Whether `.atelier/board.json` exists in the project.
    pub from_file: bool,
}

/// One link: `src` points at `dst`. Written as an `at://` address in a file or a message, or implied by how a
/// session was started (its parent, the worktree it came from, its ticket) or by a message between sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkRow {
    /// Opaque, stable for the row's life.
    pub key: String,
    /// Where the link was written (for a message between sessions, the receiver's project).
    pub project: ProjectId,
    /// Item key of the thing the link is in (see [`ViewName::Links`]).
    pub src: String,
    /// The `at://` address of the exact place: the session event, or the file.
    pub src_url: String,
    /// `mentions` (an address in text), `spawned-by`, `branched-from`, `shares`, `works-on`, `depends-on`,
    /// `messaged`. Read as "src <rel> dst".
    pub rel: String,
    pub dst: String,
    /// The address as written, canonicalized.
    pub dst_url: String,
    /// The line the address was written on, cut short; empty for implied links.
    pub context: String,
    /// The event that made the link.
    #[ts(type = "number")]
    pub seq: i64,
    /// When, in unix milliseconds.
    #[ts(type = "number")]
    pub at: i64,
}

/// One comment on a file (see `comment.added`). A thread is a first comment and the replies to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CommentRow {
    /// `id`, as text: what patches' `remove` lists carry.
    pub key: String,
    /// The `comment.added` event's seq.
    #[ts(type = "number")]
    pub id: Seq,
    pub project: ProjectId,
    pub path: String,
    /// The thread's first comment; `id` itself for a first comment.
    #[ts(type = "number")]
    pub thread: Seq,
    /// `user`, or `agent:<session id>`.
    pub actor: String,
    pub text: String,
    /// What the thread is about; only on a first comment, and not always there.
    pub quote: Option<Quote>,
    /// The thread is done (first comments only).
    pub resolved: bool,
    /// Who resolved it, as `actor`.
    pub resolved_by: Option<String>,
    #[ts(type = "number")]
    pub at: i64,
}
