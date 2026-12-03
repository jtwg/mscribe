//! What to do when the open file changes on disk.

/// The outcome of checking the open file after a change notification.
#[derive(Debug, PartialEq, Eq)]
pub enum DiskAction {
    /// Nothing new: our own save, a touch, or the same text we already have.
    Ignore,
    /// The editor already holds the new text; just remember it as saved.
    InSync,
    /// No unsaved edits: replace the editor's text with this.
    Reload(String),
    /// Unsaved edits and a different version on disk: ask.
    Conflict(String),
    /// The file is gone (deleted, moved, or renamed).
    Deleted,
}

/// Decide what to do. `on_disk` is the file's current text, `None` if it no
/// longer exists; `last_known` is the text as mscribe last loaded or saved it.
pub fn check(on_disk: Option<String>, last_known: &str, editor: &str) -> DiskAction {
    let Some(disk) = on_disk else { return DiskAction::Deleted };
    if disk == last_known {
        DiskAction::Ignore
    } else if disk == editor {
        DiskAction::InSync
    } else if editor == last_known {
        DiskAction::Reload(disk)
    } else {
        DiskAction::Conflict(disk)
    }
}

/// Where a position ends up after `old` is replaced by `new`: text before the
/// change keeps its place; text after it shifts by the change in length.
pub fn shift_position(pos: usize, old: &str, new: &str) -> usize {
    let (range, with) = crate::vim::diff_edit(old, new);
    let pos = pos.min(old.len());
    let shifted = if pos <= range.start {
        pos
    } else if pos >= range.end {
        pos - range.len() + with.len()
    } else {
        // Inside the changed region: keep the start of it.
        range.start
    };
    let mut p = shifted.min(new.len());
    while !new.is_char_boundary(p) {
        p -= 1;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions() {
        assert_eq!(check(Some("a".into()), "a", "a"), DiskAction::Ignore);
        assert_eq!(check(Some("a".into()), "a", "a + my edits"), DiskAction::Ignore, "our own file, unchanged");
        assert_eq!(check(Some("b".into()), "a", "b"), DiskAction::InSync);
        assert_eq!(check(Some("b".into()), "a", "a"), DiskAction::Reload("b".into()));
        assert_eq!(check(Some("b".into()), "a", "a + my edits"), DiskAction::Conflict("b".into()));
        assert_eq!(check(None, "a", "a"), DiskAction::Deleted);
    }

    #[test]
    fn positions_follow_the_change() {
        let old = "one\ntwo\nthree";
        let new = "one\nTWO!\nthree";
        assert_eq!(shift_position(2, old, new), 2, "before the change");
        assert_eq!(shift_position(old.len(), old, new), new.len(), "after the change");
        assert_eq!(shift_position(9, old, new), 10, "after the change, shifted");
        assert_eq!(shift_position(5, old, new), 4, "inside the change: its start");
        assert_eq!(shift_position(99, "abc", "ab"), 2, "clamped");
        assert_eq!(shift_position(3, "aéb", "é"), 0, "everything changed: start of the change");
        assert_eq!(shift_position(99, "xé", "xé"), 3, "clamped to the end, on a character boundary");
        assert_eq!(shift_position(5, "ab→c", "ab→cd"), 5, "multi-byte text before the change");
        assert_eq!(shift_position(4, "ab→c", "ab→c"), 2, "a position inside a character snaps to its start");
    }
}
