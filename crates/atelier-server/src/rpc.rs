//! Command handlers. Each validates, appends events, and returns a small
//! result (usually an id). State reaches clients through subs and watches,
//! never through RPC results.
//!
//! Deliberate exceptions: `session.changes`, `session.diff`, `fs.list` and
//! `fs.suggest` return a computed snapshot of the filesystem (git's view of a
//! worktree, a directory listing). That's a read, like `cat`, not state of the
//! system; nothing is logged for it. `search.query` is a read too: a ranked
//! answer to one question, too ad hoc to be a watched view.
//!
//! Every call runs *as* someone: the person (`Actor::User`) or an agent (`Actor::Agent`, from the MCP server).
//! The actor and the event that caused the call go onto everything the call appends. Agents may not make
//! every call ([`Call::agent_allowed`]).

use anyhow::{Context, Result, anyhow, bail};
use atelier_core::domain::{
    AgentKind, AgentMessage, CommentAdded, CommentDeleted, CommentResolved, MessageMode, ProjectAdded,
    ProjectGitChanged, ProjectRemoved, Quote, SessionArchived, SessionCreated, SessionRenamed, SessionUnarchived,
    WorkspaceMode, WorkspaceRemoved,
};
use atelier_core::{Actor, NewEvent, ProjectId, Seq, SessionId, stream};
use atelier_proto::{AgentSettings, Archived, BoardConfig, Call, ProjectRow, SessionRow, SessionStatus};
use serde_json::{Value, json};

use crate::{App, board, browse, files, views, workspace};

const MAX_TITLE_CHARS: usize = 200;
const MAX_IMAGES: usize = 8;
/// Base64 bytes per picture; the API's own limit is 5 MB.
const MAX_IMAGE_BYTES: usize = 7 * 1024 * 1024;

fn check_images(images: &[atelier_core::domain::Image]) -> Result<()> {
    if images.len() > MAX_IMAGES {
        bail!("at most {MAX_IMAGES} images per message");
    }
    for i in images {
        if !matches!(i.media_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
            bail!("unsupported image type {}", i.media_type);
        }
        if i.data.len() > MAX_IMAGE_BYTES {
            bail!("an image is larger than 5 MB");
        }
    }
    Ok(())
}

