//! Find in Files: search every text file in the sidebar's folders with the
//! same matcher Find uses (src/search.rs), returning results grouped by file
//! with a one-line snippet per matching line.
//!
//! Files are read with `library::read_text`, so the same limits apply as for
//! opening them: text only, UTF-8, up to 20 MB. Nothing here writes or runs
//! anything.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::library::{self, Node, NodeKind};
use crate::links;
use crate::search::Matcher;

/// Most matches reported in total, and most matching lines listed per file,
/// so a query like "e" over a big folder stays quick and readable.
pub const MAX_MATCHES: usize = 5_000;
pub const MAX_LINES_PER_FILE: usize = 100;
/// Longest snippet shown for a line, in characters.
const SNIPPET_CHARS: usize = 160;
/// Characters kept before the first match when a long line is shortened.
const LEAD_CHARS: usize = 40;

/// The matches in one file.
#[derive(Clone, Debug, PartialEq)]
pub struct FileResult {
    pub path: PathBuf,
    pub lines: Vec<LineMatch>,
    /// Every match in the file, including lines not listed.
    pub total: usize,
}

/// One matching line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineMatch {
    /// 1-based, as editors show it.
    pub line: usize,
    /// The line, shortened around the first match and with hidden
    /// characters made visible.
    pub snippet: String,
    /// The matches within `snippet`.
    pub highlights: Vec<Range<usize>>,
    /// The first match on this line, in the file's text, to go to.
    pub source: Range<usize>,
}

/// Every listed file under the sidebar folders, in sidebar order.
pub fn files_in(roots: &[&Node]) -> Vec<PathBuf> {
    fn walk(node: &Node, out: &mut Vec<PathBuf>) {
        match node.kind {
            NodeKind::File => out.push(node.path.clone()),
            NodeKind::Folder => node.children.iter().for_each(|c| walk(c, out)),
        }
    }
    let mut out = Vec::new();
    roots.iter().for_each(|r| walk(r, &mut out));
    out
}

/// Search one file. `None` when it has no matches or can't be read as text.
/// `budget` is how many more matches may be reported.
pub fn search_file(path: &Path, matcher: &Matcher, budget: usize) -> Option<FileResult> {
    let text = library::read_text(path).ok()?;
    search_text(path, &text, matcher, budget)
}

