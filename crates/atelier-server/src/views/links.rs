//! `links`: the link and backlink index (DESIGN §2, mockup step 2). A link is an `at://` address written into
//! text ([`atelier_core::address`]); this folds every one it finds into a table, along with the links implied by
//! how sessions relate (who spawned whom, whose worktree, which ticket, who messaged whom), so any thing can
//! show what it points at and what points at it.
//!
//! Indexed text: every `.atelier/` file (`file.changed`; a new version replaces the file's links) and what was
//! said in sessions: the person's messages, messages from other sessions and the agent's prose; and comments on
//! files, which link from their file at `#comment-<id>` until they are deleted. Not indexed: tool calls and
//! results, thinking, files outside `.atelier/` (they aren't in the log).

use std::collections::HashSet;

use anyhow::Result;
use atelier_core::address::{self, Address, FileAt, find_all, session_item, ticket_item, ticket_of_path};
use atelier_core::domain::{
    AgentMessage, CommentAdded, CommentDeleted, FileChanged, SessionCreated, UserMessage, WorkspaceMode,
};
use atelier_core::{Event, EventBody, stream};
use atelier_proto::LinkRow;
use atelier_store::{Change, Projection};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::text::{self, Role};
use super::{frontmatter, parse};

pub const VIEW: &str = "links";

/// Rows one watch gets, newest first. A thing linked more often than this shows the most recent.
const MAX_ROWS: i64 = 500;
/// Links taken from one event; past this it is a list of addresses, not prose, and the rest are noise.
const MAX_PER_EVENT: usize = 200;
/// Longest `context`, in chars.
const MAX_CONTEXT: usize = 200;

pub struct Links;

/// A link about to be written.
struct New {
    src: String,
    src_url: String,
    rel: &'static str,
    dst: String,
    dst_url: String,
    context: String,
}

impl Projection for Links {
    fn name(&self) -> &'static str {
        "links"
    }
    fn version(&self) -> u32 {
        2
    }
    fn migrate(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS links (
                id      INTEGER PRIMARY KEY,
                project TEXT NOT NULL,
                src     TEXT NOT NULL,   -- item keys (address::Address::item)
                src_url TEXT NOT NULL,
                rel     TEXT NOT NULL,
                dst     TEXT NOT NULL,
                dst_url TEXT NOT NULL,
                context TEXT NOT NULL,
                seq     INTEGER NOT NULL,
                at      INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS links_by_src ON links(src, seq);
             CREATE INDEX IF NOT EXISTS links_by_dst ON links(dst, seq);
             CREATE INDEX IF NOT EXISTS links_by_seq ON links(seq);
             -- Every comment and its thread, so deleting a thread can find its replies' links (by their seq).
             CREATE TABLE IF NOT EXISTS link_comments (
                id     INTEGER PRIMARY KEY,
                thread INTEGER NOT NULL,
                path   TEXT NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS link_comments_by_thread ON link_comments(thread);",
        )
    }
    fn reset(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch("DROP TABLE IF EXISTS links; DROP TABLE IF EXISTS link_comments;")
    }

    fn apply(&mut self, db: &Connection, ev: &Event, out: &mut Vec<Change>) -> Result<()> {
        let kind = ev.kind.as_str();
        if kind == FileChanged::KIND {
            return file_changed(db, ev, out);
        }
        if kind == CommentAdded::KIND || kind == CommentDeleted::KIND {
            return comment(db, ev, out);
        }
        let relevant = kind == SessionCreated::KIND
            || kind == AgentMessage::KIND
            || ((kind == UserMessage::KIND || kind == "cc.assistant") && ev.body.get().contains(address::SCHEME));
        if !relevant {
            return Ok(());
        }
        let Some((project, session)) = stream::parse_session(&ev.stream) else { return Ok(()) };
        let (project, session) = (project.as_str(), session.as_str());
        let me = session_item(session);
        let me_url = Address::Session { id: session.into(), seq: None }.to_string();
        let mut new = Vec::new();

        if let Some(s) = (kind == SessionCreated::KIND).then(|| parse::<SessionCreated>(ev)).flatten() {
            let implied = |rel, dst: String, dst_url: String| New {
                src: me.clone(),
                src_url: me_url.clone(),
                rel,
                dst,
                dst_url,
                context: String::new(),
            };
            let to_session = |id: &str| (session_item(id), Address::Session { id: id.into(), seq: None }.to_string());
            if let Some(p) = &s.parent {
                let (d, u) = to_session(p.as_str());
                new.push(implied("spawned-by", d, u));
            }
            if let Some(from) = &s.workspace.from {
                let rel = if s.workspace.mode == WorkspaceMode::Shared { "shares" } else { "branched-from" };
                let (d, u) = to_session(from.as_str());
                new.push(implied(rel, d, u));
            }
            if let Some(t) = &s.ticket {
                new.push(implied("works-on", ticket_item(project, t), Address::Ticket { id: t.clone() }.to_string()));
            }
        } else {
            if let Some(m) = (kind == AgentMessage::KIND).then(|| parse::<AgentMessage>(ev)).flatten() {
                new.push(New {
                    src: session_item(m.from.as_str()),
                    src_url: Address::Session { id: m.from.0.clone(), seq: None }.to_string(),
                    rel: "messaged",
                    dst: me.clone(),
                    dst_url: Address::Session { id: session.into(), seq: Some(ev.seq) }.to_string(),
                    context: context(&m.text, 0),
                });
            }
            let here = Address::Session { id: session.into(), seq: Some(ev.seq) }.to_string();
            for d in text::docs(ev) {
                if matches!(d.role, Role::User | Role::Agent | Role::Message) {
                    mentions(&d.text, project, &me, &here, &mut new);
                }
            }
        }
        insert(db, ev, project, new, out)
    }
}

