//! Text search shared by Find (one document) and, later, Find in Files.
//!
//! One matcher, with Match Case, Whole Word and Regular Expression, so every
//! place that searches agrees on what a match is. In Split view a document is
//! searched twice, as Markdown source and as rendered text; [`merge`] turns
//! the two lists into one, in document order, so a match found on either side
//! counts once and both panes can go to it.

use std::ops::Range;

/// How a query is matched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub match_case: bool,
    pub whole_word: bool,
    /// The query is a regular expression (Rust `regex` syntax) rather than
    /// plain text.
    pub regex: bool,
}

/// A compiled query.
pub struct Matcher(regex::Regex);

/// Longest text searched, and most matches reported, so a pathological query
/// can't stall the window.
const MAX_MATCHES: usize = 10_000;

impl Matcher {
    /// `None` for an empty query; an error for an invalid regular expression.
    pub fn new(query: &str, options: Options) -> Option<Result<Self, String>> {
        if query.is_empty() {
            return None;
        }
        let pattern = if options.regex { query.to_string() } else { regex::escape(query) };
        let pattern = if options.whole_word { format!(r"\b(?:{pattern})\b") } else { pattern };
        Some(
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(!options.match_case)
                .multi_line(true)
                // Bounded compile size: a huge or explosive pattern is refused
                // rather than slowing the app.
                .size_limit(1 << 20)
                .build()
                .map(Matcher)
                .map_err(|e| match e {
                    regex::Error::Syntax(_) => "Invalid regular expression".to_string(),
                    _ => "Pattern too complex".to_string(),
                }),
        )
    }

    /// Every non-empty match in `text`, in order.
    pub fn find_all(&self, text: &str) -> Vec<Range<usize>> {
        self.0.find_iter(text).map(|m| m.range()).filter(|r| !r.is_empty()).take(MAX_MATCHES).collect()
    }
}

/// One match of a document search. In Split view it may have been found in
/// the source, in the rendered text, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The match in the Markdown source, if it occurs there.
    pub source: Option<Range<usize>>,
    /// The match in the rendered text, if it occurs there.
    pub rendered: Option<Range<usize>>,
    /// Where it is in the source, for ordering and for scrolling the editor
    /// to a match that only occurs in the rendered text.
    pub source_pos: usize,
    /// Where to scroll the preview for a match that only occurs in the
    /// source (inside a link's URL, say): the rendered text nearby.
    pub rendered_near: Option<usize>,
}

/// Merge matches in the source and in the rendered text into one list in
/// document order. A match found on both sides counts once.
///
/// `to_rendered` converts a source range to the rendered text drawn from it
/// (`None` when it draws nothing); `near` gives a rendered position near a
/// source position, for matches that draw nothing; `to_source` gives the
/// source position a rendered position was drawn from.
pub fn merge(
    source: &[Range<usize>],
    rendered: &[Range<usize>],
    to_rendered: impl Fn(Range<usize>) -> Option<Range<usize>>,
    near: impl Fn(usize) -> Option<usize>,
    to_source: impl Fn(usize) -> usize,
) -> Vec<Hit> {
    let mut paired = vec![false; rendered.len()];
    let mut hits = Vec::with_capacity(source.len().max(rendered.len()));
    for s in source {
        let drawn = to_rendered(s.clone());
        // The rendered match drawn from this source match, if any: the first
        // unpaired one overlapping what it draws.
        let partner = drawn.as_ref().and_then(|d| {
            let from = rendered.partition_point(|r| r.end <= d.start);
            (from..rendered.len())
                .take_while(|&i| rendered[i].start < d.end.max(d.start + 1))
                .find(|&i| !paired[i] && overlaps(&rendered[i], d))
        });
        match partner {
            Some(i) => {
                paired[i] = true;
                hits.push(Hit {
                    source: Some(s.clone()),
                    rendered: Some(rendered[i].clone()),
                    source_pos: s.start,
                    rendered_near: Some(rendered[i].start),
                });
            }
            None => hits.push(Hit {
                source: Some(s.clone()),
                rendered: None,
                source_pos: s.start,
                rendered_near: drawn.map(|d| d.start).or_else(|| near(s.start)),
            }),
        }
    }
    for (i, r) in rendered.iter().enumerate() {
        if !paired[i] {
            hits.push(Hit {
                source: None,
                rendered: Some(r.clone()),
                source_pos: to_source(r.start),
                rendered_near: Some(r.start),
            });
        }
    }
    hits.sort_by_key(|h| (h.source_pos, h.rendered_near.unwrap_or(0)));
    hits
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end.max(b.start + 1) && b.start < a.end
}