pub async fn handle(app: &App, actor: Actor, cause: Option<Seq>, call: Call) -> Result<Value> {
    if matches!(actor, Actor::Agent(_)) && !call.agent_allowed() {
        bail!("only a person can do that");
    }
    match call {
        Call::ProjectAdd { path, name } => project_add(app, &actor, cause, path, name).await,
        Call::ProjectRemove { project } => {
            let p = project_row(app, project.as_str()).await?;
            let id = p.id.0.clone();
            let live = app.store.read(move |c| views::sessions::list(c, Some(&id))).await?;
            if live.iter().any(|s| s.alive) {
                bail!("{} has running agents; stop them first", p.name);
            }
            app.terminals.close_project(&p.id);
            app.store.append_one(event(stream::GLOBAL, &actor, cause, &ProjectRemoved { id: p.id })).await?;
            Ok(Value::Null)
        }
        Call::SessionCreate { project, prompt, workspace, title, model, effort, from, parent, ticket } => {
            let mut p = project_row(app, project.as_str()).await?;
            refresh_git(app, cause, &mut p).await?;
            if let Some(parent) = &parent {
                let parent_row = session_row(app, parent).await?;
                if parent_row.project.as_str() != p.id.as_str() {
                    bail!("{} is in another project", parent_row.title);
                }
                if parent_row.archived {
                    bail!("{} is archived", parent_row.title);
                }
                let pid = p.id.0.clone();
                let rows = app.store.read(move |c| views::sessions::list(c, Some(&pid))).await?;
                crate::spawn::check_limits(&rows, parent, &app.config.spawn).map_err(anyhow::Error::msg)?;
            }
            if prompt.trim().is_empty() {
                bail!("the first message can't be empty");
            }
            let source = match (&from, workspace) {
                (None, WorkspaceMode::Shared) => bail!("sharing a worktree needs the session to share"),
                (None, _) => None,
                (Some(_), WorkspaceMode::Direct) => {
                    bail!("the project directory has no worktree of its own to share or branch from")
                }
                (Some(f), _) => Some(source_session(app, &p, f).await?),
            };
            let id = SessionId::generate();
            let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| title_from(&prompt));
            let in_use: Vec<String> = {
                let pid = p.id.0.clone();
                let rows = app.store.read(move |c| views::sessions::list(c, Some(&pid))).await?;
                rows.into_iter().filter(|s| !s.archived).map(|s| s.workspace.path).collect()
            };
            // (workspace, whether to seed it from `seed_from`)
            let (ws, seed_from) = match &source {
                Some(owner) if workspace == WorkspaceMode::Shared => {
                    (workspace::share(&owner.workspace, &owner.id), None)
                }
                Some(owner) => {
                    // Branch from a snapshot of the owner's working tree; the owner itself is never touched.
                    let snap = workspace::snapshot(&owner.workspace, &title, &id).await?;
                    match workspace::claim(
                        &app.config.worktrees_dir(),
                        &p,
                        &id,
                        &title,
                        workspace,
                        &in_use,
                        Some(&snap),
                    )
                    .await
                    {
                        Ok((mut ws, fresh)) => {
                            ws.from = Some(owner.id.clone());
                            ws.snapshot = Some(snap);
                            (ws, fresh.then(|| owner.workspace.path.clone()))
                        }
                        Err(e) => {
                            workspace::drop_snapshot(std::path::Path::new(&p.path), &snap).await;
                            return Err(e);
                        }
                    }
                }
                None => {
                    let (ws, fresh) =
                        workspace::claim(&app.config.worktrees_dir(), &p, &id, &title, workspace, &in_use, None)
                            .await?;
                    (ws, fresh.then(|| p.path.clone()))
                }
            };
            let prompt = match &source {
                Some(owner) if workspace == WorkspaceMode::Worktree => {
                    branch_prompt(owner.status == SessionStatus::Running, &prompt)
                }
                _ => prompt,
            };
            let ws_path = ws.path.clone();
            let s_stream = stream::session(&p.id, &id);
            let created = SessionCreated {
                id: id.clone(),
                project: p.id,
                title,
                agent: AgentKind::ClaudeCode,
                workspace: ws,
                model: model_name(model),
                effort,
                origin: None,
                started_at: None,
                parent,
                ticket: ticket.filter(|t| !t.trim().is_empty()),
            };
            app.store.append_one(event(&s_stream, &actor, cause, &created)).await?;
            let s = session_row(app, &id).await?;
            // Seeding can take a long time on a big repo. The session exists already, so answer now
            // and start the agent once the worktree is warm.
            let app = app.clone();
            tokio::spawn(async move {
                if let Some(src) = seed_from {
                    workspace::seed(std::path::Path::new(&src), std::path::Path::new(&ws_path)).await;
                }
                if let Err(e) = app.supervisor.send(&s, actor, cause, prompt, Vec::new(), None).await {
                    tracing::error!("starting session {}: {e:#}", s.id.as_str());
                }
            });
            Ok(json!({ "id": id, "stream": s_stream }))
        }
        Call::SessionSend { session, text, refs, images, settings } => {
            if text.trim().is_empty() && images.is_empty() {
                bail!("message is empty");
            }
            check_images(&images)?;
            let s = session_row(app, &session).await?;
            // Archiving released the worktree (its directory may be pooled for another session), and
            // un-archiving doesn't bring it back. Refuse before the message is logged.
            let id = s.id.as_str().to_owned();
            if app.store.read(move |c| views::sessions::worktree_removed(c, &id)).await? {
                bail!("its worktree was removed when it was archived; start a new session");
            }
            match &actor {
                Actor::Agent(from) => send_from_agent(app, from, &s, cause, text, refs).await?,
                _ => {
                    let settings = settings.map(|a| AgentSettings { model: model_name(a.model), ..a });
                    app.supervisor.send(&s, actor.clone(), cause, text, images, settings).await?
                }
            }
            Ok(Value::Null)
        }
        Call::SessionInterrupt { session } => {
            app.supervisor.interrupt(&session_row(app, &session).await?).await?;
            Ok(Value::Null)
        }
        Call::SessionAnswer { session, request_id, decision } => {
            app.supervisor.answer(&session_row(app, &session).await?, request_id, decision).await?;
            Ok(Value::Null)
        }
        Call::SessionRename { session, title } => {
            let title = title.trim().to_owned();
            if title.is_empty() {
                bail!("the title can't be empty");
            }
            if title.chars().count() > MAX_TITLE_CHARS {
                bail!("the title is longer than {MAX_TITLE_CHARS} characters");
            }
            let s = session_row(app, &session).await?;
            app.store.append_one(event(&s.stream, &actor, cause, &SessionRenamed { title })).await?;
            Ok(Value::Null)
        }
        Call::SessionStop { session } => {
            app.supervisor.stop(&session);
            Ok(Value::Null)
        }
        Call::SessionArchive { session } => {
            // Held from the readers check to the release, so two archives of one worktree can't both release it.
            let _archive = ARCHIVE_LOCK.lock().await;
            let s = session_row(app, &session).await?;
            app.supervisor.stop(&s.id);
            // Before the worktree goes: shells mustn't be left standing in a deleted directory.
            app.terminals.close_session(&s.id);
            app.store.append_one(event(&s.stream, &actor, cause, &SessionArchived {})).await?;
            let mut result = Archived { removed: false, kept: None };
            if !s.archived {
                let p = project_row(app, s.project.as_str()).await?;
                match s.workspace.mode {
                    WorkspaceMode::Worktree => match readers_of(app, &s).await?.first() {
                        // The worktree outlives its owner while someone reads it; the last reader to leave
                        // releases it (see the `Shared` arm).
                        Some(r) => result.kept = Some(format!("{} is reading this worktree", r.title)),
                        None => result = remove_worktree(app, &actor, cause, &p, &s).await?,
                    },
                    WorkspaceMode::Shared => {
                        // A reader never touches the worktree; the last one out releases an archived owner's.
                        let owner_id = s.workspace.from.clone().context("a shared workspace without its owner")?;
                        let owner = session_row(app, &owner_id).await?;
                        if owner.archived && readers_of(app, &owner).await?.is_empty() {
                            result = remove_worktree(app, &actor, cause, &p, &owner).await?;
                        }
                    }
                    WorkspaceMode::Direct => {}
                }
            }
            Ok(serde_json::to_value(result)?)
        }
        Call::SessionUnarchive { session } => {
            let s = session_row(app, &session).await?;
            if s.archived {
                app.store.append_one(event(&s.stream, &actor, cause, &SessionUnarchived {})).await?;
            }
            Ok(Value::Null)
        }
        Call::SessionChanges { session } => {
            let s = session_row(app, &session).await?;
            Ok(serde_json::to_value(workspace::changes(&s.workspace).await?)?)
        }
        Call::SessionMerge { session } => {
            let s = session_row(app, &session).await?;
            if s.archived {
                bail!("session is archived");
            }
            if s.status == SessionStatus::Running || s.status == SessionStatus::Waiting {
                bail!("wait for the agent to finish its turn before merging");
            }
            let p = project_row(app, s.project.as_str()).await?;
            let r = workspace::merge(&p, &s.workspace, &s.title).await?;
            if !r.merged {
                let list = r.conflicts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n");
                let text = format!(
                    "Merging `{}` into this branch hit conflicts, left in progress in the worktree:\n{list}\n\n\
                     Resolve them (keep both sides' intent), `git add` the files and run `git commit --no-edit`. \
                     Don't abort the merge.",
                    r.target
                );
                app.supervisor.send(&s, actor.clone(), cause, text, Vec::new(), None).await?;
            }
            Ok(serde_json::to_value(r)?)
        }
        Call::SessionExport { session, have } => {
            let s = session_row(app, &session).await?;
            if s.archived {
                bail!("session is archived");
            }
            Ok(serde_json::to_value(workspace::export(&s.workspace, &s.title, &session, &have).await?)?)
        }
        Call::SessionDiff { session, path } => {
            let s = session_row(app, &session).await?;
            Ok(json!({ "patch": workspace::diff(&s.workspace, &path).await? }))
        }
        Call::ProjectImport { project } => {
            let p = project_row(app, project.as_str()).await?;
            Ok(serde_json::to_value(crate::import::project(app, &p).await?)?)
        }
        Call::FsList { path, hidden } => Ok(serde_json::to_value(browse::list(path, hidden.unwrap_or(false)).await?)?),
        Call::FsSuggest {} => Ok(serde_json::to_value(browse::suggest().await?)?),
        Call::TicketUpdate { project, ticket, status, expect } => {
            ticket_update(app, &actor, &project, &ticket, &status, expect.as_deref()).await?;
            Ok(Value::Null)
        }
        Call::FileWrite { project, path, text, base } => {
            file_write(app, &actor, &project, &path, text, base.as_deref()).await?;
            Ok(Value::Null)
        }
        Call::FileRead { project, path, session } => {
            let root = read_root(app, &project, session.as_ref()).await?;
            Ok(serde_json::to_value(files::read_inside(std::path::Path::new(&root), &path).await?)?)
        }
        Call::FileList { project, session, all } => {
            let root = read_root(app, &project, session.as_ref()).await?;
            Ok(serde_json::to_value(files::list(std::path::Path::new(&root), all.unwrap_or(false)).await?)?)
        }
        Call::SearchQuery { q, project, limit } => {
            let limit = limit.unwrap_or(30).clamp(1, 100) as usize;
            let hits = app
                .store
                .read(move |c| views::search::query(c, &q, project.as_ref().map(|p| p.as_str()), limit))
                .await?;
            Ok(serde_json::to_value(hits)?)
        }
        Call::BoardUpdate { project, config } => {
            board_update(app, &actor, &project, &config).await?;
            Ok(Value::Null)
        }
        Call::TerminalOpen { project, session, cols, rows } => {
            let p = project_row(app, project.as_str()).await?;
            let cwd = match &session {
                None => p.path,
                Some(id) => {
                    let s = session_row(app, id).await?;
                    if s.project.as_str() != p.id.as_str() {
                        bail!("{} is in another project", s.title);
                    }
                    if s.archived {
                        bail!("{} is archived", s.title);
                    }
                    s.workspace.path
                }
            };
            Ok(json!({ "id": app.terminals.open(p.id, session, cwd, cols, rows)? }))
        }
        Call::TerminalClose { term } => {
            app.terminals.close(term)?;
            Ok(Value::Null)
        }
        Call::CommentAdd { project, path, text, quote, reply_to } => {
            let id = comment_add(app, &actor, cause, &project, path, text, quote, reply_to).await?;
            Ok(json!({ "id": id }))
        }
        Call::CommentResolve { project, id, resolved } => {
            let c = comment_row(app, &project, id).await?;
            let root = if c.id == c.thread { c } else { comment_row(app, &project, c.thread).await? };
            if root.resolved != resolved {
                let body = CommentResolved { id: root.id, reopened: !resolved };
                app.store.append_one(event(stream::project(&project), &actor, cause, &body)).await?;
            }
            Ok(Value::Null)
        }
        Call::CommentDelete { project, id } => {
            comment_row(app, &project, id).await?;
            app.store.append_one(event(stream::project(&project), &actor, cause, &CommentDeleted { id })).await?;
            Ok(Value::Null)
        }
    }
}

