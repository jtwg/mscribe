//! Line diffs for reviewing changes: what changed between two versions of a
//! document, with the changed words inside a changed line marked, and long
//! unchanged stretches folded away.

use std::collections::HashSet;
use std::time::Duration;

use similar::{ChangeTag, TextDiff};

use crate::links;

/// Unchanged lines kept around each change; longer unchanged runs fold.
pub const CONTEXT: usize = 3;
/// Diffing gives up refining after this long, so a huge file can't stall
/// the window (the result is still a correct diff, just coarser).
const TIMEOUT: Duration = Duration::from_millis(800);

/// Part of a line: its text, and whether it's a changed word within a
/// changed line.
pub type Part = (bool, String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// In both versions: line numbers (1-based) in the old and new.
    Same {
        old: usize,
        new: usize,
        text: String,
    },
    Removed {
        old: usize,
        parts: Vec<Part>,
    },
    Added {
        new: usize,
        parts: Vec<Part>,
    },
}

/// What to show: a line, or a run of unchanged lines folded into one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Line(usize),
    /// `hidden` unchanged lines starting at line index `start`.
    Fold {
        start: usize,
        hidden: usize,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub added: usize,
    pub removed: usize,
}

/// The line diff from `old` to `new`, made safe for display (hidden
/// characters made visible, tabs as spaces).
pub fn diff_lines(old: &str, new: &str) -> Vec<Line> {
    let diff = TextDiff::configure().timeout(TIMEOUT).diff_lines(old, new);
    let mut lines = Vec::new();
    for op in diff.ops() {
        for change in diff.iter_inline_changes(op) {
            let parts: Vec<Part> = change
                .iter_strings_lossy()
                .map(|(emphasized, text)| (emphasized, clean(&text)))
                .filter(|(_, t)| !t.is_empty())
                .collect();
            match change.tag() {
                ChangeTag::Equal => lines.push(Line::Same {
                    old: change.old_index().map_or(0, |i| i + 1),
                    new: change.new_index().map_or(0, |i| i + 1),
                    text: parts.into_iter().map(|(_, t)| t).collect(),
                }),
                ChangeTag::Delete => lines.push(Line::Removed { old: change.old_index().map_or(0, |i| i + 1), parts }),
                ChangeTag::Insert => lines.push(Line::Added { new: change.new_index().map_or(0, |i| i + 1), parts }),
            }
        }
    }
    lines
}

/// A line's text for display: no line ending, tabs as spaces, hidden
/// characters visible.
fn clean(text: &str) -> String {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    links::display_safe(&text.replace('\t', "    "))
}

pub fn summary(lines: &[Line]) -> Summary {
    let mut s = Summary::default();
    for line in lines {
        match line {
            Line::Added { .. } => s.added += 1,
            Line::Removed { .. } => s.removed += 1,
            Line::Same { .. } => {}
        }
    }
    s
}

/// The rows to show: every changed line with `CONTEXT` unchanged lines
/// around it; longer unchanged runs fold into one row, unless their start is
/// in `expanded`.
pub fn rows(lines: &[Line], expanded: &HashSet<usize>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !matches!(lines[i], Line::Same { .. }) {
            rows.push(Row::Line(i));
            i += 1;
            continue;
        }
        // A run of unchanged lines: keep CONTEXT next to changes on either
        // side, fold the middle if that saves more than a row.
        let start = i;
        while i < lines.len() && matches!(lines[i], Line::Same { .. }) {
            i += 1;
        }
        let end = i;
        let keep_before = if start == 0 { 0 } else { CONTEXT };
        let keep_after = if end == lines.len() { 0 } else { CONTEXT };
        let fold_start = start + keep_before;
        let fold_end = end.saturating_sub(keep_after);
        if fold_end > fold_start + 1 && !expanded.contains(&fold_start) {
            rows.extend((start..fold_start).map(Row::Line));
            rows.push(Row::Fold { start: fold_start, hidden: fold_end - fold_start });
            rows.extend((fold_end..end).map(Row::Line));
        } else {
            rows.extend((start..end).map(Row::Line));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{CONTEXT, Line, Row, diff_lines, rows, summary};

    #[test]
    fn changed_words_are_marked() {
        let lines = diff_lines("one\nthe quick fox\nthree\n", "one\nthe slow fox\nthree\n");
        assert_eq!(summary(&lines).added, 1);
        assert_eq!(summary(&lines).removed, 1);
        let removed = lines.iter().find_map(|l| match l {
            Line::Removed { parts, .. } => Some(parts.clone()),
            _ => None,
        });
        let marked: Vec<String> = removed.unwrap().into_iter().filter(|(e, _)| *e).map(|(_, t)| t).collect();
        assert_eq!(marked, vec!["quick"]);
    }

    #[test]
    fn line_numbers_follow_each_version() {
        let lines = diff_lines("a\nb\nc\n", "a\nx\nb\nc\n");
        assert_eq!(lines[0], Line::Same { old: 1, new: 1, text: "a".into() });
        assert_eq!(lines[1], Line::Added { new: 2, parts: vec![(false, "x".into())] });
        assert_eq!(lines[2], Line::Same { old: 2, new: 3, text: "b".into() });
    }

    #[test]
    fn identical_text_has_no_changes() {
        let lines = diff_lines("same\n", "same\n");
        assert_eq!(summary(&lines), Default::default());
    }

    #[test]
    fn hidden_characters_are_shown() {
        let lines = diff_lines("a\n", "a\u{202E}b\tc\n");
        let shown = format!("{lines:?}");
        assert!(shown.contains("<U+202E>") && !shown.contains('\t'));
    }

    #[test]
    fn long_unchanged_runs_fold() {
        let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 15\n", "changed\n");
        let lines = diff_lines(&old, &new);
        let shown = rows(&lines, &HashSet::new());
        // Lines 1-11 fold (no context needed before the start), then 12-14,
        // the change, 16-18, and 19-30 fold.
        assert!(matches!(shown[0], Row::Fold { start: 0, hidden: 11 }));
        let folds: Vec<_> = shown.iter().filter(|r| matches!(r, Row::Fold { .. })).collect();
        assert_eq!(folds.len(), 2);
        assert_eq!(shown.len(), 2 + CONTEXT * 2 + 2);
        // Expanding a fold shows its lines.
        let expanded: HashSet<usize> = [0].into();
        assert!(matches!(rows(&lines, &expanded)[0], Row::Line(0)));
    }

    #[test]
    fn short_runs_never_fold() {
        let lines = diff_lines("a\nb\nc\n", "a\nB\nc\n");
        assert!(rows(&lines, &HashSet::new()).iter().all(|r| matches!(r, Row::Line(_))));
    }
}