/// A new version of a file replaces every link it had.
fn file_changed(db: &Connection, ev: &Event, out: &mut Vec<Change>) -> Result<()> {
    let Some(project) = ev.stream.strip_prefix("p/").filter(|p| !p.contains('/')) else { return Ok(()) };
    let Some(f) = parse::<FileChanged>(ev) else { return Ok(()) };
    let file = Address::File { path: f.path.clone(), at: None };
    let me = file.item(project);
    let me_url = match ticket_of_path(&f.path) {
        Some(id) => Address::Ticket { id: id.into() }.to_string(),
        None => file.to_string(),
    };

    // Only the file's own links: its comments link from it too, at their own addresses.
    let old: Vec<(i64, String, String)> = db
        .prepare_cached("SELECT id, src, dst FROM links WHERE src = ?1 AND src_url = ?2")?
        .query_map([&me, &me_url], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if !old.is_empty() {
        db.prepare_cached("DELETE FROM links WHERE src = ?1 AND src_url = ?2")?.execute([&me, &me_url])?;
    }
    for (id, src, dst) in old {
        changed(out, id, src, dst);
    }

    let Some(text) = f.text else { return Ok(()) };
    let mut new = Vec::new();
    if ticket_of_path(&f.path).is_some() {
        let depends = frontmatter::parse(&text).fields.remove("depends").map(|v| v.into_list()).unwrap_or_default();
        for id in depends.into_iter().filter(|d| !d.is_empty()) {
            new.push(New {
                src: me.clone(),
                src_url: me_url.clone(),
                rel: "depends-on",
                dst: ticket_item(project, &id),
                dst_url: Address::Ticket { id }.to_string(),
                context: String::new(),
            });
        }
    }
    mentions(&text, project, &me, &me_url, &mut new);
    insert(db, ev, project, new, out)
}

/// A comment links from its file, at `#comment-<id>`; deleting it (or its thread) takes those links away.
fn comment(db: &Connection, ev: &Event, out: &mut Vec<Change>) -> Result<()> {
    let Some(project) = ev.stream.strip_prefix("p/").filter(|p| !p.contains('/')) else { return Ok(()) };
    if let Some(d) = parse::<CommentDeleted>(ev) {
        let ids: Vec<i64> = db
            .prepare_cached("SELECT id FROM link_comments WHERE id = ?1 OR thread = ?1")?
            .query_map([d.id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in ids {
            let old: Vec<(i64, String, String)> = db
                .prepare_cached("SELECT id, src, dst FROM links WHERE seq = ?1")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            db.prepare_cached("DELETE FROM links WHERE seq = ?1")?.execute([id])?;
            db.prepare_cached("DELETE FROM link_comments WHERE id = ?1")?.execute([id])?;
            for (id, src, dst) in old {
                changed(out, id, src, dst);
            }
        }
        return Ok(());
    }
    let Some(c) = parse::<CommentAdded>(ev) else { return Ok(()) };
    // A reply lives on its thread's file, whatever its own `path` says.
    let (thread, path) = match c.reply_to {
        Some(to) => {
            let known = db
                .prepare_cached("SELECT thread, path FROM link_comments WHERE id = ?1")?
                .query_row([to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .optional()?;
            // A reply to a deleted thread is dropped, as in the comments view.
            let Some(t) = known else { return Ok(()) };
            t
        }
        None => (ev.seq, c.path),
    };
    db.prepare_cached("INSERT OR IGNORE INTO link_comments (id, thread, path) VALUES (?1, ?2, ?3)")?
        .execute(params![ev.seq, thread, path])?;
    let file = Address::File { path, at: None };
    let me = file.item(project);
    let Address::File { path, .. } = file else { unreachable!() };
    let url = Address::File { path, at: Some(FileAt::Anchor(format!("comment-{}", ev.seq))) }.to_string();
    let mut new = Vec::new();
    mentions(&c.text, project, &me, &url, &mut new);
    insert(db, ev, project, new, out)
}

fn mentions(text: &str, project: &str, src: &str, src_url: &str, out: &mut Vec<New>) {
    if !text.contains(address::SCHEME) {
        return;
    }
    for f in find_all(text) {
        out.push(New {
            src: src.to_string(),
            src_url: src_url.to_string(),
            rel: "mentions",
            dst: f.address.item(project),
            dst_url: f.address.to_string(),
            context: context(text, f.start),
        });
    }
}

fn insert(db: &Connection, ev: &Event, project: &str, new: Vec<New>, out: &mut Vec<Change>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut stmt = db.prepare_cached(
        "INSERT INTO links (project, src, src_url, rel, dst, dst_url, context, seq, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for n in new {
        // A thing pointing at itself (a ticket naming its own address) is not a link anyone needs to see.
        if n.src == n.dst || !seen.insert((n.rel, n.dst_url.clone())) {
            continue;
        }
        if seen.len() > MAX_PER_EVENT {
            break;
        }
        stmt.execute(params![project, n.src, n.src_url, n.rel, n.dst, n.dst_url, n.context, ev.seq, ev.ts])?;
        changed(out, db.last_insert_rowid(), n.src, n.dst);
    }
    Ok(())
}

/// A link row is in two watches' scopes: its source's and its target's.
fn changed(out: &mut Vec<Change>, id: i64, src: String, dst: String) {
    out.push(Change::new(VIEW, id.to_string(), Some(src)));
    out.push(Change::new(VIEW, id.to_string(), Some(dst)));
}

/// The line of `text` around byte `at`, trimmed and cut to [`MAX_CONTEXT`] chars around that point.
fn context(text: &str, at: usize) -> String {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = &text[start..end];
    let lead = text[start..at].chars().count();
    let skip = lead.saturating_sub(MAX_CONTEXT / 3);
    let cut: String = line.chars().skip(skip).take(MAX_CONTEXT).collect();
    let more = line.chars().count() > skip + MAX_CONTEXT;
    let cut = cut.trim();
    format!("{}{cut}{}", if skip > 0 { "…" } else { "" }, if more { "…" } else { "" })
}

const SELECT: &str = "SELECT id, project, src, src_url, rel, dst, dst_url, context, seq, at FROM links";

fn row(r: &Row) -> rusqlite::Result<LinkRow> {
    Ok(LinkRow {
        key: r.get::<_, i64>(0)?.to_string(),
        project: r.get::<_, String>(1)?.as_str().into(),
        src: r.get(2)?,
        src_url: r.get(3)?,
        rel: r.get(4)?,
        dst: r.get(5)?,
        dst_url: r.get(6)?,
        context: r.get(7)?,
        seq: r.get(8)?,
        at: r.get(9)?,
    })
}

/// Links from and to `item`, newest first.
pub fn list(c: &Connection, item: &str) -> Result<Vec<LinkRow>> {
    Ok(c.prepare_cached(&format!(
        "SELECT * FROM (
            {SELECT} WHERE src = ?1 UNION {SELECT} WHERE dst = ?1
         ) ORDER BY seq DESC, id DESC LIMIT ?2"
    ))?
    .query_map(params![item, MAX_ROWS], row)?
    .collect::<rusqlite::Result<_>>()?)
}

pub fn get(c: &Connection, key: &str) -> Result<Option<LinkRow>> {
    let Ok(id) = key.parse::<i64>() else { return Ok(None) };
    Ok(c.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?.query_row([id], row).optional()?)
}

#[cfg(test)]
mod tests {
    use atelier_core::domain::{AgentKind, MessageMode, Workspace};
    use atelier_core::{Actor, NewEvent, ProjectId, SessionId};
    use atelier_store::Store;
    use serde_json::json;

    use super::*;

    const S1: &str = "01aa0000-0000-7000-8000-000000000001";
    const S2: &str = "01aa0000-0000-7000-8000-000000000002";

    fn file(path: &str, text: Option<&str>) -> NewEvent {
        NewEvent::new("p/P", Actor::Atelier, &FileChanged { path: path.into(), text: text.map(Into::into) })
    }

    fn in_session<B: EventBody + serde::Serialize>(id: &str, body: &B) -> NewEvent {
        NewEvent::new(stream::session(&ProjectId::from("P"), &SessionId::from(id)), Actor::User, body)
    }

    fn created(id: &str, parent: Option<&str>, from: Option<(&str, WorkspaceMode)>, ticket: Option<&str>) -> NewEvent {
        in_session(
            id,
            &SessionCreated {
                id: id.into(),
                project: "P".into(),
                title: "t".into(),
                agent: AgentKind::ClaudeCode,
                workspace: Workspace {
                    mode: from.map_or(WorkspaceMode::Worktree, |f| f.1),
                    path: "/w".into(),
                    branch: None,
                    base: None,
                    from: from.map(|f| f.0.into()),
                    snapshot: None,
                },
                model: None,
                effort: None,
                origin: None,
                started_at: None,
                parent: parent.map(Into::into),
                ticket: ticket.map(Into::into),
            },
        )
    }

    async fn store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Store::open(dir.path().join("t.db"), vec![Box::new(Links)]).unwrap(), dir)
    }

    /// `(src, rel, dst_url)` of the links from and to `item`, oldest first.
    async fn of(store: &Store, item: &str) -> Vec<(String, String, String)> {
        let item = item.to_string();
        let mut rows = store.read(move |c| list(c, &item)).await.unwrap();
        rows.reverse();
        rows.into_iter().map(|r| (r.src, r.rel, r.dst_url)).collect()
    }

    #[tokio::test]
    async fn file_links_are_replaced_by_each_version_and_gone_with_the_file() {
        let (store, _d) = store().await;
        let t = ".atelier/tickets/AT-2.md";
        store
            .append_one(file(
                t,
                Some("---\nid: AT-2\ndepends: [AT-1]\n---\nSee at://code/src/a.rs#L3-4 and at://ticket/AT-2, at://doc/x.md."),
            ))
            .await
            .unwrap();
        assert_eq!(
            of(&store, "p/P/ticket/AT-2").await,
            [
                ("p/P/ticket/AT-2".into(), "depends-on".into(), "at://ticket/AT-1".into()),
                ("p/P/ticket/AT-2".into(), "mentions".into(), "at://code/src/a.rs#L3-4".into()),
                ("p/P/ticket/AT-2".into(), "mentions".into(), "at://doc/x.md".into()),
            ]
        );
        let back = store.read(|c| list(c, "p/P/file/src/a.rs")).await.unwrap();
        assert_eq!(
            (back[0].src_url.as_str(), back[0].context.as_str()),
            ("at://ticket/AT-2", "See at://code/src/a.rs#L3-4 and at://ticket/AT-2, at://doc/x.md.")
        );

        // A new version: the old links go (each reported to both ends), the new ones come.
        let mut commits = store.subscribe();
        store.append_one(file(t, Some("Only at://doc/x.md now"))).await.unwrap();
        let commit = commits.recv().await.unwrap();
        let scopes: HashSet<_> = commit.changes.iter().filter_map(|c| c.scope.clone()).collect();
        assert!(scopes.contains("p/P/file/src/a.rs") && scopes.contains("p/P/ticket/AT-1"), "{scopes:?}");
        assert!(of(&store, "p/P/file/src/a.rs").await.is_empty());
        assert_eq!(of(&store, "p/P/file/x.md").await.len(), 1);

        store.append_one(file(t, None)).await.unwrap();
        assert!(of(&store, "p/P/ticket/AT-2").await.is_empty());
    }

    #[tokio::test]
    async fn session_links_from_messages_and_from_how_it_started() {
        let (store, _d) = store().await;
        store.append_one(created(S1, None, None, None)).await.unwrap();
        store.append_one(created(S2, Some(S1), Some((S1, WorkspaceMode::Shared)), Some("AT-7"))).await.unwrap();
        let said = store
            .append_one(in_session(
                S2,
                &UserMessage { text: "Look at at://doc/DESIGN.md#links".into(), images: vec![] },
            ))
            .await
            .unwrap();
        // The agent's prose counts; its tool calls don't.
        store
            .append_one(NewEvent::raw(
                stream::session(&"P".into(), &S2.into()),
                "cc.assistant",
                Actor::Atelier,
                serde_json::value::to_raw_value(&json!({"message": {"content": [
                    {"type": "text", "text": "Done, see at://ticket/AT-7."},
                    {"type": "tool_use", "name": "Read", "input": {"file_path": "at://doc/nope.md"}},
                ]}}))
                .unwrap(),
            ))
            .await
            .unwrap();
        store
            .append_one(in_session(
                S1,
                &AgentMessage {
                    from: S2.into(),
                    text: "fyi".into(),
                    mode: MessageMode::Tell,
                    hops: 1,
                    refs: vec![],
                    ask_id: None,
                },
            ))
            .await
            .unwrap();

        let s2 = format!("s/{S2}");
        let s1_url = format!("at://session/{S1}");
        assert_eq!(
            of(&store, &format!("s/{S1}")).await,
            [
                (s2.clone(), "spawned-by".into(), s1_url.clone()),
                (s2.clone(), "shares".into(), s1_url.clone()),
                (s2.clone(), "messaged".into(), format!("at://session/{S1}#5")),
            ]
        );
        let design = store.read(|c| list(c, "p/P/file/DESIGN.md")).await.unwrap();
        assert_eq!(design[0].src_url, format!("at://session/{S2}#{}", said.seq));
        assert_eq!(
            of(&store, "p/P/ticket/AT-7").await.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(),
            ["works-on", "mentions"]
        );
        assert!(of(&store, "p/P/file/nope.md").await.is_empty());
    }

    #[tokio::test]
    async fn comments_link_from_their_file_until_deleted() {
        use atelier_core::domain::{CommentAdded, CommentDeleted};
        let (store, _d) = store().await;
        let t = ".atelier/tickets/AT-2.md";
        store.append_one(file(t, Some("See at://doc/x.md"))).await.unwrap();
        let comment = |path: &str, text: &str, reply_to| {
            NewEvent::new(
                "p/P",
                Actor::User,
                &CommentAdded { path: path.into(), quote: None, text: text.into(), reply_to },
            )
        };
        let root = store.append_one(comment(t, &format!("Asked in at://session/{S1}#4"), None)).await.unwrap().seq;
        // A reply's links are on its thread's file, whatever path it names.
        let reply = store.append_one(comment("other.md", "and at://ticket/AT-9", Some(root))).await.unwrap().seq;
        let back = store.read(|c| list(c, &format!("s/{S1}"))).await.unwrap();
        assert_eq!(
            (back[0].src.as_str(), back[0].src_url.as_str(), back[0].context.as_str()),
            (
                "p/P/ticket/AT-2",
                format!("at://doc/.atelier/tickets/AT-2.md#comment-{root}").as_str(),
                back[0].context.as_str()
            )
        );
        assert_eq!(
            of(&store, "p/P/ticket/AT-9").await,
            [("p/P/ticket/AT-2".into(), "mentions".into(), "at://ticket/AT-9".into())]
        );
        assert_eq!(
            store.read(|c| list(c, "p/P/ticket/AT-9")).await.unwrap()[0].src_url,
            format!("at://doc/.atelier/tickets/AT-2.md#comment-{reply}")
        );

        // A new version of the file replaces its own links, not its comments'.
        store.append_one(file(t, Some("Nothing now"))).await.unwrap();
        assert!(of(&store, "p/P/file/x.md").await.is_empty());
        assert_eq!(of(&store, &format!("s/{S1}")).await.len(), 1);

        // Deleting the thread takes the reply's links too.
        store.append_one(NewEvent::new("p/P", Actor::User, &CommentDeleted { id: root })).await.unwrap();
        assert!(of(&store, &format!("s/{S1}")).await.is_empty());
        assert!(of(&store, "p/P/ticket/AT-9").await.is_empty());
    }

    #[test]
    fn context_is_the_line_cut_around_the_address() {
        assert_eq!(context("a\n  b at://x c  \nd", 6), "b at://x c");
        let long = format!("{} at://x {}", "w".repeat(300), "z".repeat(300));
        let c = context(&long, 301);
        assert!(c.starts_with('…') && c.ends_with('…') && c.contains("at://x"), "{c}");
        assert!(c.chars().count() <= MAX_CONTEXT + 2);
    }
}
