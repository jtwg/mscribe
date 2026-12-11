//! What mscribe's Vim mode shares with the rest of the app. Vim itself is a
//! bundled Neovim (`crate::nvim`, `app::vim_adapter`).

use std::ops::Range;

/// A key, as the preview's reading keys (`app::reader`) take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Esc,
    Enter,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    /// Shift- or Option-arrow: a word at a time.
    WordLeft,
    WordRight,
    Home,
    End,
    /// Forward delete.
    Delete,
}

/// What Vim asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Save,
    Quit,
    ForceQuit,
    SaveQuit,
    /// Ctrl-W h / l / w: move to another side of a split window.
    FocusSide(Side),
    /// Ctrl-W v: split the window.
    SplitRight,
}

/// Where Ctrl-W moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    /// The other side (w, W, p: with two sides they're the same).
    Other,
}

/// The single edit that turns `old` into `new`: trims the common prefix and
/// suffix, kept on character boundaries.
pub fn diff_edit(old: &str, new: &str) -> (Range<usize>, String) {
    let mut pre = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(pre) || !new.is_char_boundary(pre) {
        pre -= 1;
    }
    let max_suf = old.len().min(new.len()) - pre;
    let mut suf = old.bytes().rev().zip(new.bytes().rev()).take(max_suf).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - suf) || !new.is_char_boundary(new.len() - suf) {
        suf -= 1;
    }
    (pre..old.len() - suf, new[pre..new.len() - suf].to_string())
}

#[cfg(test)]
mod tests {
    use super::diff_edit;

    #[test]
    fn diff_edit_finds_minimal_change() {
        assert_eq!(diff_edit("abc", "abXc"), (2..2, "X".into()));
        assert_eq!(diff_edit("a\nb", "a b"), (1..2, " ".into()));
        assert_eq!(diff_edit("éé", "é"), (2..4, "".into()));
    }
}
