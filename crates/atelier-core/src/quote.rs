//! Finding a comment's quoted text again in a file that may have changed since (W3C `TextQuoteSelector`).
//!
//! Matching ignores everything but letters and digits, so a quote taken from rendered Markdown (no `**`, list
//! marks or line breaks) finds its source, and one quoted from source (an agent's) finds the rendering. In order:
//! 1. every place `exact` occurs, the one whose surroundings best match `prefix`/`suffix`;
//! 2. failing that (the quoted text was edited), the span between where its start (or the end of `prefix`) and its
//!    end (or the start of `suffix`) still are that most resembles it;
//! 3. failing that, nothing: the comment is detached.
//!
//! Mirrored in `web/src/lib/quote.ts`; keep the two in step.

use crate::domain::Quote;

/// Characters of context kept on each side of a quote.
pub const CONTEXT: usize = 32;
/// How alike (bigram Dice, 0–1) an edited span must still be.
const MIN_LIKENESS: f64 = 0.5;
/// Places tried per end when the quote was edited, and spans compared.
const MAX_ENDS: usize = 200;
const MAX_SPANS: usize = 4000;

/// Where a quote is now: byte offsets into the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    /// The quoted text is still there as it was (up to punctuation and spacing).
    pub exact: bool,
}

/// The letters and digits of `text`, each with its byte range.
struct Norm {
    chars: Vec<char>,
    at: Vec<(usize, usize)>,
}

fn norm(text: &str) -> Norm {
    let mut n = Norm { chars: Vec::new(), at: Vec::new() };
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            n.chars.push(c);
            n.at.push((i, i + c.len_utf8()));
        }
    }
    n
}

fn occurrences(h: &[char], q: &[char], max: usize) -> Vec<usize> {
    if q.is_empty() || q.len() > h.len() {
        return Vec::new();
    }
    (0..=h.len() - q.len()).filter(|&i| h[i..i + q.len()] == *q).take(max).collect()
}

/// Bigram Dice coefficient.
fn likeness(a: &[char], b: &[char]) -> f64 {
    if a.len() < 2 || b.len() < 2 {
        return if a == b { 1.0 } else { 0.0 };
    }
    let mut grams: std::collections::HashMap<(char, char), i32> = std::collections::HashMap::new();
    for w in a.windows(2) {
        *grams.entry((w[0], w[1])).or_default() += 1;
    }
    let mut common = 0;
    for w in b.windows(2) {
        if let Some(n) = grams.get_mut(&(w[0], w[1]))
            && *n > 0
        {
            *n -= 1;
            common += 1;
        }
    }
    2.0 * common as f64 / (a.len() + b.len() - 2) as f64
}

/// Finds `q` in `text` (see the module docs).
pub fn find(text: &str, q: &Quote) -> Option<Found> {
    let h = norm(text);
    let e = norm(&q.exact).chars;
    if e.is_empty() {
        // Nothing but punctuation was quoted: only the literal text can be found.
        let start = text.find(q.exact.as_str()).filter(|_| !q.exact.is_empty())?;
        return Some(Found { start, end: start + q.exact.len(), exact: true });
    }
    let p = norm(&q.prefix).chars;
    let s = norm(&q.suffix).chars;
    let span = |a: usize, b: usize, exact| Found { start: h.at[a].0, end: h.at[b - 1].1, exact };

    let hits = occurrences(&h.chars, &e, usize::MAX);
    if !hits.is_empty() {
        let score = |i: usize| {
            let before = h.chars[..i].iter().rev().zip(p.iter().rev()).take_while(|(a, b)| a == b).count();
            let after = h.chars[i + e.len()..].iter().zip(&s).take_while(|(a, b)| a == b).count();
            before + after
        };
        // The first of the best: `max_by_key` would keep the last.
        let best = hits.iter().copied().fold(hits[0], |best, i| if score(i) > score(best) { i } else { best });
        return Some(span(best, best + e.len(), true));
    }

    let m = e.len();
    if m < 8 {
        return None;
    }
    let k = (m / 3).clamp(4, 16);
    let mut starts = occurrences(&h.chars, &e[..k], MAX_ENDS);
    if p.len() >= k {
        starts.extend(occurrences(&h.chars, &p[p.len() - k..], MAX_ENDS).into_iter().map(|i| i + k));
    }
    let mut ends: Vec<usize> = occurrences(&h.chars, &e[m - k..], MAX_ENDS).into_iter().map(|i| i + k).collect();
    if s.len() >= k {
        ends.extend(occurrences(&h.chars, &s[..k], MAX_ENDS));
    }
    let mut best: Option<(f64, usize, usize)> = None;
    let mut tried = 0;
    'outer: for &a in &starts {
        for &b in &ends {
            if b <= a || (b - a) * 2 < m || b - a > m * 2 {
                continue;
            }
            tried += 1;
            if tried > MAX_SPANS {
                break 'outer;
            }
            let l = likeness(&h.chars[a..b], &e);
            if l >= MIN_LIKENESS && best.is_none_or(|(bl, ba, bb)| l > bl || (l == bl && (a, b) < (ba, bb))) {
                best = Some((l, a, b));
            }
        }
    }
    best.map(|(_, a, b)| span(a, b, false))
}