const MAX_COMMENT_CHARS: usize = 20_000;
const MAX_QUOTE_CHARS: usize = 4_000;

/// Checks a comment and logs it on the project's stream. Returns its id.
#[allow(clippy::too_many_arguments)]
async fn comment_add(
    app: &App,
    actor: &Actor,
    cause: Option<Seq>,
    project: &ProjectId,
    path: String,
    text: String,
    quote: Option<Quote>,
    reply_to: Option<Seq>,
) -> Result<Seq> {
    let p = project_row(app, project.as_str()).await?;
    let text = text.trim().to_owned();
    if text.is_empty() {
        bail!("the comment is empty");
    }
    if text.chars().count() > MAX_COMMENT_CHARS {
        bail!("a comment is at most {MAX_COMMENT_CHARS} characters");
    }
    let body = match reply_to {
        Some(to) => {
            let thread = comment_row(app, &p.id, to).await?;
            CommentAdded { path: thread.path, quote: None, text, reply_to: Some(thread.thread) }
        }
        None => {
            if !atelier_core::address::is_path(&path) {
                bail!("{path:?} isn't a path inside the project");
            }
            let quote = match quote {
                Some(q) if q.exact.trim().is_empty() => None,
                Some(q) if q.exact.chars().count() > MAX_QUOTE_CHARS => {
                    bail!("quote at most {MAX_QUOTE_CHARS} characters")
                }
                Some(q) => Some(Quote {
                    prefix: last_chars(&q.prefix, atelier_core::quote::CONTEXT),
                    suffix: q.suffix.chars().take(atelier_core::quote::CONTEXT).collect(),
                    hash: q.hash.chars().take(64).collect(),
                    exact: q.exact,
                }),
                None => None,
            };
            CommentAdded { path, quote, text, reply_to: None }
        }
    };
    Ok(app.store.append_one(event(stream::project(&p.id), actor, cause, &body)).await?.seq)
}

