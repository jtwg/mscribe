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

/// The open file as it is on disk now.
#[derive(Debug, PartialEq, Eq)]
pub enum OnDisk {
    /// Not there (deleted, moved or renamed).
    Missing,
    Text(String),
    /// There, but not readable as text: another encoding, too large, not a
    /// plain file, or a read error. Holds a short reason.
    Unreadable(String),
}

/// Read the open file to compare it, with the limits opening a file has
/// (size, plain files only), so a huge file, a device or a pipe put in its
/// place can't hang or exhaust the app. Only a missing file is `Missing`:
/// any other failure is `Unreadable`, never taken for a deletion.
pub fn read(path: &std::path::Path) -> OnDisk {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OnDisk::Missing,
        Err(e) => OnDisk::Unreadable(e.to_string()),
        Ok(_) => match crate::library::read_text(path) {
            Ok(text) => OnDisk::Text(text),
            Err(reason) => OnDisk::Unreadable(reason),
        },
    }
}

/// Whether a save may write the file, judged from what's there just before.
#[derive(Debug, PartialEq, Eq)]
pub enum BeforeSave {
    /// Nothing there, mscribe's own last version, the editor's text, or
    /// the user already chose to replace it.
    Write,
    /// Another app's version, which mscribe hasn't caught up with.
    Changed(String),
    /// It's there but can't be read as text, so it can't be checked.
    Unreadable(String),
}

/// Check the file before saving over it. `last_known` is the text mscribe
/// last loaded or saved (`None` when it has none: a file deleted by another
/// app, so anything there now is someone else's). `replace_chosen`: the
/// user already chose to replace what's there (the save panel's Replace,
/// or Keep My Version on a file that can't be read).
pub fn before_save(on_disk: OnDisk, last_known: Option<&str>, editor: &str, replace_chosen: bool) -> BeforeSave {
    match on_disk {
        OnDisk::Missing => BeforeSave::Write,
        _ if replace_chosen => BeforeSave::Write,
        OnDisk::Unreadable(reason) => BeforeSave::Unreadable(reason),
        OnDisk::Text(disk) if Some(disk.as_str()) == last_known || disk == editor => BeforeSave::Write,
        OnDisk::Text(disk) => BeforeSave::Changed(disk),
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
        let text = |s: &str| OnDisk::Text(s.into());
        let unreadable = || OnDisk::Unreadable("it isn't UTF-8 text".into());
        assert_eq!(before_save(text("a"), Some("a"), "a + mine", false), BeforeSave::Write, "as we left it");
        assert_eq!(before_save(text("b"), Some("a"), "b", false), BeforeSave::Write, "already the same");
        assert_eq!(before_save(text("theirs"), Some("a"), "mine", false), BeforeSave::Changed("theirs".into()));
        assert_eq!(before_save(text("theirs"), Some("a"), "a", false), BeforeSave::Changed("theirs".into()));
        assert_eq!(before_save(OnDisk::Missing, Some("a"), "a", false), BeforeSave::Write, "recreate");
        assert_eq!(before_save(OnDisk::Missing, None, "a", false), BeforeSave::Write);
        // Deleted, then something else put there: not ours to overwrite.
        assert_eq!(before_save(text("new"), None, "mine", false), BeforeSave::Changed("new".into()));
        assert_eq!(before_save(text(""), None, "mine", false), BeforeSave::Changed("".into()));
        assert!(matches!(before_save(unreadable(), Some("a"), "a", false), BeforeSave::Unreadable(_)));
        assert!(matches!(before_save(unreadable(), None, "a", false), BeforeSave::Unreadable(_)));
        // Chosen: Replace in the save panel, Keep My Version.
        assert_eq!(before_save(text("theirs"), None, "mine", true), BeforeSave::Write);
        assert_eq!(before_save(unreadable(), Some("a"), "mine", true), BeforeSave::Write);
    }

    #[test]
    fn reading_tells_missing_from_unreadable() {
        let dir = std::env::temp_dir().join(format!("mscribe-disk-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir.join("gone.md")), OnDisk::Missing);
        std::fs::write(dir.join("utf16.md"), [0xFF, 0xFE, b'h', 0, b'i', 0]).unwrap();
        assert!(matches!(read(&dir.join("utf16.md")), OnDisk::Unreadable(_)), "another encoding isn't a deletion");
        assert!(matches!(read(&dir), OnDisk::Unreadable(_)), "a folder in its place");
        std::fs::write(dir.join("ok.md"), "hi").unwrap();
        assert_eq!(read(&dir.join("ok.md")), OnDisk::Text("hi".into()));
        std::fs::remove_dir_all(&dir).unwrap();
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
