//! Full-text search over what was said in sessions: an FTS5 index with one document per event.
//!
//! Indexed: titles, the person's messages, the agent's text and a one-line digest of each tool call it made.
//! Not indexed: tool results, thinking, and sub-agent chatter. Tool results are most of the log and mostly
//! noise for "which session was it"; the tool-call digests keep "the one that touched `writer.rs`" findable.

use std::collections::HashMap;

use anyhow::Result;
use atelier_core::domain::{SessionCreated, SessionRenamed, UserMessage};
use atelier_core::{Event, EventBody, stream};
use atelier_proto::SearchHit;
use atelier_store::{Change, Projection};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::Value;

use super::{parse, parse_raw};

/// Longest text indexed per event, in bytes.
const MAX_DOC: usize = 32 * 1024;
/// Longest tool-call digest, in chars.
const MAX_TOOL_LINE: usize = 200;
/// Documents considered per query before grouping them into sessions.
const TOP_DOCS: usize = 200;

pub struct Search;

impl Projection for Search {
    fn name(&self) -> &'static str {
        "search"
    }
    fn version(&self) -> u32 {
        1
    }
    fn migrate(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS search_fts USING fts5(
                title, body,
                session UNINDEXED, project UNINDEXED, role UNINDEXED,   -- role: title | user | agent | tool
                tokenize = 'porter unicode61 remove_diacritics 2',
                prefix = '2 3'
             );
             -- rowid = seq of the source event. The one title document per session is tracked here so a rename
             -- can delete it by rowid (FTS5 can't filter UNINDEXED columns without a full scan).
             CREATE TABLE IF NOT EXISTS search_titles (session TEXT PRIMARY KEY, rowid INTEGER NOT NULL) STRICT;",
        )
    }
    fn reset(&self, db: &Connection) -> rusqlite::Result<()> {
        db.execute_batch("DROP TABLE IF EXISTS search_fts; DROP TABLE IF EXISTS search_titles;")
    }

    // Search is not a watched view, so this reports no changes.
    fn apply(&mut self, db: &Connection, ev: &Event, _out: &mut Vec<Change>) -> Result<()> {
        let kind = ev.kind.as_str();
        if !(kind == "cc.assistant"
            || kind == "cc.user"
            || kind == UserMessage::KIND
            || kind == SessionCreated::KIND
            || kind == SessionRenamed::KIND)
        {
            return Ok(());
        }
        let Some((project, session)) = stream::parse_session(&ev.stream) else {
            return Ok(());
        };

        let (role, text) = match kind {
            "cc.assistant" => match parse_raw::<CcMessage>(ev).and_then(assistant_doc) {
                Some(doc) => doc,
                None => return Ok(()),
            },
            "cc.user" => match parse_raw::<CcMessage>(ev).and_then(typed_doc) {
                Some(text) => ("user", text),
                None => return Ok(()),
            },
            k if k == UserMessage::KIND => match parse::<UserMessage>(ev) {
                Some(m) => ("user", m.text),
                None => return Ok(()),
            },
            _ => {
                let title = match parse::<SessionCreated>(ev).map(|s| s.title) {
                    Some(t) => t,
                    None => match parse::<SessionRenamed>(ev) {
                        Some(r) => r.title,
                        None => return Ok(()),
                    },
                };
                let old: Option<i64> = db
                    .prepare_cached("SELECT rowid FROM search_titles WHERE session = ?1")?
                    .query_row([session.as_str()], |r| r.get(0))
                    .optional()?;
                if let Some(old) = old {
                    db.prepare_cached("DELETE FROM search_fts WHERE rowid = ?1")?.execute([old])?;
                }
                db.prepare_cached("INSERT OR REPLACE INTO search_titles (session, rowid) VALUES (?1, ?2)")?
                    .execute(params![session.as_str(), ev.seq])?;
                ("title", title)
            }
        };

        let text = cap(text.trim());
        if text.is_empty() {
            return Ok(());
        }
        let (title, body) = if role == "title" { (text, "") } else { ("", text) };
        db.prepare_cached(
            "INSERT INTO search_fts (rowid, title, body, session, project, role) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![ev.seq, title, body, session.as_str(), project.as_str(), role])?;
        Ok(())
    }
}

