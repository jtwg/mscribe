//! Text navigation helpers over a `&str`, using UTF-8 byte offsets that are
//! always kept on character boundaries.

/// Offset of the character after the one at `pos` (or `text.len()`).
pub fn next(text: &str, pos: usize) -> usize {
    text[pos..].chars().next().map(|c| pos + c.len_utf8()).unwrap_or(text.len())
}

/// Offset of the character before `pos` (or 0).
pub fn prev(text: &str, pos: usize) -> usize {
    text[..pos].chars().next_back().map(|c| pos - c.len_utf8()).unwrap_or(0)
}

pub fn char_at(text: &str, pos: usize) -> Option<char> {
    text.get(pos..)?.chars().next()
}

/// Start of the line containing `pos`.
pub fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
}

/// End of the line containing `pos`: the offset of its `\n`, or `text.len()`.
pub fn line_end(text: &str, pos: usize) -> usize {
    text[pos..].find('\n').map(|i| pos + i).unwrap_or(text.len())
}

/// Zero-based line number of `pos`.
pub fn line_of(text: &str, pos: usize) -> usize {
    text[..pos].bytes().filter(|b| *b == b'\n').count()
}

pub fn line_count(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count() + 1
}

/// Start offset of line `n` (clamped to the last line).
pub fn line_start_of(text: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let mut seen = 0;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == n {
                return i + 1;
            }
        }
    }
    line_start(text, text.len())
}

/// First non-blank character of the line containing `pos`.
pub fn first_non_blank(text: &str, pos: usize) -> usize {
    let start = line_start(text, pos);
    let end = line_end(text, pos);
    text[start..end]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| start + i)
        .unwrap_or(start)
}

/// Character column of `pos` within its line.
pub fn column(text: &str, pos: usize) -> usize {
    text[line_start(text, pos)..pos].chars().count()
}

/// Offset at character column `col` of the line starting at `start`,
/// stopping at the last character (Normal mode never rests on the `\n`).
pub fn at_column(text: &str, start: usize, col: usize) -> usize {
    let end = line_end(text, start);
    let mut pos = start;
    for _ in 0..col {
        if pos >= end {
            break;
        }
        pos = next(text, pos);
    }
    clamp_normal(text, pos)
}

/// Normal mode cannot rest on a line's `\n` unless the line is empty.
pub fn clamp_normal(text: &str, pos: usize) -> usize {
    let pos = pos.min(text.len());
    let start = line_start(text, pos);
    let end = line_end(text, pos);
    if pos >= end && end > start { prev(text, end) } else { pos }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Blank,
    Word,
    Punct,
}

