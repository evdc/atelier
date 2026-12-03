use anyhow::Result;
use atelier_core::domain::*;
use atelier_core::{Event, stream};
use atelier_proto::{SessionRow, SessionStatus};
use atelier_store::{Change, Projection};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::parse;

pub const VIEW: &str = "sessions";

/// Session summaries: status, liveness, pending requests, spend.
///
/// Status is a pure function of lifecycle events:
///
/// ```text
/// user.message ─▶ running ─(permission.requested)─▶ waiting
/// turn.started while idle/failed (the agent woke itself) ─▶ running
///                    ▲  └──────(turn.ended)──────▶ idle | failed
///                    └──(permission.answered, none left pending)
/// process.exited while running/waiting ─▶ failed (idle if Atelier stopped it)
/// ```
///
/// `background` counts the agent's running background tasks (latest `agent.background`); an idle session
/// with some is still waiting on its own work. Their process going away ends them.
///
/// Vendor events (`cc.*`) are deliberately ignored: they don't change the
/// summary, and touching rows per message would churn every watcher.
pub struct Sessions;

impl Projection for Sessions {
    fn name(&self) -> &'static str {
        "sessions"
    }
    fn version(&self) -> u32 {
        10
    }
    fn migrate(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id         TEXT PRIMARY KEY,
                project    TEXT NOT NULL,
                stream     TEXT NOT NULL,
                title      TEXT NOT NULL,
                agent      TEXT NOT NULL,
                workspace  TEXT NOT NULL,      -- JSON (domain::Workspace)
                model      TEXT,
                effort     TEXT,
                native_id  TEXT,
                status     TEXT NOT NULL,
                alive      INTEGER NOT NULL DEFAULT 0,
                pending    INTEGER NOT NULL DEFAULT 0,
                turns      INTEGER NOT NULL DEFAULT 0,
                cost_usd   REAL NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                archived   INTEGER NOT NULL DEFAULT 0,
                imported   INTEGER NOT NULL DEFAULT 0,
                -- Archiving released the worktree; the directory may be pooled for another session.
                worktree_removed INTEGER NOT NULL DEFAULT 0,
                parent     TEXT,
                -- Hops of the latest input (0 for a person's message): what a `send` from this session counts from.
                last_input_hops INTEGER NOT NULL DEFAULT 0,
                background INTEGER NOT NULL DEFAULT 0,
                ticket     TEXT,
                -- Space-separated ticket-like ids named by the title, branch and first prompt (see `guesses`).
                ticket_guesses TEXT NOT NULL DEFAULT ''
             ) STRICT;
             -- One row per imported history file; `offset` is how far into it the log has seen.
             CREATE TABLE IF NOT EXISTS imports (
                path      TEXT PRIMARY KEY,
                native_id TEXT NOT NULL,
                session   TEXT NOT NULL,
                offset    INTEGER NOT NULL DEFAULT 0
             ) STRICT;
             CREATE INDEX IF NOT EXISTS sessions_by_project ON sessions(project, updated_at);",
        )
    }
    fn reset(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch("DROP TABLE IF EXISTS sessions; DROP TABLE IF EXISTS imports;")
    }

    fn apply(&mut self, db: &Connection, ev: &Event, out: &mut Vec<Change>) -> Result<()> {
        // Only lifecycle kinds matter; bail early on everything else (most events).
        let kind = ev.kind.as_str();
        if !(kind.starts_with("session.")
            || kind.starts_with("workspace.")
            || kind.starts_with("user.")
            || kind.starts_with("turn.")
            || kind.starts_with("permission.")
            || kind.starts_with("process.")
            || kind.starts_with("agent.")
            || kind.starts_with("import."))
        {
            return Ok(());
        }
        let Some((project, id)) = stream::parse_session(&ev.stream) else {
            return Ok(());
        };
        let id = id.as_str();

        if let Some(p) = parse::<ImportProgressed>(ev) {
            db.execute("UPDATE imports SET offset = ?1 WHERE path = ?2", params![p.offset as i64, p.path])?;
            if let Some(at) = p.at {
                db.execute("UPDATE sessions SET updated_at = MAX(updated_at, ?1) WHERE id = ?2", params![at, id])?;
                out.push(Change::new(VIEW, id, Some(project.0.clone())));
                out.push(Change::new(super::projects::VIEW, project.0, None));
            }
            return Ok(());
        }

        if let Some(s) = parse::<SessionCreated>(ev) {
            let at = s.started_at.unwrap_or(ev.ts);
            let (imported, native_id) = match &s.origin {
                Some(Origin::Imported { native_id, path }) => {
                    db.execute(
                        "INSERT OR IGNORE INTO imports (path, native_id, session) VALUES (?1, ?2, ?3)",
                        params![path, native_id, id],
                    )?;
                    (true, Some(native_id.as_str()))
                }
                None => (false, None),
            };
            db.execute(
                "INSERT OR IGNORE INTO sessions
                   (id, project, stream, title, agent, workspace, model, native_id, imported, status,
                    created_at, updated_at, parent, ticket, ticket_guesses, effort)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?9, ?10, 'idle', ?8, ?8, ?11, ?12, ?13, ?14)",
                params![
                    id,
                    project.as_str(),
                    ev.stream,
                    s.title,
                    serde_json::to_value(s.agent)?.as_str(),
                    serde_json::to_string(&s.workspace)?,
                    s.model,
                    at,
                    native_id,
                    imported,
                    s.parent.as_ref().map(|p| p.as_str()),
                    s.ticket,
                    if s.ticket.is_some() {
                        String::new()
                    } else {
                        guesses([s.title.as_str(), s.workspace.branch.as_deref().unwrap_or_default()]).join(" ")
                    },
                    s.effort.map(Effort::as_str),
                ],
            )?;
        } else {
            let Some((status, pending, turns)) = db
                .query_row("SELECT status, pending, turns FROM sessions WHERE id = ?1", [id], |r| {
                    Ok((SessionStatus::parse(&r.get::<_, String>(0)?), r.get::<_, u32>(1)?, r.get::<_, u32>(2)?))
                })
                .optional()?
            else {
                return Ok(()); // events for a session we never saw created
            };

            // `UPDATE sessions SET <sql>, updated_at = <ts> WHERE id = <id>`
            let set = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> rusqlite::Result<usize> {
                let n = args.len();
                let q = format!("UPDATE sessions SET {sql}, updated_at = ?{} WHERE id = ?{}", n + 1, n + 2);
                let mut all = args.to_vec();
                all.push(&ev.ts);
                all.push(&id);
                db.prepare_cached(&q)?.execute(all.as_slice())
            };
            use SessionStatus::*;

            if let Some(m) = parse::<UserMessage>(ev) {
                // The first prompt may name the ticket too; only for sessions that weren't started on one.
                if turns == 0 {
                    let found: Option<(Option<String>, String)> = db
                        .query_row("SELECT ticket, ticket_guesses FROM sessions WHERE id = ?1", [id], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })
                        .optional()?;
                    if let Some((None, known)) = found {
                        let mut all: Vec<String> = known.split_whitespace().map(str::to_owned).collect();
                        for g in guesses([m.text.as_str()]) {
                            if !all.contains(&g) {
                                all.push(g);
                            }
                        }
                        all.truncate(MAX_GUESSES);
                        set("ticket_guesses = ?1", &[&all.join(" ")])?;
                    }
                }
                set("status = ?1, last_input_hops = 0", &[&Running.as_str()])?;
            } else if parse::<TurnStarted>(ev).is_some() {
                // A turn a message started is already running; only a turn the agent began itself changes it.
                if !matches!(status, Idle | Failed) {
                    return Ok(());
                }
                set("status = ?1", &[&Running.as_str()])?;
            } else if let Some(m) = parse::<AgentMessage>(ev) {
                // It queues behind a turn in progress, so it can't clear a pending request.
                let next = if pending > 0 { Waiting } else { Running };
                set("status = ?1, last_input_hops = ?2", &[&next.as_str(), &m.hops])?;
            } else if let Some(t) = parse::<TurnEnded>(ev) {
                let next = if pending > 0 {
                    Waiting
                } else if t.is_error {
                    Failed
                } else {
                    Idle
                };
                set(
                    "status = ?1, turns = turns + 1, cost_usd = cost_usd + ?2",
                    &[&next.as_str(), &t.cost_usd.unwrap_or(0.0)],
                )?;
            } else if parse::<PermissionRequested>(ev).is_some() {
                set("status = ?1, pending = pending + 1", &[&Waiting.as_str()])?;
            } else if parse::<PermissionAnswered>(ev).is_some() {
                let left = pending.saturating_sub(1);
                let next = if left > 0 { Waiting } else { Running };
                set("status = ?1, pending = ?2", &[&next.as_str(), &left])?;
            } else if let Some(p) = parse::<ProcessStarted>(ev) {
                set("alive = 1, native_id = COALESCE(?1, native_id)", &[&p.native_id])?;
            } else if let Some(b) = parse::<AgentBackground>(ev) {
                set("background = ?1", &[&(b.tasks.len() as u32)])?;
            } else if let Some(b) = parse::<AgentBound>(ev) {
                set("native_id = ?1", &[&b.native_id])?;
            } else if let Some(x) = parse::<ProcessExited>(ev) {
                let next = match (status, x.reason) {
                    (Running | Waiting, ExitReason::Stopped) => Idle,
                    (Running | Waiting, _) => Failed,
                    (s, _) => s,
                };
                set("alive = 0, pending = 0, background = 0, status = ?1", &[&next.as_str()])?;
            } else if let Some(c) = parse::<SessionConfigured>(ev) {
                set("model = ?1, effort = ?2", &[&c.model, &c.effort.map(Effort::as_str)])?;
            } else if let Some(r) = parse::<SessionRenamed>(ev) {
                set("title = ?1", &[&r.title])?;
            } else if parse::<SessionArchived>(ev).is_some() {
                set("archived = 1", &[])?;
            } else if parse::<SessionUnarchived>(ev).is_some() {
                set("archived = 0", &[])?;
            } else if parse::<WorkspaceRemoved>(ev).is_some() {
                set("worktree_removed = 1", &[])?;
            } else {
                return Ok(()); // e.g. user.interrupt: the turn.ended that follows is what counts
            }
        }

        out.push(Change::new(VIEW, id, Some(project.0.clone())));
        out.push(Change::new(super::projects::VIEW, project.0, None));
        Ok(())
    }
}

