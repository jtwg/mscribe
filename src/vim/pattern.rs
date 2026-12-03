//! Vim search patterns and `:s` substitution, translated to the `regex` crate.
//!
//! Supported pattern syntax (Vim's default "magic" mode):
//! `.` `*` `[...]` `^` `$`, `\(\)` groups, `\|` alternation, `\{n,m}`,
//! `\+` `\?` `\=`, `\<` `\>` word boundaries, `\s \S \d \D \w \W \t \n`.
//! `\v` at the start switches to "very magic" (regex-style, unescaped
//! `( ) | + ? { }`), `\c` / `\C` force case-insensitive / sensitive.
//! Otherwise matching is "smartcase": case-insensitive unless the pattern
//! contains an upper-case letter.

use regex::{Regex, RegexBuilder};

/// Compile a Vim pattern.
pub fn compile(pattern: &str) -> Result<Regex, String> {
    let mut case: Option<bool> = None; // Some(true) = ignore case
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    let mut very_magic = false;
    if pattern.starts_with("\\v") {
        very_magic = true;
        chars.next();
        chars.next();
    }
    let mut has_upper = false;
    // Inside `\{n,m}`, where a plain `}` closes the count.
    let mut in_count = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(n) = chars.next() else {
                    out.push_str("\\\\");
                    break;
                };
                match n {
                    'c' => case = Some(true),
                    'C' => case = Some(false),
                    '<' | '>' => out.push_str("\\b"),
                    's' | 'S' | 'd' | 'D' | 'w' | 'W' | 't' | 'n' => {
                        out.push('\\');
                        out.push(n);
                    }
                    '{' if !very_magic => {
                        in_count = true;
                        out.push('{');
                    }
                    '}' if !very_magic => {
                        in_count = false;
                        out.push('}');
                    }
                    '(' | ')' | '|' | '+' | '?' if !very_magic => out.push(n),
                    '=' if !very_magic => out.push('?'),
                    _ => {
                        if n.is_uppercase() {
                            has_upper = true;
                        }
                        out.push_str(&regex::escape(&n.to_string()));
                    }
                }
            }
            '}' if in_count => {
                in_count = false;
                out.push('}');
            }
            '(' | ')' | '|' | '{' | '}' | '+' | '?' if !very_magic => {
                out.push('\\');
                out.push(c);
            }
            '<' | '>' if very_magic => out.push_str("\\b"),
            '=' if very_magic => out.push('?'),
            '[' => {
                // Copy a bracket expression through unchanged.
                out.push('[');
                let mut first = true;
                for b in chars.by_ref() {
                    if b.is_uppercase() {
                        has_upper = true;
                    }
                    if b == '\\' || (b == '[' && !first) {
                        out.push('\\');
                    }
                    out.push(b);
                    if b == ']' && !first {
                        break;
                    }
                    first = b == '^' && first;
                }
            }
            _ => {
                if c.is_uppercase() {
                    has_upper = true;
                }
                out.push(c);
            }
        }
    }
    let ignore_case = case.unwrap_or(!has_upper);
    RegexBuilder::new(&out)
        .case_insensitive(ignore_case)
        .multi_line(true)
        .build()
        .map_err(|_| format!("Invalid pattern: {pattern}"))
}

/// The next match start after `pos` (or before it, searching backward),
/// wrapping around the document.
pub fn find(text: &str, pos: usize, re: &Regex, forward: bool) -> Option<usize> {
    let starts: Vec<usize> = re.find_iter(text).map(|m| m.start()).collect();
    if forward {
        starts.iter().copied().find(|&i| i > pos).or_else(|| starts.first().copied())
    } else {
        starts.iter().rev().copied().find(|&i| i < pos).or_else(|| starts.last().copied())
    }
}

/// Expand a Vim replacement string for one match: `&` and `\0` are the
/// whole match, `\1`..`\9` groups, `\r` or `\n` a line break, `\&` a
/// literal `&`, `\\` a backslash.
fn expand(replacement: &str, caps: &regex::Captures) -> String {
    let mut out = String::new();
    let mut chars = replacement.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str(caps.get(0).map_or("", |m| m.as_str())),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => {
                    let i = d.to_digit(10).unwrap() as usize;
                    out.push_str(caps.get(i).map_or("", |m| m.as_str()));
                }
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    out
}

/// A parsed `:s` command.
#[derive(Debug, PartialEq, Eq)]
pub struct Substitute {
    pub pattern: String,
    pub replacement: String,
    pub global: bool,
    pub count_only: bool,
}