/// The fields of a `cc.assistant` / `cc.user` body search reads.
#[derive(Deserialize)]
struct CcMessage {
    #[serde(default)]
    message: Option<CcInner>,
    #[serde(default)]
    parent_tool_use_id: Option<String>,
    #[serde(default, rename = "isMeta")]
    is_meta: bool,
    #[serde(default, rename = "isCompactSummary")]
    is_compact_summary: bool,
}

#[derive(Deserialize)]
struct CcInner {
    #[serde(default)]
    content: Content,
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum Content {
    Text(String),
    Blocks(Vec<Block>),
    #[default]
    #[serde(skip)]
    None,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<Value>,
}

/// The agent's words and its tool calls (one digest line each). The role is `agent` when it said anything,
/// else `tool`. Sub-agent messages are left out.
fn assistant_doc(m: CcMessage) -> Option<(&'static str, String)> {
    if m.parent_tool_use_id.is_some() {
        return None;
    }
    let Content::Blocks(blocks) = m.message?.content else { return None };
    let mut said = String::new();
    let mut tools = String::new();
    for b in &blocks {
        match b.kind.as_str() {
            "text" => push_para(&mut said, b.text.as_deref().unwrap_or("").trim(), "\n\n"),
            "tool_use" => push_para(&mut tools, &tool_line(b), "\n"),
            _ => {}
        }
    }
    let role = if said.is_empty() { "tool" } else { "agent" };
    push_para(&mut said, &tools, "\n\n");
    Some((role, said))
}

fn push_para(out: &mut String, s: &str, sep: &str) {
    if s.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str(sep);
    }
    out.push_str(s);
}

/// `Edit crates/atelier-store/src/writer.rs`: the tool and the first argument that says what it was about.
fn tool_line(b: &Block) -> String {
    let name = b.name.as_deref().unwrap_or("tool");
    let arg = b.input.as_ref().and_then(|i| {
        ["file_path", "path", "command", "pattern", "url", "description"]
            .iter()
            .find_map(|k| i.get(k)?.as_str().filter(|s| !s.trim().is_empty()))
    });
    let line = match arg {
        Some(a) => format!("{name} {}", a.trim()),
        None => name.to_string(),
    };
    match line.char_indices().nth(MAX_TOOL_LINE) {
        Some((i, _)) => line[..i].to_string(),
        None => line,
    }
}

/// What a person typed, from a `cc.user` entry. Live sessions log typing as `user.message` and their `cc.user`
/// entries carry only tool results; imported history has nothing else. Claude Code's own injections (meta
/// entries, compaction summaries, slash-command echoes, `<tag>` envelopes, interruption notes) are skipped.
fn typed_doc(m: CcMessage) -> Option<String> {
    if m.parent_tool_use_id.is_some() || m.is_meta || m.is_compact_summary {
        return None;
    }
    let mut out = String::new();
    match m.message?.content {
        Content::Text(t) => push_para(&mut out, typed(&t), ""),
        Content::Blocks(blocks) => {
            for b in blocks.iter().filter(|b| b.kind == "text") {
                push_para(&mut out, typed(b.text.as_deref().unwrap_or("")), "\n\n");
            }
        }
        Content::None => {}
    }
    Some(out)
}

/// `s` trimmed, or "" if Claude Code wrote it rather than the person.
fn typed(s: &str) -> &str {
    let s = s.trim();
    let injected = s.starts_with('<') || s.starts_with("[Image") || s.starts_with("[Request interrupted");
    if injected { "" } else { s }
}

fn cap(s: &str) -> &str {
    &s[..s.floor_char_boundary(MAX_DOC)]
}