const MAX_GUESSES: usize = 8;

/// Ticket-like ids (`AT-045`: 2–6 letters, a dash, digits) in `texts`, upper-cased, in order, without repeats.
/// Case-insensitive because branch names are lower-cased slugs. Over-matches (`utf-8`) on purpose: the client
/// keeps only the ones that name a real ticket, which the projection can't know.
fn guesses<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in texts {
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if !b[i].is_ascii_alphabetic() || (i > 0 && b[i - 1].is_ascii_alphanumeric()) {
                i += 1;
                continue;
            }
            let letters = b[i..].iter().take_while(|c| c.is_ascii_alphabetic()).count();
            let dash = i + letters;
            let digits = b.get(dash + 1..).map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count());
            let end = dash + 1 + digits;
            let bounded = !b.get(end).is_some_and(|c| c.is_ascii_alphanumeric());
            if (2..=6).contains(&letters) && b.get(dash) == Some(&b'-') && digits > 0 && bounded {
                let id = text[i..end].to_ascii_uppercase();
                if !out.contains(&id) && out.len() < MAX_GUESSES {
                    out.push(id);
                }
            }
            i += letters.max(1);
        }
    }
    out
}

const SELECT: &str = "SELECT id, project, stream, title, agent, workspace, model, status, alive, pending,
                             turns, cost_usd, created_at, updated_at, archived, imported, parent, background, ticket,
                             ticket_guesses, effort
                      FROM sessions";

