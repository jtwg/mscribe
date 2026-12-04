//! Vim-style undo: one step per change.
//!
//! A change is one Normal-mode command (`dd`, `p`, `:%s/…`), or a command
//! that enters Insert mode together with everything typed until Esc
//! (`cwfoo<Esc>`, `ihello<Esc>`, `o…<Esc>`). The editor's own undo records
//! deletions and typing separately, so Vim mode keeps this history instead.

/// The document at one point in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    pub cursor: usize,
}

/// Most steps kept; older ones are dropped.
const LIMIT: usize = 1000;

#[derive(Default)]
pub struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

/// Whether a key that took the mode from `before` to `after` (and maybe
/// edited the text) starts a new change. Typing inside Insert mode joins
/// the change that entered it.
pub fn starts_change(before: super::Mode, after: super::Mode, edited: bool) -> bool {
    before != super::Mode::Insert && (edited || after == super::Mode::Insert)
}

impl History {
    /// Remember the document as it was before a change.
    pub fn record(&mut self, text: &str, cursor: usize) {
        self.undo.push(Snapshot { text: text.to_owned(), cursor });
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Step back `count` changes from `current`. Returns the text to show,
    /// with the cursor where it changed, or `None` if there is nothing to
    /// undo. Changes that left the text as it was (e.g. `i<Esc>`) are skipped.
    pub fn undo(&mut self, current: &str, cursor: usize, count: usize) -> Option<Snapshot> {
        Self::step(&mut self.undo, &mut self.redo, current, cursor, count)
    }

    /// Step forward `count` undone changes.
    pub fn redo(&mut self, current: &str, cursor: usize, count: usize) -> Option<Snapshot> {
        Self::step(&mut self.redo, &mut self.undo, current, cursor, count)
    }

    fn step(
        from: &mut Vec<Snapshot>,
        to: &mut Vec<Snapshot>,
        current: &str,
        cursor: usize,
        count: usize,
    ) -> Option<Snapshot> {
        let mut now = Snapshot { text: current.to_owned(), cursor };
        let mut moved = false;
        for _ in 0..count.max(1) {
            // Skip no-op steps.
            while from.last().is_some_and(|s| s.text == now.text) {
                from.pop();
            }
            let Some(prev) = from.pop() else { break };
            to.push(std::mem::replace(&mut now, prev));
            moved = true;
        }
        if !moved {
            return None;
        }
        // Like Vim, put the cursor where the text changed.
        let (range, _) = super::diff_edit(current, &now.text);
        now.cursor = range.start.min(now.text.len());
        Some(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vim::Mode;

    #[test]
    fn boundaries() {
        assert!(starts_change(Mode::Normal, Mode::Normal, true)); // dd
        assert!(!starts_change(Mode::Normal, Mode::Normal, false)); // j
        assert!(starts_change(Mode::Normal, Mode::Insert, false)); // i
        assert!(starts_change(Mode::Normal, Mode::Insert, true)); // cw, o
        assert!(starts_change(Mode::Visual, Mode::Normal, true)); // vd
        assert!(!starts_change(Mode::Insert, Mode::Normal, false)); // Esc
        assert!(!starts_change(Mode::Insert, Mode::Insert, true));
    }

    #[test]
    fn undo_redo_with_counts_and_no_ops() {
        let mut h = History::default();
        h.record("a", 0);
        h.record("ab", 1);
        h.record("ab", 1); // i<Esc>: nothing changed
        h.record("abc", 2);
        let s = h.undo("abcd", 3, 1).unwrap();
        assert_eq!((s.text.as_str(), s.cursor), ("abc", 3), "cursor goes to the change");
        let s = h.undo(&s.text, s.cursor, 2).unwrap();
        assert_eq!(s.text, "a", "the no-op step is skipped");
        assert!(h.undo(&s.text, s.cursor, 1).is_none());
        let s = h.redo("a", 0, 3).unwrap();
        assert_eq!(s.text, "abcd");
        assert!(h.redo(&s.text, s.cursor, 1).is_none());
    }

    #[test]
    fn a_new_change_clears_redo() {
        let mut h = History::default();
        h.record("a", 0);
        let s = h.undo("ab", 1, 1).unwrap();
        h.record(&s.text, s.cursor);
        assert!(h.redo("ax", 1, 1).is_none());
    }
}