fn last_chars(s: &str, n: usize) -> String {
    let len = s.chars().count();
    s.chars().skip(len.saturating_sub(n)).collect()
}

async fn comment_row(app: &App, project: &ProjectId, id: Seq) -> Result<atelier_proto::CommentRow> {
    let row = app.store.read(move |c| views::comments::get(c, &id.to_string())).await?;
    row.filter(|r| r.project.as_str() == project.as_str()).with_context(|| format!("no comment #{id} in this project"))
}

/// The directory a `file.read`/`file.list` looks in: the project checkout, or the worktree of a session of it.
async fn read_root(app: &App, project: &ProjectId, session: Option<&SessionId>) -> Result<String> {
    let p = project_row(app, project.as_str()).await?;
    let Some(id) = session else { return Ok(p.path) };
    let s = session_row(app, id).await?;
    if s.project.as_str() != p.id.as_str() {
        bail!("{} is in another project", s.title);
    }
    Ok(s.workspace.path)
}

/// Sets a ticket's `status:` line, if the file still says `expect` (when given). The file is the truth: the
/// tickets view changes when the `file.changed` lands.
async fn ticket_update(
    app: &App,
    actor: &Actor,
    project: &ProjectId,
    ticket: &str,
    status: &str,
    expect: Option<&str>,
) -> Result<()> {
    let status = status.trim();
    if status.is_empty() {
        bail!("the status can't be empty");
    }
    // Anything that would break the one-line `status:` the parser reads back.
    if status.contains(['\n', '\r']) || status.starts_with(':') {
        bail!("{status:?} isn't a status");
    }
    let rel = format!(".atelier/tickets/{ticket}.md");
    let stem = views::tickets::ticket_stem(&rel).with_context(|| format!("no ticket {ticket}"))?;
    files::rewrite(app, project, &rel, actor.clone(), |text| {
        let text = text.with_context(|| format!("no ticket {stem}"))?;
        let current = views::tickets::parse_ticket(stem, text).status;
        if expect.is_some_and(|e| e.trim() != current) {
            bail!("{stem} is now *{current}* (changed elsewhere)");
        }
        views::tickets::set_status(text, status).map_err(anyhow::Error::msg)
    })
    .await?;
    Ok(())
}