pub fn list(c: &Connection, project: Option<&str>) -> Result<Vec<SessionRow>> {
    let rows = match project {
        Some(p) => {
            let mut q = c.prepare_cached(&format!("{SELECT} WHERE project = ?1 ORDER BY updated_at DESC"))?;
            q.query_map([p], row)?.collect::<rusqlite::Result<Vec<_>>>()?
        }
        None => {
            let mut q = c.prepare_cached(&format!("{SELECT} ORDER BY updated_at DESC"))?;
            q.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?
        }
    };
    Ok(rows)
}

pub fn get(c: &Connection, id: &str) -> Result<Option<SessionRow>> {
    let mut q = c.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?;
    Ok(q.query_row([id], row).optional()?)
}

/// Whether archiving let go of this session's worktree, so its directory no longer belongs to it.
pub fn worktree_removed(c: &Connection, id: &str) -> Result<bool> {
    Ok(c.query_row("SELECT worktree_removed FROM sessions WHERE id = ?1", [id], |r| r.get(0))
        .optional()?
        .unwrap_or(false))
}

/// The agent's own session id, for resuming.
pub fn native_id(c: &Connection, id: &str) -> Result<Option<String>> {
    Ok(c.query_row("SELECT native_id FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
}

/// Hops of the input that started the session's latest turn.
pub fn last_input_hops(c: &Connection, id: &str) -> Result<u32> {
    Ok(c.query_row("SELECT last_input_hops FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?.unwrap_or(0))
}

/// Sessions the log says have a live process (used for recovery on startup).
pub fn alive(c: &Connection) -> Result<Vec<SessionRow>> {
    let mut q = c.prepare_cached(&format!("{SELECT} WHERE alive = 1"))?;
    Ok(q.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
}

fn row(r: &Row) -> rusqlite::Result<SessionRow> {
    let json_err = |i, e: serde_json::Error| {
        rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
    };
    let agent: String = r.get(4)?;
    let workspace: String = r.get(5)?;
    Ok(SessionRow {
        id: r.get::<_, String>(0)?.as_str().into(),
        project: r.get::<_, String>(1)?.as_str().into(),
        stream: r.get(2)?,
        title: r.get(3)?,
        agent: serde_json::from_value(agent.into()).map_err(|e| json_err(4, e))?,
        workspace: serde_json::from_str(&workspace).map_err(|e| json_err(5, e))?,
        model: r.get(6)?,
        status: SessionStatus::parse(&r.get::<_, String>(7)?),
        alive: r.get(8)?,
        pending: r.get(9)?,
        turns: r.get(10)?,
        cost_usd: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        archived: r.get(14)?,
        imported: r.get(15)?,
        parent: r.get::<_, Option<String>>(16)?.map(|p| p.as_str().into()),
        background: r.get(17)?,
        ticket: r.get(18)?,
        ticket_guesses: r.get::<_, String>(19)?.split_whitespace().map(str::to_owned).collect(),
        effort: r.get::<_, Option<String>>(20)?.as_deref().and_then(Effort::parse),
    })
}

/// Where an imported history file has been read up to, if it has been imported.
pub fn import_offset(c: &Connection, path: &str) -> Result<Option<(String, u64)>> {
    Ok(c.query_row("SELECT session, offset FROM imports WHERE path = ?1", [path], |r| {
        Ok((r.get(0)?, r.get::<_, i64>(1)? as u64))
    })
    .optional()?)
}

/// Whether a session already has this agent session id (started here, or imported).
pub fn has_native_id(c: &Connection, native_id: &str) -> Result<bool> {
    Ok(c.query_row("SELECT 1 FROM sessions WHERE native_id = ?1", [native_id], |_| Ok(())).optional()?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use atelier_core::{Actor, NewEvent};
    use atelier_store::Store;

    async fn created(stream: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("db"), super::super::projections()).unwrap();
        let created = SessionCreated {
            id: "s1".into(),
            project: "p1".into(),
            title: "t".into(),
            agent: AgentKind::ClaudeCode,
            workspace: Workspace {
                mode: WorkspaceMode::Direct,
                path: "/w".into(),
                branch: None,
                base: None,
                from: None,
                snapshot: None,
            },
            model: None,
            effort: None,
            origin: None,
            started_at: None,
            parent: None,
            ticket: None,
        };
        store.append_one(NewEvent::new(stream, Actor::Atelier, &created)).await.unwrap();
        (dir, store)
    }

    #[test]
    fn guesses_find_ticket_ids_in_titles_slugs_and_prompts() {
        assert_eq!(guesses(["Implement ticket AT-045."]), ["AT-045"]);
        assert_eq!(guesses(["atelier/implement-ticket-at-045-157b35e4"]), ["AT-045"]);
        assert_eq!(guesses(["fix AT-1 and at-22, not AT-4x or 7AT-3"]), ["AT-1", "AT-22"]);
        assert!(guesses(["no ids here, just words-and-more"]).is_empty());
    }

    #[tokio::test]
    async fn a_session_keeps_its_ticket_and_guesses_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("db"), super::super::projections()).unwrap();
        let mk = |id: &str, title: &str, ticket: Option<&str>| SessionCreated {
            id: id.into(),
            project: "p1".into(),
            title: title.into(),
            agent: AgentKind::ClaudeCode,
            workspace: Workspace {
                mode: WorkspaceMode::Direct,
                path: "/w".into(),
                branch: None,
                base: None,
                from: None,
                snapshot: None,
            },
            model: None,
            effort: None,
            origin: None,
            started_at: None,
            parent: None,
            ticket: ticket.map(Into::into),
        };
        for c in [mk("a", "Work", Some("AT-001")), mk("b", "Old work on AT-002", None), mk("c", "Plain", None)] {
            let stream = format!("p/p1/s/{}", c.id.as_str());
            store.append_one(NewEvent::new(&stream, Actor::Atelier, &c)).await.unwrap();
        }
        let msg = UserMessage { text: "please do AT-003 first".into(), images: vec![] };
        store.append_one(NewEvent::new("p/p1/s/c", Actor::User, &msg)).await.unwrap();
        let get_ = async |id: &'static str| store.read(move |c| get(c, id)).await.unwrap().unwrap();
        let a = get_("a").await;
        assert_eq!((a.ticket.as_deref(), a.ticket_guesses.len()), (Some("AT-001"), 0));
        let b = get_("b").await;
        assert_eq!((b.ticket, b.ticket_guesses), (None, vec!["AT-002".to_owned()]));
        assert_eq!(get_("c").await.ticket_guesses, ["AT-003"]);
    }

    #[tokio::test]
    async fn background_is_the_latest_task_count_until_the_process_exits() {
        let stream = "p/p1/s/s1";
        let (_dir, store) = created(stream).await;
        let background = async || store.read(|c| get(c, "s1")).await.unwrap().unwrap().background;
        let task = |id: &str| BackgroundTask { id: id.into(), description: String::new(), kind: None };
        let changed = |tasks| NewEvent::new(stream, Actor::Agent("s1".into()), &AgentBackground { tasks });

        store.append_one(changed(vec![task("a"), task("b")])).await.unwrap();
        assert_eq!(background().await, 2);
        store.append_one(changed(vec![task("b")])).await.unwrap();
        assert_eq!(background().await, 1);
        let exited =
            ProcessExited { reason: ExitReason::Stopped, code: None, stderr_tail: String::new(), detail: None };
        store.append_one(NewEvent::new(stream, Actor::Atelier, &exited)).await.unwrap();
        assert_eq!(background().await, 0);
    }

    #[tokio::test]
    async fn a_turn_the_agent_starts_itself_is_running() {
        let stream = "p/p1/s/s1";
        let (_dir, store) = created(stream).await;
        let status = async || store.read(|c| get(c, "s1")).await.unwrap().unwrap().status;
        let agent = || Actor::Agent("s1".into());
        let started = || NewEvent::new(stream, agent(), &TurnStarted {});
        let ended = || {
            NewEvent::new(
                stream,
                agent(),
                &TurnEnded { is_error: false, cost_usd: None, duration_ms: None, raw: serde_json::Value::Null },
            )
        };

        // As seen in a real log: on resume, CC first spends a short turn on stale task notifications, and only
        // then takes the person's message. The session is running for both.
        let msg = UserMessage { text: "go".into(), images: vec![] };
        store.append_one(NewEvent::new(stream, Actor::User, &msg)).await.unwrap();
        store.append_one(started()).await.unwrap();
        assert_eq!(status().await, SessionStatus::Running);
        store.append_one(ended()).await.unwrap();
        assert_eq!(status().await, SessionStatus::Idle);
        store.append_one(started()).await.unwrap();
        assert_eq!(status().await, SessionStatus::Running);
        store.append_one(ended()).await.unwrap();
        assert_eq!(status().await, SessionStatus::Idle);

        // Waiting on a person stays waiting.
        store.append_one(NewEvent::new(stream, Actor::User, &msg)).await.unwrap();
        let ask = PermissionRequested {
            request_id: "r".into(),
            tool: "Bash".into(),
            input: serde_json::Value::Null,
            raw: serde_json::Value::Null,
        };
        store.append_one(NewEvent::new(stream, agent(), &ask)).await.unwrap();
        store.append_one(started()).await.unwrap();
        assert_eq!(status().await, SessionStatus::Waiting);
    }

    #[tokio::test]
    async fn last_input_hops_follows_the_latest_input() {
        let stream = "p/p1/s/s1";
        let (_dir, store) = created(stream).await;
        let hops = || store.read(|c| last_input_hops(c, "s1"));
        assert_eq!(hops().await.unwrap(), 0);

        let msg = |hops| AgentMessage {
            from: "s2".into(),
            text: "hi".into(),
            mode: MessageMode::Tell,
            hops,
            refs: vec![],
            ask_id: None,
        };
        store.append_one(NewEvent::new(stream, Actor::Agent("s2".into()), &msg(3))).await.unwrap();
        assert_eq!(hops().await.unwrap(), 3);
        let row = store.read(|c| get(c, "s1")).await.unwrap().unwrap();
        assert_eq!(row.status, SessionStatus::Running);

        // A person's word resets it; the agent's own events don't touch it.
        store
            .append_one(NewEvent::new(stream, Actor::User, &UserMessage { text: "ok".into(), images: vec![] }))
            .await
            .unwrap();
        assert_eq!(hops().await.unwrap(), 0);
        store.append_one(NewEvent::new(stream, Actor::Agent("s2".into()), &msg(5))).await.unwrap();
        let turn = TurnEnded { is_error: false, cost_usd: None, duration_ms: None, raw: serde_json::Value::Null };
        store.append_one(NewEvent::new(stream, Actor::Agent("s1".into()), &turn)).await.unwrap();
        assert_eq!(hops().await.unwrap(), 5);
    }
}
