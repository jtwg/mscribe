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

/// Whether a save may write the file, judged from what's there just before.
#[derive(Debug, PartialEq, Eq)]
pub enum BeforeSave {
    /// Nothing there, mscribe's own last version, or the editor's text.
    Write,
    /// Another app changed it, and mscribe hasn't caught up yet.
    Changed,
    /// It's there but can't be read as text, so it can't be checked.
    Unreadable(String),
}

/// Check the file before saving over it. `on_disk` is the result of reading
/// it now; `last_known` is the text mscribe last loaded or saved (`None`
/// for a document never saved, or whose file was deleted: the save panel,
/// or the "Save to Recreate" button, has already asked).
pub fn before_save(on_disk: std::io::Result<Vec<u8>>, last_known: Option<&str>, editor: &str) -> BeforeSave {
    let bytes = match on_disk {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BeforeSave::Write,
        Err(e) => return BeforeSave::Unreadable(e.to_string()),
    };
    let Some(last_known) = last_known else { return BeforeSave::Write };
    match String::from_utf8(bytes) {
        Ok(disk) if disk == last_known || disk == editor => BeforeSave::Write,
        Ok(_) => BeforeSave::Changed,
        Err(_) => BeforeSave::Unreadable("it isn't UTF-8 text any more".into()),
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
    fn before_saving() {
        use std::io::{Error, ErrorKind};
        let read = |s: &str| Ok(s.as_bytes().to_vec());
        assert_eq!(before_save(read("a"), Some("a"), "a + mine"), BeforeSave::Write, "as we left it");
        assert_eq!(before_save(read("b"), Some("a"), "b"), BeforeSave::Write, "already the same");
        assert_eq!(before_save(read("theirs"), Some("a"), "a + mine"), BeforeSave::Changed);
        assert_eq!(before_save(read("theirs"), Some("a"), "a"), BeforeSave::Changed, "even with no edits");
        assert_eq!(before_save(Err(Error::from(ErrorKind::NotFound)), Some("a"), "a"), BeforeSave::Write);
        assert_eq!(before_save(read("anything"), None, "new"), BeforeSave::Write, "Save As or recreate asked");
        assert!(matches!(
            before_save(Err(Error::from(ErrorKind::PermissionDenied)), Some("a"), "a"),
            BeforeSave::Unreadable(_)
        ));
        assert!(matches!(before_save(Ok(vec![0xE9]), Some("a"), "a"), BeforeSave::Unreadable(_)));
    }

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