/// Writes `path` (a mirrored file under `.atelier/`) if the disk still has the text hashing to `base`. Checking
/// the disk rather than the log catches an edit the watcher hasn't ingested yet.
async fn file_write(
    app: &App,
    actor: &Actor,
    project: &ProjectId,
    path: &str,
    text: String,
    base: Option<&str>,
) -> Result<()> {
    if !files::counts(path) || !path.starts_with(".atelier/") {
        bail!("{path} isn't a file Atelier keeps");
    }
    if text.len() as u64 > files::MAX_LEN {
        bail!("{path} would be over {} KB", files::MAX_LEN / 1024);
    }
    files::rewrite(app, project, path, actor.clone(), |current| {
        match (current, base) {
            (None, None) => {}
            (Some(_), None) => bail!("{path} already exists"),
            (None, Some(_)) => bail!("stale: gone"),
            (Some(cur), Some(b)) => {
                let now = format!("{:016x}", views::files::hash(cur));
                if now != b {
                    bail!("stale: {now}");
                }
            }
        }
        Ok(text)
    })
    .await?;
    Ok(())
}

/// Writes a project's board config, if it's valid as it stands (no fixes needed).
async fn board_update(app: &App, actor: &Actor, project: &ProjectId, config: &BoardConfig) -> Result<()> {
    let (_, problems) = board::effective(Some(&serde_json::to_string(config)?));
    if !problems.is_empty() {
        bail!("{}", problems.join("; "));
    }
    files::rewrite(app, project, board::PATH, actor.clone(), |existing| Ok(board::merged_text(existing, config)))
        .await?;
    Ok(())
}