/// The start of the source line a rendered position was drawn from, given
/// `drawn_up_to(s)`: how much rendered text the source before `s` draws. That
/// only grows with `s`, so a binary search over character boundaries finds
/// the first one whose text reaches past `rendered`; the character before it
/// drew that position.
pub fn source_for_rendered(source: &str, rendered: usize, drawn_up_to: impl Fn(usize) -> usize) -> usize {
    // Binary search over byte offsets, each snapped down to a character
    // boundary (which keeps the test monotonic), allocating nothing.
    let drawn_by = |byte: usize| drawn_up_to(source.floor_char_boundary(byte));
    let (mut lo, mut hi) = (0, source.len() + 1);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if drawn_by(mid) <= rendered { lo = mid + 1 } else { hi = mid }
    }
    // `lo` is the first offset whose text reaches past `rendered`; the
    // character just before it drew that position.
    let first_past = source.floor_char_boundary(lo.min(source.len()));
    let pos = if lo > source.len() {
        source.floor_char_boundary(source.len().saturating_sub(1))
    } else {
        source.floor_char_boundary(first_past.saturating_sub(1))
    };
    // The start of its line, so the editor shows the whole line.
    source[..pos].rfind('\n').map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::{Hit, Matcher, Options, merge, source_for_rendered};

    fn find(query: &str, options: Options, text: &str) -> Vec<std::ops::Range<usize>> {
        Matcher::new(query, options).unwrap().unwrap().find_all(text)
    }

    #[test]
    fn plain_text_ignores_case_by_default() {
        let o = Options::default();
        assert_eq!(find("cat", o, "Cat cat CAT"), vec![0..3, 4..7, 8..11]);
        assert_eq!(find("a.b", o, "a.b axb"), vec![0..3], "plain text isn't a pattern");
        assert_eq!(find("naïve", o, "NAÏVE"), vec![0..6], "case folding beyond ASCII");
        assert!(Matcher::new("", o).is_none());
    }

    #[test]
    fn options() {
        let case = Options { match_case: true, ..Default::default() };
        assert_eq!(find("Cat", case, "Cat cat"), vec![0..3]);
        let word = Options { whole_word: true, ..Default::default() };
        assert_eq!(find("cat", word, "cat concat cats cat."), vec![0..3, 16..19]);
        let re = Options { regex: true, ..Default::default() };
        assert_eq!(find(r"c.t", re, "cat cot"), vec![0..3, 4..7]);
        assert_eq!(find(r"^#", re, "# a\ntext\n# b"), vec![0..1, 9..10], "^ is per line");
        assert!(Matcher::new("(", re).unwrap().is_err());
        assert!(find("a*", re, "bbb").is_empty(), "empty matches are skipped");
    }

    #[test]
    fn merge_counts_shared_matches_once_and_keeps_one_sided_ones() {
        // Source: "foo **bar** [x](http://bar.example)"
        // Rendered: "foo bar x"; query "bar".
        let source = [6..9, 23..26]; // in the bold text, and in the URL
        let rendered = [4..7];
        let to_rendered = |r: std::ops::Range<usize>| if r.start == 6 { Some(4..7) } else { None };
        let hits = merge(&source, &rendered, to_rendered, |_| Some(8), |_| 0);
        assert_eq!(
            hits,
            vec![
                Hit { source: Some(6..9), rendered: Some(4..7), source_pos: 6, rendered_near: Some(4) },
                Hit { source: Some(23..26), rendered: None, source_pos: 23, rendered_near: Some(8) },
            ]
        );
    }

    #[test]
    fn merge_places_rendered_only_matches_in_order() {
        // Source "a **b** c, b" renders "a b c, b"; the query "b c" only
        // matches the rendered text (the source has "b** c").
        let hits = merge(&[], &[2..5], |_| None, |_| None, |_| 4);
        assert_eq!(hits, vec![Hit { source: None, rendered: Some(2..5), source_pos: 4, rendered_near: Some(2) }]);
        let source = [0..1, 10..11];
        let hits = merge(&source, &[2..5], |_| None, |_| None, |_| 4);
        let order: Vec<_> = hits.iter().map(|h| h.source_pos).collect();
        assert_eq!(order, vec![0, 4, 10]);
    }

    #[test]
    fn rendered_positions_map_back_to_their_source_line() {
        // Source lines "# Title\n**bold** text\n"; rendered "Title\nbold text".
        let source = "# Title\n**bold** text\n";
        // How much rendered text the source before `s` draws.
        let drawn = |s: usize| match s {
            0..=2 => 0,
            3..=7 => s - 2,
            8..=10 => 6,
            11..=14 => 6 + (s - 10),
            15..=16 => 10,
            _ => 10 + (s - 16).min(5),
        };
        assert_eq!(source_for_rendered(source, 2, drawn), 0, "in the title");
        assert_eq!(source_for_rendered(source, 7, drawn), 8, "in the bold line");
        assert_eq!(source_for_rendered(source, 12, drawn), 8);
    }
}