pub fn class(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Blank
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

fn class_at(text: &str, pos: usize, big: bool) -> Class {
    char_at(text, pos).map(|c| class(c, big)).unwrap_or(Class::Blank)
}

/// `w` / `W`: start of the next word. An empty line counts as a word.
pub fn word_forward(text: &str, mut pos: usize, big: bool) -> usize {
    let len = text.len();
    if pos >= len {
        return len;
    }
    let start_class = class_at(text, pos, big);
    // Skip the rest of the current word.
    if start_class != Class::Blank {
        while pos < len && class_at(text, pos, big) == start_class {
            pos = next(text, pos);
        }
    }
    // Skip blanks, stopping at an empty line.
    while pos < len && class_at(text, pos, big) == Class::Blank {
        if char_at(text, pos) == Some('\n') && char_at(text, next(text, pos)) == Some('\n') {
            return next(text, pos);
        }
        pos = next(text, pos);
    }
    pos
}

/// `b` / `B`: start of the previous word.
pub fn word_back(text: &str, mut pos: usize, big: bool) -> usize {
    if pos == 0 {
        return 0;
    }
    pos = prev(text, pos);
    while pos > 0 && class_at(text, pos, big) == Class::Blank {
        if char_at(text, pos) == Some('\n') && pos > 0 && char_at(text, prev(text, pos)) == Some('\n') {
            return pos;
        }
        pos = prev(text, pos);
    }
    let cls = class_at(text, pos, big);
    while pos > 0 && class_at(text, prev(text, pos), big) == cls {
        pos = prev(text, pos);
    }
    pos
}

/// `e` / `E`: end of the current or next word.
pub fn word_end(text: &str, mut pos: usize, big: bool) -> usize {
    let len = text.len();
    if pos >= len {
        return len;
    }
    pos = next(text, pos);
    while pos < len && class_at(text, pos, big) == Class::Blank {
        pos = next(text, pos);
    }
    if pos >= len {
        return prev(text, len).max(0);
    }
    let cls = class_at(text, pos, big);
    while next(text, pos) < len && class_at(text, next(text, pos), big) == cls {
        pos = next(text, pos);
    }
    pos
}

fn is_blank_line(text: &str, start: usize) -> bool {
    text[start..line_end(text, start)].trim().is_empty()
}

/// `}`: the next blank line after the current paragraph.
pub fn paragraph_forward(text: &str, pos: usize) -> usize {
    let mut start = line_start(text, pos);
    // Leave any blank lines we are on, then find the next blank one.
    while line_end(text, start) < text.len() && is_blank_line(text, start) {
        start = line_end(text, start) + 1;
    }
    while line_end(text, start) < text.len() {
        start = line_end(text, start) + 1;
        if is_blank_line(text, start) {
            return start;
        }
    }
    clamp_normal(text, text.len())
}

/// `{`: the previous blank line before the current paragraph.
pub fn paragraph_back(text: &str, pos: usize) -> usize {
    let mut start = line_start(text, pos);
    while start > 0 && is_blank_line(text, start) {
        start = line_start(text, start - 1);
    }
    while start > 0 {
        start = line_start(text, start - 1);
        if is_blank_line(text, start) {
            return start;
        }
    }
    0
}

/// `%`: the bracket matching the one at or after `pos` on this line.
pub fn match_bracket(text: &str, pos: usize) -> Option<usize> {
    let end = line_end(text, pos);
    let (mut at, open) = text[pos..end].char_indices().find_map(|(i, c)| {
        matches!(c, '(' | ')' | '[' | ']' | '{' | '}').then_some((pos + i, c))
    })?;
    let (o, c, forward) = match open {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        _ => ('{', '}', false),
    };
    let mut depth = 0i32;
    loop {
        match char_at(text, at) {
            Some(ch) if ch == o => depth += if forward { 1 } else { -1 },
            Some(ch) if ch == c => depth += if forward { -1 } else { 1 },
            _ => {}
        }
        if depth == 0 {
            return Some(at);
        }
        if forward {
            at = next(text, at);
            if at >= text.len() {
                return None;
            }
        } else {
            if at == 0 {
                return None;
            }
            at = prev(text, at);
        }
    }
}

/// `f`/`F`/`t`/`T` on the current line. `count` repeats the search.
/// `repeat` is true for `;` and `,`, where a `t` match right next to the
/// cursor is skipped so the repeat makes progress.
pub fn find_char(text: &str, pos: usize, ch: char, forward: bool, till: bool, count: usize, repeat: bool) -> Option<usize> {
    let start = line_start(text, pos);
    let end = line_end(text, pos);
    let mut at = pos;
    for i in 0..count {
        // `t` repeated must step past an adjacent match.
        let skip = repeat && till && i == 0 && {
            let n = if forward { next(text, at) } else { prev(text, at) };
            char_at(text, n) == Some(ch) && n != at
        };
        let mut p = at;
        if skip {
            p = if forward { next(text, p) } else { prev(text, p) };
        }
        loop {
            if forward {
                p = next(text, p);
                if p >= end {
                    return None;
                }
            } else {
                if p <= start {
                    return None;
                }
                p = prev(text, p);
            }
            if char_at(text, p) == Some(ch) {
                break;
            }
        }
        at = p;
    }
    Some(if till {
        if forward { prev(text, at) } else { next(text, at) }
    } else {
        at
    })
}

/// The word under or after the cursor on this line, for `*` and `#`.
pub fn word_under(text: &str, pos: usize) -> Option<(usize, usize)> {
    let end = line_end(text, pos);
    let mut s = pos;
    while s < end && class_at(text, s, false) != Class::Word {
        s = next(text, s);
    }
    if s >= end {
        return None;
    }
    while s > line_start(text, pos) && class_at(text, prev(text, s), false) == Class::Word {
        s = prev(text, s);
    }
    let mut e = s;
    while e < end && class_at(text, e, false) == Class::Word {
        e = next(text, e);
    }
    Some((s, e))
}