/// The session a new session starts from: `from` itself, or the owner of the worktree when `from` is a reader.
pub(crate) async fn source_session(app: &App, p: &ProjectRow, from: &SessionId) -> Result<SessionRow> {
    let s = session_row(app, from).await?;
    if s.project.as_str() != p.id.as_str() {
        bail!("{} is in another project", s.title);
    }
    if s.archived {
        bail!("{} is archived", s.title);
    }
    let owner = if s.workspace.mode == WorkspaceMode::Shared {
        let owner_id = s.workspace.from.clone().context("a shared workspace without its owner")?;
        let owner = session_row(app, &owner_id).await?;
        if owner.archived {
            bail!("{} is archived, so its worktree is only kept for the sessions reading it", owner.title);
        }
        owner
    } else {
        s
    };
    if owner.workspace.mode != WorkspaceMode::Worktree {
        bail!(
            "{} works in the project directory, which has no worktree of its own to share or branch from",
            owner.title
        );
    }
    Ok(owner)
}

/// Live sessions reading `owner`'s worktree.
async fn readers_of(app: &App, owner: &SessionRow) -> Result<Vec<SessionRow>> {
    let (pid, oid) = (owner.project.as_str().to_owned(), owner.id.as_str().to_owned());
    let rows = app.store.read(move |c| views::sessions::list(c, Some(&pid))).await?;
    Ok(rows
        .into_iter()
        .filter(|r| {
            !r.archived
                && r.workspace.mode == WorkspaceMode::Shared
                && r.workspace.from.as_ref().is_some_and(|f| f.as_str() == oid)
        })
        .collect())
}

fn event<B: atelier_core::EventBody>(
    stream: impl Into<String>,
    actor: &Actor,
    cause: Option<Seq>,
    body: &B,
) -> NewEvent {
    let mut e = NewEvent::new(stream, actor.clone(), body);
    e.cause = cause;
    e
}

/// Deletes the worktree of `s` if nothing in it would be lost, and records the removal on `s`'s stream.
pub(crate) async fn remove_worktree(
    app: &App,
    actor: &Actor,
    cause: Option<Seq>,
    p: &ProjectRow,
    s: &SessionRow,
) -> Result<Archived> {
    // Re-checked under the archive lock: the worktree may already have gone with an earlier archive.
    let id = s.id.as_str().to_owned();
    if app.store.read(move |c| views::sessions::worktree_removed(c, &id)).await? {
        return Ok(Archived { removed: false, kept: None });
    }
    let kept = match workspace::unsafe_to_remove(p, &s.workspace).await {
        Ok(None) => match workspace::release(p, &s.workspace).await {
            Ok(pooled) => {
                let gone =
                    WorkspaceRemoved { path: s.workspace.path.clone(), branch: s.workspace.branch.clone(), pooled };
                app.store.append_one(event(&s.stream, actor, cause, &gone)).await?;
                return Ok(Archived { removed: true, kept: None });
            }
            Err(e) => format!("couldn't remove the worktree: {e}"),
        },
        Ok(Some(why)) => why,
        Err(e) => format!("couldn't inspect the worktree: {e}"),
    };
    Ok(Archived { removed: false, kept: Some(kept) })
}

/// Serializes session archives, so the last reader and the owner can't both release the same worktree.
pub(crate) static ARCHIVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Put in front of a branch's first message: the branch's base is a snapshot, so merging it back can conflict.
const BRANCH_NOTE: &str = "This session's branch starts at a snapshot of its source's working tree, not at a commit \
    the source made. If the source commits the same edits and this branch is merged back into it, the merge may \
    conflict; if it does, keep both sides' intent.";
/// Added when the source was mid-turn: some of its files may have been half-written.
const RUNNING_NOTE: &str = "The source was running when this snapshot was taken, so some of its files may have been \
    mid-edit.";

fn branch_prompt(source_running: bool, prompt: &str) -> String {
    let running = if source_running { format!("{RUNNING_NOTE}\n\n") } else { String::new() };
    format!("{running}{BRANCH_NOTE}\n\n{prompt}")
}