pub fn search_text(path: &Path, text: &str, matcher: &Matcher, budget: usize) -> Option<FileResult> {
    let matches = matcher.find_all(text);
    if matches.is_empty() || budget == 0 {
        return None;
    }
    let total = matches.len();
    let mut lines: Vec<LineMatch> = Vec::new();
    let mut ix = 0;
    let mut line_no = 1;
    let mut line_start = 0;
    let mut reported = 0;
    while ix < matches.len() && lines.len() < MAX_LINES_PER_FILE && reported < budget {
        let first = matches[ix].clone();
        // Advance to the line holding this match.
        line_no += text[line_start..first.start].matches('\n').count();
        line_start = text[..first.start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = text[first.start..].find('\n').map_or(text.len(), |i| first.start + i);
        // All matches starting on this line.
        let mut on_line = Vec::new();
        while ix < matches.len() && matches[ix].start < line_end.max(first.start + 1) {
            on_line.push(matches[ix].start - line_start..matches[ix].end.min(line_end) - line_start);
            ix += 1;
        }
        reported += on_line.len();
        let (snippet, highlights) = snippet(&text[line_start..line_end], &on_line);
        lines.push(LineMatch { line: line_no, snippet, highlights, source: first });
    }
    Some(FileResult { path: path.to_path_buf(), lines, total })
}

/// A shortened, display-safe copy of `line` with `matches` (byte ranges in
/// `line`) mapped into it.
fn snippet(line: &str, matches: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    // Window: from a little before the first match, at most SNIPPET_CHARS.
    let first = matches.first().map_or(0, |m| m.start);
    let lead_start = line[..first].char_indices().rev().nth(LEAD_CHARS - 1).map_or(0, |(i, _)| i);
    let start = if line[..first].chars().count() > LEAD_CHARS { lead_start } else { 0 };
    let end = line[start..].char_indices().nth(SNIPPET_CHARS).map_or(line.len(), |(i, _)| start + i);

    let mut out = String::new();
    let mut highlights = Vec::new();
    if start > 0 {
        out.push('…');
    }
    // Append `line[a..b]`, safe for display; tabs become spaces.
    let push = |out: &mut String, a: usize, b: usize| {
        out.push_str(&links::display_safe(&line[a..b].replace('\t', "    ")));
    };
    let mut at = start;
    for m in matches {
        let (a, b) = (m.start.max(start), m.end.min(end));
        if a >= b || a < at {
            continue;
        }
        push(&mut out, at, a);
        let from = out.len();
        push(&mut out, a, b);
        highlights.push(from..out.len());
        at = b;
    }
    push(&mut out, at, end);
    if end < line.len() {
        out.push('…');
    }
    // Leading indentation adds nothing to a snippet.
    let trimmed = out.trim_start().len();
    let cut = out.len() - trimmed;
    if cut > 0 && highlights.first().is_none_or(|h| h.start >= cut) {
        out.drain(..cut);
        for h in &mut highlights {
            *h = h.start - cut..h.end - cut;
        }
    }
    (out, highlights)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{MAX_LINES_PER_FILE, search_text, snippet};
    use crate::search::{Matcher, Options};

    fn matcher(q: &str) -> Matcher {
        Matcher::new(q, Options::default()).unwrap().unwrap()
    }

    #[test]
    fn groups_matches_by_line() {
        let text = "# Apples\n\nAn apple a day.\nNo fruit here.\napple, apple, apple\n";
        let r = search_text(Path::new("a.md"), text, &matcher("apple"), 100).unwrap();
        assert_eq!(r.total, 5);
        let lines: Vec<_> = r.lines.iter().map(|l| (l.line, l.snippet.as_str(), l.highlights.len())).collect();
        assert_eq!(lines, vec![(1, "# Apples", 1), (3, "An apple a day.", 1), (5, "apple, apple, apple", 3)]);
        assert_eq!(&text[r.lines[1].source.clone()], "apple");
        assert_eq!(&r.lines[0].snippet[r.lines[0].highlights[0].clone()], "Apple");
    }

    #[test]
    fn no_matches_is_none() {
        assert!(search_text(Path::new("a.md"), "nothing", &matcher("apple"), 100).is_none());
    }

    #[test]
    fn long_lines_are_shortened_around_the_match() {
        let line = format!("{}needle{}", "x".repeat(300), "y".repeat(300));
        let (s, h) = snippet(&line, &[300..306]);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert_eq!(&s[h[0].clone()], "needle");
        assert!(s.chars().count() <= 162);
    }

    #[test]
    fn hidden_characters_are_shown_and_highlights_still_line_up() {
        let line = "a\u{202E}b needle\tend";
        let (s, h) = snippet(line, &[6..12]);
        assert!(s.contains("<U+202E>"));
        assert!(!s.contains('\t'));
        assert_eq!(&s[h[0].clone()], "needle");
    }

    #[test]
    fn indentation_is_trimmed() {
        let (s, h) = snippet("        let needle = 1;", &[12..18]);
        assert_eq!(s, "let needle = 1;");
        assert_eq!(&s[h[0].clone()], "needle");
    }

    #[test]
    fn limits() {
        let text = "hit\n".repeat(MAX_LINES_PER_FILE + 50);
        let r = search_text(Path::new("a.md"), &text, &matcher("hit"), 10_000).unwrap();
        assert_eq!(r.lines.len(), MAX_LINES_PER_FILE);
        assert_eq!(r.total, MAX_LINES_PER_FILE + 50);
        let r = search_text(Path::new("a.md"), &text, &matcher("hit"), 3).unwrap();
        assert_eq!(r.lines.len(), 3, "the overall budget");
    }
}
