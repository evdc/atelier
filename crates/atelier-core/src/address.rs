//! `at://` addresses: a URL for every thing in Atelier, so that a link is just an address written into text
//! (DESIGN §9 M4, mockup step 2). People and agents link the same way, and the `links` projection indexes them.
//!
//! ```text
//! at://ticket/AT-45                   a ticket
//! at://doc/DESIGN.md#source-of-truth  a file, optionally at a heading
//! at://code/src/lib.rs#L20-41         a file, optionally a line or a range of lines (any kind of file)
//! at://session/<id>#123               a session, optionally one event in it (the #n `read` shows)
//! at://commit/4be81a                  a commit
//! ```
//!
//! Addresses carry no host and no project: tickets, files and commits resolve in the project of the text that
//! names them. Session ids are global. `doc` and `code` are two spellings of one thing, a file: they share an
//! [`Address::item`], so backlinks to a file gather both.
//!
//! Mirrored in `web/src/lib/address.ts`; keep the two in step.

use std::fmt;

use crate::Seq;

pub const SCHEME: &str = "at://";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    Ticket { id: String },
    File { path: String, at: Option<FileAt> },
    Session { id: String, seq: Option<Seq> },
    Commit { sha: String },
}

/// A place inside a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileAt {
    /// 1-based, inclusive; `start <= end`.
    Lines(u32, u32),
    /// A heading's id (its slug) or another anchor.
    Anchor(String),
}

impl Address {
    /// Parses one address. The whole string must be the address (see [`find_all`] for addresses inside text).
    pub fn parse(s: &str) -> Option<Self> {
        let rest = s.strip_prefix(SCHEME)?;
        let (kind, rest) = rest.split_once('/')?;
        let (body, frag) = match rest.split_once('#') {
            Some((b, f)) => (b, Some(f)),
            None => (rest, None),
        };
        let body = decode(body)?;
        match kind {
            "ticket" if frag.is_none() && is_name(&body) => Some(Address::Ticket { id: body }),
            "doc" | "code" if is_path(&body) => {
                let at = match frag {
                    None | Some("") => None,
                    Some(f) => Some(lines(f).unwrap_or_else(|| FileAt::Anchor(f.to_string()))),
                };
                Some(Address::File { path: body, at })
            }
            "session" if is_name(&body) => {
                let seq = match frag {
                    None | Some("") => None,
                    // `m` is the mockup's spelling (`#m22`); accept it.
                    Some(f) => Some(f.strip_prefix('m').unwrap_or(f).parse::<Seq>().ok().filter(|n| *n > 0)?),
                };
                Some(Address::Session { id: body, seq })
            }
            "commit" if frag.is_none() && body.len() >= 4 && body.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some(Address::Commit { sha: body.to_ascii_lowercase() })
            }
            _ => None,
        }
    }

    /// What backlinks are gathered under: the thing itself, without the place in it. `project` is the project of
    /// the text the address was found in. Also the `links` view's scope.
    pub fn item(&self, project: &str) -> String {
        match self {
            Address::Ticket { id } => ticket_item(project, id),
            Address::File { path, .. } => match ticket_of_path(path) {
                Some(id) => ticket_item(project, id),
                None => format!("p/{project}/file/{path}"),
            },
            Address::Session { id, .. } => session_item(id),
            Address::Commit { sha } => format!("p/{project}/commit/{sha}"),
        }
    }
}

pub fn ticket_item(project: &str, id: &str) -> String {
    format!("p/{project}/ticket/{id}")
}

pub fn session_item(id: &str) -> String {
    format!("s/{id}")
}

/// `<ID>` for `.atelier/tickets/<ID>.md`: a ticket's file is the ticket.
pub fn ticket_of_path(path: &str) -> Option<&str> {
    let stem = path.strip_prefix(".atelier/tickets/")?.strip_suffix(".md")?;
    (is_name(stem) && stem != "README").then_some(stem)
}

impl fmt::Display for Address {
    /// The canonical spelling: `code` for a file at lines, `doc` otherwise.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Address::Ticket { id } => write!(f, "{SCHEME}ticket/{id}"),
            Address::File { path, at: None } => write!(f, "{SCHEME}doc/{}", encode(path)),
            Address::File { path, at: Some(FileAt::Anchor(a)) } => write!(f, "{SCHEME}doc/{}#{a}", encode(path)),
            Address::File { path, at: Some(FileAt::Lines(a, b)) } if a == b => {
                write!(f, "{SCHEME}code/{}#L{a}", encode(path))
            }
            Address::File { path, at: Some(FileAt::Lines(a, b)) } => {
                write!(f, "{SCHEME}code/{}#L{a}-{b}", encode(path))
            }
            Address::Session { id, seq: None } => write!(f, "{SCHEME}session/{id}"),
            Address::Session { id, seq: Some(n) } => write!(f, "{SCHEME}session/{id}#{n}"),
            Address::Commit { sha } => write!(f, "{SCHEME}commit/{sha}"),
        }
    }
}

/// An address found in text, with where it was (byte offsets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub address: Address,
}

/// Every well-formed address in `text`, in order. An address ends at whitespace, at a quote, bracket or
/// backtick, or before trailing sentence punctuation, so it can be written bare, in Markdown `[x](at://…)`,
/// `<at://…>` or in code spans.
pub fn find_all(text: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find(SCHEME) {
        let start = from + i;
        let tail = &text[start..];
        let mut end = tail.find(|c: char| c.is_whitespace() || "\"'`<>()[]{}|".contains(c)).unwrap_or(tail.len());
        while end > SCHEME.len() && tail[..end].ends_with(['.', ',', ';', ':', '!', '?']) {
            end -= 1;
        }
        if let Some(address) = Address::parse(&tail[..end]) {
            out.push(Found { start, end: start + end, address });
        }
        from = start + end.max(SCHEME.len());
    }
    out
}

