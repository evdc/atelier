//! `comments`: comments on files (`comment.*` on a project's stream), scoped by `<project>/<path>`. Where a
//! comment's quote is in the file now is the reader's business ([`atelier_core::quote`]); this only keeps them.

use anyhow::Result;
use atelier_core::domain::{CommentAdded, CommentDeleted, CommentResolved, Quote};
use atelier_core::{Event, Seq};
use atelier_proto::CommentRow;
use atelier_store::{Change, Projection};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::parse;

pub const VIEW: &str = "comments";

pub struct Comments;

impl Projection for Comments {
    fn name(&self) -> &'static str {
        "comments"
    }
    fn version(&self) -> u32 {
        1
    }
    fn migrate(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS comments (
                id          INTEGER PRIMARY KEY,   -- the comment.added seq
                project     TEXT NOT NULL,
                path        TEXT NOT NULL,
                thread      INTEGER NOT NULL,
                actor       TEXT NOT NULL,
                text        TEXT NOT NULL,
                quote       TEXT,                  -- JSON
                resolved    INTEGER NOT NULL DEFAULT 0,
                resolved_by TEXT,
                at          INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS comments_by_file ON comments(project, path, id);
             CREATE INDEX IF NOT EXISTS comments_by_thread ON comments(thread);",
        )
    }
    fn reset(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch("DROP TABLE IF EXISTS comments;")
    }

    fn apply(&mut self, db: &Connection, ev: &Event, out: &mut Vec<Change>) -> Result<()> {
        if !ev.kind.starts_with("comment.") {
            return Ok(());
        }
        let Some(project) = ev.stream.strip_prefix("p/").filter(|p| !p.contains('/')) else { return Ok(()) };
        if let Some(c) = parse::<CommentAdded>(ev) {
            // A reply joins its thread's file; a reply to a thread that is gone (deleted meanwhile) is dropped.
            let (path, thread) = match c.reply_to {
                Some(to) => match file_of(db, project, to)? {
                    Some((path, thread)) => (path, thread),
                    None => return Ok(()),
                },
                None => (c.path, ev.seq),
            };
            let quote =
                if c.reply_to.is_none() { c.quote.as_ref().map(serde_json::to_string).transpose()? } else { None };
            db.prepare_cached(
                "INSERT INTO comments (id, project, path, thread, actor, text, quote, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![ev.seq, project, path, thread, ev.actor, c.text, quote, ev.ts])?;
            changed(out, project, &path, ev.seq);
        } else if let Some(r) = parse::<CommentResolved>(ev) {
            let Some((path, thread)) = file_of(db, project, r.id)? else { return Ok(()) };
            let by = (!r.reopened).then(|| ev.actor.clone());
            db.prepare_cached("UPDATE comments SET resolved = ?2, resolved_by = ?3 WHERE id = ?1")?
                .execute(params![thread, !r.reopened, by])?;
            changed(out, project, &path, thread);
        } else if let Some(d) = parse::<CommentDeleted>(ev) {
            let Some((path, _)) = file_of(db, project, d.id)? else { return Ok(()) };
            let gone: Vec<Seq> = db
                .prepare_cached("SELECT id FROM comments WHERE id = ?1 OR thread = ?1")?
                .query_map([d.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            db.prepare_cached("DELETE FROM comments WHERE id = ?1 OR thread = ?1")?.execute([d.id])?;
            for id in gone {
                changed(out, project, &path, id);
            }
        }
        Ok(())
    }
}

fn changed(out: &mut Vec<Change>, project: &str, path: &str, id: Seq) {
    out.push(Change::new(VIEW, id.to_string(), Some(format!("{project}/{path}"))));
}

/// The file and thread of comment `id` in `project`.
fn file_of(db: &Connection, project: &str, id: Seq) -> Result<Option<(String, Seq)>> {
    Ok(db
        .prepare_cached("SELECT path, thread FROM comments WHERE id = ?1 AND project = ?2")?
        .query_row(params![id, project], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

const SELECT: &str = "SELECT id, project, path, thread, actor, text, quote, resolved, resolved_by, at FROM comments";

fn row(r: &Row) -> rusqlite::Result<CommentRow> {
    let id: Seq = r.get(0)?;
    let quote: Option<String> = r.get(6)?;
    Ok(CommentRow {
        key: id.to_string(),
        id,
        project: r.get::<_, String>(1)?.as_str().into(),
        path: r.get(2)?,
        thread: r.get(3)?,
        actor: r.get(4)?,
        text: r.get(5)?,
        quote: quote.and_then(|q| serde_json::from_str::<Quote>(&q).ok()),
        resolved: r.get(7)?,
        resolved_by: r.get(8)?,
        at: r.get(9)?,
    })
}

/// Every comment on a file, oldest first. `key` is `<project>/<path>`.
pub fn list(c: &Connection, key: &str) -> Result<Vec<CommentRow>> {
    let Some((project, path)) = key.split_once('/') else { return Ok(Vec::new()) };
    Ok(c.prepare_cached(&format!("{SELECT} WHERE project = ?1 AND path = ?2 ORDER BY id"))?
        .query_map([project, path], row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn get(c: &Connection, key: &str) -> Result<Option<CommentRow>> {
    let Ok(id) = key.parse::<Seq>() else { return Ok(None) };
    Ok(c.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?.query_row([id], row).optional()?)
}

/// Files of `project` with comments: `(path, open threads, resolved threads)`, by path.
pub fn files(c: &Connection, project: &str) -> Result<Vec<(String, u32, u32)>> {
    Ok(c.prepare_cached(
        "SELECT path, SUM(resolved = 0), SUM(resolved = 1) FROM comments
         WHERE project = ?1 AND id = thread GROUP BY path ORDER BY path",
    )?
    .query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
    .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use atelier_core::{Actor, NewEvent, SessionId};
    use atelier_store::Store;

    use super::*;

    fn add(path: &str, text: &str, reply_to: Option<Seq>) -> NewEvent {
        let quote = Quote { exact: "x".into(), prefix: String::new(), suffix: String::new(), hash: "h".into() };
        let body = CommentAdded { path: path.into(), quote: Some(quote), text: text.into(), reply_to };
        NewEvent::new("p/P", Actor::User, &body)
    }

    async fn texts(store: &Store, key: &'static str) -> Vec<(Seq, String, bool)> {
        let rows = store.read(move |c| list(c, key)).await.unwrap();
        rows.into_iter().map(|r| (r.thread, r.text, r.resolved)).collect()
    }

    #[tokio::test]
    async fn threads_resolve_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("t.db"), vec![Box::new(Comments)]).unwrap();
        let a = store.append_one(add("a.md", "first", None)).await.unwrap().seq;
        // A reply goes on its thread's file and carries no quote of its own.
        let agent = Actor::Agent(SessionId::from("s1"));
        let reply = CommentAdded { path: "elsewhere.md".into(), quote: None, text: "reply".into(), reply_to: Some(a) };
        store.append_one(NewEvent::new("p/P", agent, &reply)).await.unwrap();
        let b = store.append_one(add("a.md", "second", None)).await.unwrap().seq;
        store.append_one(add("b.md", "other file", None)).await.unwrap();
        assert_eq!(
            texts(&store, "P/a.md").await,
            [(a, "first".into(), false), (a, "reply".into(), false), (b, "second".into(), false)]
        );

        store.append_one(NewEvent::new("p/P", Actor::User, &CommentResolved { id: a, reopened: false })).await.unwrap();
        let rows = store.read(|c| list(c, "P/a.md")).await.unwrap();
        assert!(rows[0].resolved && rows[0].resolved_by.as_deref() == Some("user"));
        assert_eq!(store.read(|c| files(c, "P")).await.unwrap(), [("a.md".into(), 1, 1), ("b.md".into(), 1, 0)]);

        // Deleting the first comment takes the thread; each row is reported so watches drop it.
        let mut commits = store.subscribe();
        store.append_one(NewEvent::new("p/P", Actor::User, &CommentDeleted { id: a })).await.unwrap();
        let commit = commits.recv().await.unwrap();
        assert_eq!(commit.changes.len(), 2);
        assert_eq!(texts(&store, "P/a.md").await, [(b, "second".into(), false)]);
        // A late reply to the deleted thread goes nowhere.
        store.append_one(add("a.md", "late", Some(a))).await.unwrap();
        assert_eq!(texts(&store, "P/a.md").await.len(), 1);
    }
}