/// The quote for bytes `start..end` of `text` (both on char boundaries).
pub fn quote_at(text: &str, start: usize, end: usize, hash: &str) -> Quote {
    let before = &text[..start];
    let prefix: String = {
        let n = before.chars().count();
        before.chars().skip(n.saturating_sub(CONTEXT)).collect()
    };
    Quote {
        exact: text[start..end].to_string(),
        prefix,
        suffix: text[end..].chars().take(CONTEXT).collect(),
        hash: hash.to_string(),
    }
}

/// 1-based lines `start..end` cover, for an `at://code/…#L` address.
pub fn lines(text: &str, f: Found) -> (u32, u32) {
    let line = |at: usize| text[..at].matches('\n').count() as u32 + 1;
    (line(f.start), line(f.end.saturating_sub(1).max(f.start)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(exact: &str, prefix: &str, suffix: &str) -> Quote {
        Quote { exact: exact.into(), prefix: prefix.into(), suffix: suffix.into(), hash: String::new() }
    }

    fn at(text: &str, f: Option<Found>) -> Option<(&str, bool)> {
        f.map(|f| (&text[f.start..f.end], f.exact))
    }

    #[test]
    fn finds_rendered_quotes_in_source_and_back() {
        let src = "## Plan\n\n- Use **SQLite** for the log,\n  not files.\n";
        assert_eq!(
            at(src, find(src, &q("SQLite for the log, not files", "", ""))),
            Some(("SQLite** for the log,\n  not files", true))
        );
        let rendered = "Plan\nUse SQLite for the log, not files.";
        assert_eq!(at(rendered, find(rendered, &q("**SQLite** for", "- Use ", ""))), Some(("SQLite for", true)));
    }

    #[test]
    fn context_breaks_ties() {
        let text = "the cat sat. the cat ran. the cat hid.";
        let f = find(text, &q("the cat", "ran. ", " hid")).unwrap();
        assert_eq!(f.start, 26);
        let f = find(text, &q("the cat", "", "")).unwrap();
        assert_eq!(f.start, 0);
    }

    #[test]
    fn survives_unrelated_edits_and_small_edits_to_the_quote() {
        let quote = q("comments survive edits by quoting the text", "Anchors: ", " they are about.");
        let edited = "New intro.\n\nAnchors: comments survive most edits by quoting the text they are about.";
        assert_eq!(at(edited, find(edited, &quote)), Some(("comments survive most edits by quoting the text", false)));
        let elsewhere = "Totally different words in this document now, nothing in common at all.";
        assert_eq!(find(elsewhere, &quote), None);
    }

    #[test]
    fn quote_at_takes_context_and_lines_count_from_one() {
        let text = "one\ntwo three\nfour";
        let s = text.find("three").unwrap();
        let quote = quote_at(text, s, s + 5, "h");
        assert_eq!(
            quote,
            Quote { exact: "three".into(), prefix: "one\ntwo ".into(), suffix: "\nfour".into(), hash: "h".into() }
        );
        assert_eq!(lines(text, find(text, &quote).unwrap()), (2, 2));
        let all = find(text, &q("two three four", "", "")).unwrap();
        assert_eq!(lines(text, all), (2, 3));
        assert_eq!(at(text, find(text, &q("--", "", ""))), None);
    }
}