/// `L20`, `L20-41`, `L20-L41`.
fn lines(f: &str) -> Option<FileAt> {
    let f = f.strip_prefix('L')?;
    let (a, b) = match f.split_once('-') {
        Some((a, b)) => (a, b.strip_prefix('L').unwrap_or(b)),
        None => (f, f),
    };
    let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
    (a >= 1 && b >= 1).then(|| FileAt::Lines(a.min(b), a.max(b)))
}

/// Ids: tickets, sessions.
fn is_name(s: &str) -> bool {
    s.len() <= 128
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Relative to the project root, with no way out of it.
pub fn is_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 1024
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains('\0')
        && p.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Percent-decoding, for paths with spaces or other characters that would end the address in text.
fn decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.to_string());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encode(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for c in p.chars() {
        if c.is_whitespace() || "%#\"'`<>()[]{}|".contains(c) {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<Address> {
        Address::parse(s)
    }

    #[test]
    fn parses_every_kind() {
        assert_eq!(p("at://ticket/AT-45"), Some(Address::Ticket { id: "AT-45".into() }));
        assert_eq!(p("at://doc/DESIGN.md"), Some(Address::File { path: "DESIGN.md".into(), at: None }));
        assert_eq!(
            p("at://doc/docs/server.md#auth"),
            Some(Address::File { path: "docs/server.md".into(), at: Some(FileAt::Anchor("auth".into())) })
        );
        for s in ["at://code/src/a.rs#L41-20", "at://code/src/a.rs#L20-L41", "at://doc/src/a.rs#L20-41"] {
            assert_eq!(p(s), Some(Address::File { path: "src/a.rs".into(), at: Some(FileAt::Lines(20, 41)) }), "{s}");
        }
        assert_eq!(p("at://code/a.rs#L7"), Some(Address::File { path: "a.rs".into(), at: Some(FileAt::Lines(7, 7)) }));
        assert_eq!(p("at://session/01a2-ff#12"), Some(Address::Session { id: "01a2-ff".into(), seq: Some(12) }));
        assert_eq!(p("at://session/01a2-ff#m12"), Some(Address::Session { id: "01a2-ff".into(), seq: Some(12) }));
        assert_eq!(p("at://session/01a2-ff"), Some(Address::Session { id: "01a2-ff".into(), seq: None }));
        assert_eq!(p("at://commit/4BE81A"), Some(Address::Commit { sha: "4be81a".into() }));
        assert_eq!(p("at://doc/my%20notes.md"), Some(Address::File { path: "my notes.md".into(), at: None }));
    }

    #[test]
    fn refuses_malformed_and_escaping_addresses() {
        for s in [
            "at://",
            "at://ticket",
            "at://ticket/",
            "at://ticket/a/b",
            "at://ticket/AT-1#x",
            "at://doc/",
            "at://doc//etc/passwd",
            "at://doc/../secret",
            "at://code/a/./b",
            "at://code/a\\b",
            "at://session/x#abc",
            "at://session/x#0",
            "at://commit/xyz1",
            "at://commit/abc",
            "at://note/x",
            "http://ticket/AT-1",
            "at://doc/bad%2",
        ] {
            assert_eq!(p(s), None, "{s}");
        }
    }

    #[test]
    fn display_is_canonical_and_round_trips() {
        for (s, canon) in [
            ("at://ticket/AT-1", "at://ticket/AT-1"),
            ("at://code/a.rs", "at://doc/a.rs"),
            ("at://doc/a.rs#L3-L9", "at://code/a.rs#L3-9"),
            ("at://code/a.rs#L3-3", "at://code/a.rs#L3"),
            ("at://session/x#m4", "at://session/x#4"),
            ("at://doc/my%20notes.md#h", "at://doc/my%20notes.md#h"),
        ] {
            let a = p(s).unwrap();
            assert_eq!(a.to_string(), canon);
            assert_eq!(p(canon), Some(a));
        }
    }

    #[test]
    fn items_group_spellings_and_ticket_files() {
        let item = |s: &str| p(s).unwrap().item("P");
        assert_eq!(item("at://doc/a.rs"), item("at://code/a.rs#L1-2"));
        assert_eq!(item("at://doc/a.rs"), "p/P/file/a.rs");
        assert_eq!(item("at://doc/.atelier/tickets/AT-3.md#scope"), item("at://ticket/AT-3"));
        assert_eq!(item("at://doc/.atelier/tickets/README.md"), "p/P/file/.atelier/tickets/README.md");
        assert_eq!(item("at://session/x#3"), "s/x");
    }

    #[test]
    fn finds_addresses_in_text() {
        let text = "See at://ticket/AT-1, and [the range](at://code/src/a.rs#L2-3). Also <at://session/abc#9>.\n\
                    `at://doc/DESIGN.md` and \"at://commit/abcdef\"; at://nope/x at:// at://ticket/AT-2.";
        let found: Vec<String> = find_all(text).into_iter().map(|f| f.address.to_string()).collect();
        assert_eq!(
            found,
            [
                "at://ticket/AT-1",
                "at://code/src/a.rs#L2-3",
                "at://session/abc#9",
                "at://doc/DESIGN.md",
                "at://commit/abcdef",
                "at://ticket/AT-2",
            ]
        );
        let f = &find_all("x at://ticket/A.")[0];
        assert_eq!((f.start, f.end), (2, 15));
        assert!(find_all("no links here").is_empty());
    }
}