/// Sessions matching `input`, best first. See [`fts_query`] for how input is read.
pub fn query(c: &Connection, input: &str, project: Option<&str>, limit: usize) -> Result<Vec<SearchHit>> {
    let Some(q) = fts_query(input) else { return Ok(Vec::new()) };
    // bm25 is lower-is-better; a title hit counts four times a body hit.
    let mut stmt = c.prepare_cached(
        "SELECT rowid, session, project, role, bm25(search_fts, 4.0, 1.0) AS score,
                snippet(search_fts, -1, char(2), char(3), '…', 12)
         FROM search_fts
         WHERE search_fts MATCH ?1 AND (?2 IS NULL OR project = ?2)
         ORDER BY score
         LIMIT ?3",
    )?;
    let docs = stmt.query_map(params![q, project, TOP_DOCS as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, f64>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;

    // Group by session in rank order: the first document seen is the session's best.
    let mut hits: Vec<SearchHit> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for doc in docs {
        let (seq, session, project, role, score, snippet) = doc?;
        if let Some(&i) = at.get(&session) {
            hits[i].hits += 1;
            continue;
        }
        at.insert(session.clone(), hits.len());
        hits.push(SearchHit {
            session: session.as_str().into(),
            project: project.as_str().into(),
            title: String::new(),
            archived: false,
            updated_at: 0,
            seq,
            role,
            snippet,
            hits: 1,
            score: -score,
        });
    }

    let mut row = c.prepare_cached("SELECT title, archived, updated_at FROM sessions WHERE id = ?1")?;
    let mut out = Vec::with_capacity(limit.min(hits.len()));
    for mut h in hits {
        if out.len() == limit {
            break;
        }
        let Some((title, archived, updated_at)) =
            row.query_row([h.session.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?
        else {
            continue; // the session is gone
        };
        (h.title, h.archived, h.updated_at) = (title, archived, updated_at);
        out.push(h);
    }
    Ok(out)
}

/// A safe FTS5 query from what a person typed: every word must appear, the last one may be unfinished (if it
/// has two characters or more: a one-letter prefix matches most of the index and is slow to rank).
/// Each word is quoted, so FTS syntax (`OR`, `NEAR(`, `-`, `col:`) is just text; `"` and `*` are dropped.
/// `None` when nothing searchable is left.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|w| w.chars().filter(|c| !matches!(c, '"' | '*')).collect::<String>())
        // Punctuation alone tokenizes to nothing, and an empty phrase matches nothing.
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect();
    let last = terms.len().checked_sub(1)?;
    let q = terms
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let prefix = i == last && t.chars().filter(|c| c.is_alphanumeric()).nth(1).is_some();
            format!("\"{}\"{}", t.replace('"', "\"\""), if prefix { "*" } else { "" })
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    Some(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use atelier_core::domain::*;
    use serde_json::json;
    use serde_json::value::RawValue;

    struct Db {
        c: Connection,
        seq: i64,
    }

    impl Db {
        fn new() -> Self {
            let c = Connection::open_in_memory().unwrap();
            super::super::sessions::Sessions.migrate(&c).unwrap();
            Search.migrate(&c).unwrap();
            Self { c, seq: 0 }
        }
        fn push(&mut self, stream: &str, kind: &str, body: Value) -> i64 {
            self.seq += 1;
            let ev = Event {
                seq: self.seq,
                stream: stream.into(),
                ts: self.seq,
                kind: kind.into(),
                actor: "user".into(),
                cause: None,
                body: RawValue::from_string(body.to_string()).unwrap(),
            };
            let mut out = Vec::new();
            super::super::sessions::Sessions.apply(&self.c, &ev, &mut out).unwrap();
            Search.apply(&self.c, &ev, &mut out).unwrap();
            assert!(out.iter().all(|c| c.view != "search"));
            self.seq
        }
        fn session(&mut self, project: &str, id: &str, title: &str) -> String {
            let stream = format!("p/{project}/s/{id}");
            let created = SessionCreated {
                id: id.into(),
                project: project.into(),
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
                ticket: None,
            };
            self.push(&stream, SessionCreated::KIND, serde_json::to_value(created).unwrap());
            stream
        }
        fn find(&self, q: &str) -> Vec<String> {
            self.find_in(q, None)
        }
        fn find_in(&self, q: &str, project: Option<&str>) -> Vec<String> {
            query(&self.c, q, project, 30).unwrap().into_iter().map(|h| h.session.0).collect()
        }
    }

    fn assistant(content: Value) -> Value {
        json!({ "type": "assistant", "message": { "id": "m", "content": content }, "parent_tool_use_id": null })
    }

    #[test]
    fn finds_what_was_said_and_done_but_not_tool_output_or_thinking() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "untitled");
        db.push(&s, "user.message", json!({ "text": "the checkpoint stalls under load" }));
        db.push(
            &s,
            "cc.assistant",
            assistant(json!([{ "type": "text", "text": "Found it: the WAL never truncates." }])),
        );
        db.push(&s, "cc.assistant", assistant(json!([{ "type": "thinking", "thinking": "hmm, zeppelin" }])));
        db.push(
            &s,
            "cc.assistant",
            assistant(json!([{ "type": "tool_use", "id": "t1", "name": "Edit",
                               "input": { "file_path": "crates/atelier-store/src/writer.rs", "old_string": "giraffe" } }])),
        );
        db.push(
            &s,
            "cc.user",
            json!({ "type": "user", "message": { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "walrus output" }] } }),
        );
        // A sub-agent's words stay out.
        db.push(
            &s,
            "cc.assistant",
            json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "ocelot" }] },
                    "parent_tool_use_id": "t1" }),
        );

        assert_eq!(db.find("checkpoint stalls"), ["s1"]);
        assert_eq!(db.find("wal truncate"), ["s1"]); // porter: truncates ~ truncate
        assert_eq!(db.find("writer.rs"), ["s1"]);
        assert_eq!(db.find("Edit writer"), ["s1"]);
        for absent in ["walrus", "zeppelin", "giraffe", "ocelot"] {
            assert!(db.find(absent).is_empty(), "{absent} should not be indexed");
        }

        let hit = &query(&db.c, "truncates", None, 30).unwrap()[0];
        assert_eq!((hit.role.as_str(), hit.seq, hit.title.as_str()), ("agent", 3, "untitled"));
        assert!(hit.snippet.contains("\u{2}truncates\u{3}"), "{}", hit.snippet);
        assert_eq!(query(&db.c, "writer", None, 30).unwrap()[0].role, "tool");
    }

    #[test]
    fn imported_typing_is_found_but_claude_codes_injections_are_not() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "t");
        let user = |content: Value, extra: Value| {
            let mut v = json!({ "type": "user", "message": { "role": "user", "content": content } });
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        db.push(&s, "cc.user", user(json!("please fix the flamingo"), json!({})));
        db.push(&s, "cc.user", user(json!([{ "type": "text", "text": "and the pelican" }]), json!({})));
        db.push(&s, "cc.user", user(json!("skill text about herons"), json!({ "isMeta": true })));
        db.push(&s, "cc.user", user(json!("summary of storks"), json!({ "isCompactSummary": true })));
        db.push(&s, "cc.user", user(json!("<command-name>/cranes</command-name>"), json!({})));
        let image_note = json!([{ "type": "text", "text": "[Image: original 2880x1800, egrets]" },
                                { "type": "text", "text": "what is the ibis doing here" }]);
        db.push(&s, "cc.user", user(image_note, json!({})));
        assert_eq!(db.find("flamingo"), ["s1"]);
        assert_eq!(db.find("pelican"), ["s1"]);
        assert_eq!(db.find("ibis"), ["s1"]);
        for absent in ["herons", "storks", "cranes", "egrets"] {
            assert!(db.find(absent).is_empty(), "{absent} should not be indexed");
        }
    }

    #[test]
    fn a_rename_replaces_the_title() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "Untitled draft");
        assert_eq!(db.find("draft"), ["s1"]);
        db.push(&s, "session.renamed", json!({ "title": "Fix the WAL checkpoint" }));
        assert!(db.find("draft").is_empty());
        let hits = query(&db.c, "checkpoint", None, 30).unwrap();
        assert_eq!((hits[0].role.as_str(), hits[0].title.as_str()), ("title", "Fix the WAL checkpoint"));
        db.push(&s, "session.renamed", json!({ "title": "Second name" }));
        assert!(db.find("checkpoint").is_empty());
        assert_eq!(db.find("second"), ["s1"]);
    }

    #[test]
    fn the_last_word_is_a_prefix() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "t");
        db.push(&s, "user.message", json!({ "text": "checkpointing the database" }));
        assert_eq!(db.find("check"), ["s1"]);
        assert_eq!(db.find("datab"), ["s1"]);
        assert!(db.find("check database").is_empty(), "only the last word is a prefix");
        assert_eq!(db.find("database check"), ["s1"]);
    }

    #[test]
    fn title_hits_outrank_body_hits_and_hits_are_counted() {
        let mut db = Db::new();
        let a = db.session("p1", "body", "something else");
        db.push(&a, "user.message", json!({ "text": "tune the scheduler, it is slow" }));
        db.push(&a, "user.message", json!({ "text": "the scheduler again" }));
        db.session("p1", "title", "Scheduler");
        let hits = query(&db.c, "scheduler", None, 30).unwrap();
        assert_eq!(hits.iter().map(|h| h.session.as_str()).collect::<Vec<_>>(), ["title", "body"]);
        assert_eq!(hits[1].hits, 2);
        assert!(hits[0].score > hits[1].score);
        assert_eq!(query(&db.c, "scheduler", None, 1).unwrap().len(), 1);
    }

    #[test]
    fn scoped_to_a_project() {
        let mut db = Db::new();
        db.session("p1", "s1", "lighthouse one");
        db.session("p2", "s2", "lighthouse two");
        let mut all = db.find("lighthouse");
        all.sort();
        assert_eq!(all, ["s1", "s2"]);
        assert_eq!(db.find_in("lighthouse", Some("p2")), ["s2"]);
        assert!(db.find_in("lighthouse", Some("p3")).is_empty());
    }

    #[test]
    fn archived_sessions_are_flagged() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "lantern");
        db.push(&s, "session.archived", json!({}));
        assert!(query(&db.c, "lantern", None, 30).unwrap()[0].archived);
    }

    #[test]
    fn any_input_is_safe() {
        let mut db = Db::new();
        let s = db.session("p1", "s1", "t");
        db.push(&s, "user.message", json!({ "text": "near or not, a-b test \"quoted\" col:umn" }));
        let nasty = "\"|*|NEAR(|OR|-|a OR|NOT x|\"\"|x\"y|^|(|)|title:|a -b|:|NEAR(a b)|* OR *|{}|+|''|\u{0}";
        for q in nasty.split('|') {
            query(&db.c, q, None, 30).unwrap_or_else(|e| panic!("{q:?}: {e}"));
        }
        assert_eq!(db.find("OR"), ["s1"]);
        assert_eq!(db.find("a-b"), ["s1"]);
        assert_eq!(db.find("\"quoted"), ["s1"]);
        assert!(fts_query("  ").is_none());
        assert!(fts_query("\" * -").is_none());
        assert_eq!(fts_query("wal check").unwrap(), "\"wal\" AND \"check\"*");
        assert_eq!(fts_query("wal c").unwrap(), "\"wal\" AND \"c\"");
    }

    #[test]
    fn documents_are_capped() {
        assert_eq!(cap(&"é".repeat(MAX_DOC)).len(), MAX_DOC);
        assert_eq!(cap(&format!("a{}", "é".repeat(MAX_DOC))).len(), MAX_DOC - 1);
        let long = Block {
            kind: "tool_use".into(),
            text: None,
            name: Some("Bash".into()),
            input: Some(json!({ "command": "x".repeat(500) })),
        };
        assert_eq!(tool_line(&long).chars().count(), MAX_TOOL_LINE);
    }
}