async fn project_add(
    app: &App,
    actor: &Actor,
    cause: Option<Seq>,
    path: String,
    name: Option<String>,
) -> Result<Value> {
    let path = browse::expand_home(&path);
    let path = tokio::fs::canonicalize(&path).await.with_context(|| format!("{} doesn't exist", path.display()))?;
    if !path.is_dir() {
        bail!("{} is not a directory", path.display());
    }
    let path_s = path.to_string_lossy().into_owned();
    let existing = {
        let p = path_s.clone();
        app.store.read(move |c| views::projects::find_by_path(c, &p)).await?
    };
    if let Some(p) = existing {
        return Ok(json!({ "id": p.id, "existing": true }));
    }
    let name = name
        .filter(|n| !n.trim().is_empty())
        .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| path_s.clone());
    let added = ProjectAdded {
        id: atelier_core::ProjectId::generate(),
        name,
        path: path_s,
        is_git: workspace::is_git(&path).await,
    };
    let id = added.id.clone();
    app.store.append_one(event(stream::GLOBAL, actor, cause, &added)).await?;
    Ok(json!({ "id": id }))
}

/// `is_git` is recorded when a project is added; re-check it so a repository fixed or created later is
/// noticed, and record the change so clients see it too.
pub(crate) async fn refresh_git(app: &App, cause: Option<Seq>, p: &mut ProjectRow) -> Result<()> {
    let is_git = workspace::is_git(std::path::Path::new(&p.path)).await;
    if is_git != p.is_git {
        let changed = ProjectGitChanged { id: p.id.clone(), is_git };
        app.store.append_one(event(stream::GLOBAL, &Actor::Atelier, cause, &changed)).await?;
        p.is_git = is_git;
    }
    Ok(())
}

pub(crate) async fn project_row(app: &App, id: &str) -> Result<ProjectRow> {
    let id = id.to_owned();
    app.store.read(move |c| views::projects::get(c, &id)).await?.context("no such project")
}

async fn session_row(app: &App, id: &SessionId) -> Result<SessionRow> {
    let id = id.clone();
    app.store.read(move |c| views::sessions::get(c, id.as_str())).await?.context("no such session")
}

/// A blank model name means the agent's default.
fn model_name(model: Option<String>) -> Option<String> {
    model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty())
}

/// First line of the prompt, cut at a word boundary near 60 chars.
pub(crate) fn title_from(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Untitled");
    if line.chars().count() <= 60 {
        return line.to_owned();
    }
    let cut: String = line.chars().take(60).collect();
    match cut.rfind(' ') {
        Some(i) if i > 30 => format!("{}…", &cut[..i]),
        _ => format!("{cut}…"),
    }
}

/// An agent's `session.send`: checked against the structural limits (DESIGN §11.3), then logged in the target's
/// stream as an `agent.message` and delivered as an envelope.
async fn send_from_agent(
    app: &App,
    from: &SessionId,
    to: &SessionRow,
    cause: Option<Seq>,
    text: String,
    refs: Vec<Seq>,
) -> Result<()> {
    crate::message::check_text(from, &to.id, &text).map_err(|e| anyhow!(e))?;
    let sender = session_row(app, from).await?;
    let id = from.as_str().to_owned();
    let last = app.store.read(move |c| views::sessions::last_input_hops(c, &id)).await?;
    let hops = crate::message::next_hops(last).map_err(|e| anyhow!(e))?;
    let project = project_row(app, to.project.as_str()).await?;
    let envelope = crate::message::envelope(from, &sender.title, &project.name, MessageMode::Tell, &text);
    let msg = AgentMessage {
        from: from.clone(),
        text: text.trim().to_owned(),
        mode: MessageMode::Tell,
        hops,
        refs,
        ask_id: None,
    };
    app.supervisor.send_from_agent(to, cause, msg, envelope).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title_from("\n  Fix the bug\nmore"), "Fix the bug");
        let long = "Rate limit login attempts per IP and per account, but never lock anyone out for good";
        let t = title_from(long);
        assert!(t.ends_with('…') && t.chars().count() <= 61, "{t}");
    }

    #[test]
    fn branch_prompt_adds_the_running_note_only_when_the_source_was_running() {
        let idle = branch_prompt(false, "try it");
        assert_eq!(idle, format!("{BRANCH_NOTE}\n\ntry it"));
        let running = branch_prompt(true, "try it");
        assert_eq!(running, format!("{RUNNING_NOTE}\n\n{BRANCH_NOTE}\n\ntry it"));
    }
}
