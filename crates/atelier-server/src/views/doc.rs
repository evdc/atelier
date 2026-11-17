//! `doc`: one mirrored `.atelier/` file's current text. No table of its own: the row is read from the
//! `file.changed` event at the `files` table's seq, so the text is stored once (in the log).

use anyhow::Result;
use atelier_core::domain::FileChanged;
use atelier_proto::{DocEntry, DocRow};
use rusqlite::{Connection, OptionalExtension};

pub const VIEW: &str = "doc";
pub const LIST: &str = "docs";

/// Whether a mirrored path is a document for the Docs list: Markdown under `.atelier/`, not a ticket (tickets
/// have their own board).
pub fn listed(path: &str) -> bool {
    path.starts_with(".atelier/") && path.ends_with(".md") && !path.starts_with(".atelier/tickets/")
}

pub fn list(c: &Connection, project: &str) -> Result<Vec<DocEntry>> {
    let mut q = c.prepare_cached("SELECT path, len FROM files WHERE project = ?1 ORDER BY path")?;
    let rows = q.query_map([project], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (path, len) = r?;
        if listed(&path) {
            out.push(DocEntry { key: format!("{project}/{path}"), project: project.into(), path, len });
        }
    }
    Ok(out)
}

pub fn entry(c: &Connection, key: &str) -> Result<Option<DocEntry>> {
    let Some((project, path)) = key.split_once('/').filter(|(_, p)| listed(p)) else { return Ok(None) };
    let len = c
        .query_row("SELECT len FROM files WHERE project = ?1 AND path = ?2", [project, path], |r| r.get(0))
        .optional()?;
    Ok(len.map(|len| DocEntry { key: key.to_owned(), project: project.into(), path: path.to_owned(), len }))
}

/// The row for `key` (`<project>/<path>`), or `None` if the log has no such file (→ the watch removes it).
pub fn get(c: &Connection, key: &str) -> Result<Option<DocRow>> {
    let Some((project, path)) = key.split_once('/') else { return Ok(None) };
    let found: Option<(i64, i64, String, i64, String)> = c
        .query_row(
            "SELECT f.hash, f.seq, e.actor, e.ts, e.body FROM files f JOIN events e ON e.seq = f.seq
             WHERE f.project = ?1 AND f.path = ?2",
            [project, path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((hash, seq, actor, at, body)) = found else { return Ok(None) };
    let Some(text) = serde_json::from_str::<FileChanged>(&body)?.text else { return Ok(None) };
    Ok(Some(DocRow {
        key: key.to_owned(),
        project: project.into(),
        path: path.to_owned(),
        text,
        hash: format!("{:016x}", hash as u64),
        seq,
        actor,
        at,
    }))
}