/// Parse the part after `s`: `/pat/rep/flags`, with any non-alphanumeric
/// delimiter. `pattern` is empty when the user wants the last search.
pub fn parse_substitute(rest: &str) -> Result<Substitute, String> {
    let mut chars = rest.chars();
    let Some(delim) = chars.next() else { return Err("Usage: :s/pattern/replacement/flags".into()) };
    if delim.is_alphanumeric() || delim == '\\' || delim == '"' || delim == ' ' {
        return Err("Usage: :s/pattern/replacement/flags".into());
    }
    let mut fields = vec![String::new()];
    let mut escaped = false;
    for c in chars {
        if escaped {
            if c != delim {
                fields.last_mut().unwrap().push('\\');
            }
            fields.last_mut().unwrap().push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delim && fields.len() < 3 {
            fields.push(String::new());
        } else {
            fields.last_mut().unwrap().push(c);
        }
    }
    if escaped {
        fields.last_mut().unwrap().push('\\');
    }
    let pattern = fields[0].clone();
    let replacement = fields.get(1).cloned().unwrap_or_default();
    let flags = fields.get(2).cloned().unwrap_or_default();
    let mut sub = Substitute { pattern, replacement, global: false, count_only: false };
    for f in flags.trim().chars() {
        match f {
            'g' => sub.global = true,
            'n' => sub.count_only = true,
            'i' => sub.pattern = format!("\\c{}", sub.pattern),
            'I' => sub.pattern = format!("\\C{}", sub.pattern),
            'e' => {}
            'c' => return Err("Confirming each substitution (c) isn't supported yet".into()),
            other => return Err(format!("Unknown flag: {other}")),
        }
    }
    Ok(sub)
}

/// Apply a substitution to a block of lines. Returns the new block, the
/// number of substitutions, the number of lines changed, and the byte
/// offset (in the new block) of the last changed line.
pub fn substitute_lines(block: &str, re: &Regex, sub: &Substitute) -> (String, usize, usize, Option<usize>) {
    let mut total = 0;
    let mut lines_changed = 0;
    let mut last_line = None;
    let mut out = String::with_capacity(block.len());
    for (i, line) in block.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut n = 0;
        let replaced = re.replacen(line, if sub.global { 0 } else { 1 }, |caps: &regex::Captures| {
            n += 1;
            expand(&sub.replacement, caps)
        });
        if n > 0 {
            total += n;
            lines_changed += 1;
            // A replacement can split the line; Vim leaves the cursor on the last piece.
            last_line = Some(out.len() + replaced.rfind('\n').map_or(0, |i| i + 1));
        }
        out.push_str(&replaced);
    }
    (out, total, lines_changed, last_line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pat: &str, text: &str) -> Vec<String> {
        compile(pat).unwrap().find_iter(text).map(|m| m.as_str().to_string()).collect()
    }

    #[test]
    fn magic_syntax() {
        assert_eq!(matches("a.c", "abc a-c"), ["abc", "a-c"]);
        assert_eq!(matches("\\<the\\>", "the other them the"), ["the", "the"]);
        assert_eq!(matches("fo\\+", "f fo foo"), ["fo", "foo"]);
        assert_eq!(matches("\\(ab\\)\\{2}", "ab abab"), ["abab"]);
        assert_eq!(matches("cat\\|dog", "cat dog cow"), ["cat", "dog"]);
        // Unescaped specials are literal in magic mode.
        assert_eq!(matches("f(x)", "f(x) fx"), ["f(x)"]);
        assert_eq!(matches("a+b", "a+b aab"), ["a+b"]);
        assert_eq!(matches("[0-9]\\+", "a12b3"), ["12", "3"]);
    }

    #[test]
    fn very_magic() {
        assert_eq!(matches("\\v(cat|dog)s?", "cats dog"), ["cats", "dog"]);
        assert_eq!(matches("\\v<in>", "in inside in"), ["in", "in"]);
    }

    #[test]
    fn smartcase_and_overrides() {
        assert_eq!(matches("foo", "Foo foo"), ["Foo", "foo"]);
        assert_eq!(matches("Foo", "Foo foo"), ["Foo"]);
        assert_eq!(matches("\\cFoo", "Foo foo"), ["Foo", "foo"]);
        assert_eq!(matches("\\Cfoo", "Foo foo"), ["foo"]);
    }

    #[test]
    fn line_anchors() {
        assert_eq!(matches("^- ", "- a\n- b\nx - c"), ["- ", "- "]);
        assert_eq!(matches("x$", "ax\nbx y"), ["x"]);
    }

    #[test]
    fn invalid_pattern_reports() {
        assert!(compile("\\v(").is_err());
    }

    #[test]
    fn parses_substitute() {
        let s = parse_substitute("/foo/bar/g").unwrap();
        assert_eq!((s.pattern.as_str(), s.replacement.as_str(), s.global), ("foo", "bar", true));
        let s = parse_substitute("#a/b#c#").unwrap();
        assert_eq!((s.pattern.as_str(), s.replacement.as_str(), s.global), ("a/b", "c", false));
        let s = parse_substitute("/a\\/b/c").unwrap();
        assert_eq!(s.pattern, "a/b");
        let s = parse_substitute("/x").unwrap();
        assert_eq!(s.replacement, "");
        assert!(parse_substitute("/a/b/c").is_err());
        assert!(parse_substitute("/a/b/q").is_err());
    }

    #[test]
    fn substitutes_lines() {
        let sub = parse_substitute("/o/0/g").unwrap();
        let re = compile(&sub.pattern).unwrap();
        let (out, n, lines, last) = substitute_lines("foo\nbar\nboo", &re, &sub);
        assert_eq!((out.as_str(), n, lines, last), ("f00\nbar\nb00", 4, 2, Some(8)));

        let sub = parse_substitute("/o/0/").unwrap();
        let (out, n, ..) = substitute_lines("foo", &re, &sub);
        assert_eq!((out.as_str(), n), ("f0o", 1));

        let sub = parse_substitute("/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\1 [&]/").unwrap();
        let re = compile(&sub.pattern).unwrap();
        let (out, ..) = substitute_lines("hello world", &re, &sub);
        assert_eq!(out, "world hello [hello world]");

        let sub = parse_substitute("/, /\\r/g").unwrap();
        let re = compile(&sub.pattern).unwrap();
        let (out, ..) = substitute_lines("a, b, c", &re, &sub);
        assert_eq!(out, "a\nb\nc");
    }
}
