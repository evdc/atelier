//! `doc`: one mirrored `.atelier/` file's current text. No table of its own: the row is read from the
//! `file.changed` event at the `files` table's seq, so the text is stored once (in the log).

use anyhow::Result;
use atelier_core::domain::FileChanged;
use atelier_proto::DocRow;
use rusqlite::{Connection, OptionalExtension};

pub const VIEW: &str = "doc";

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
