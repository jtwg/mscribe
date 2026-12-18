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

/// Which version of a file this is: where it is on the drive, its size and
/// when it was last changed. Any rewrite changes at least one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        Self { dev: meta.dev(), ino: meta.ino(), len: meta.len(), modified: meta.modified().ok() }
    }
}

/// What the user chose to replace, whatever the file holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Replace {
    #[default]
    Nothing,
    /// Whatever is there (the save panel asked about it).
    Anything,
    /// This version only (Keep My Version on a file that can't be read):
    /// rewritten again, it's asked about again.
    Version(Stamp),
}

/// Read the open file to compare it, with the limits opening a file has
/// (size, plain files only), so a huge file, a device or a pipe put in its
/// place can't hang or exhaust the app. Only a missing file is `Missing`:
/// any other failure is `Unreadable`, never taken for a deletion.
/// The stamp is the file's version as read (`None` when it couldn't be had).
pub fn read(path: &std::path::Path) -> (OnDisk, Option<Stamp>) {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (OnDisk::Missing, None),
        Err(e) => (OnDisk::Unreadable(e.to_string()), None),
        Ok(meta) => {
            let read = match crate::library::read_text(path) {
                Ok(text) => OnDisk::Text(text),
                Err(reason) => OnDisk::Unreadable(reason),
            };
            (read, Some(Stamp::of(&meta)))
        }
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
    /// It's there but can't be read as text, so it can't be checked; with
    /// the version it is, if that could be had.
    Unreadable(String, Option<Stamp>),
}

/// Check the file before saving over it. `last_known` is the text mscribe
/// last loaded or saved (`None` when it has none: a file deleted by another
/// app, so anything there now is someone else's). `chosen`: what the user
/// already chose to replace (the save panel's Replace, or Keep My Version
/// on a file that can't be read), against `stamp`, the version there now.
pub fn before_save(
    (on_disk, stamp): (OnDisk, Option<Stamp>),
    last_known: Option<&str>,
    editor: &str,
    chosen: &Replace,
) -> BeforeSave {
    match on_disk {
        OnDisk::Missing => BeforeSave::Write,
        _ if chosen.covers(stamp.as_ref()) => BeforeSave::Write,
        OnDisk::Unreadable(reason) => BeforeSave::Unreadable(reason, stamp),
        OnDisk::Text(disk) if Some(disk.as_str()) == last_known || disk == editor => BeforeSave::Write,
        OnDisk::Text(disk) => BeforeSave::Changed(disk),
    }
}

impl Replace {
    /// Whether the choice covers the file as it is now (`stamp`).
    pub fn covers(&self, stamp: Option<&Stamp>) -> bool {
        match self {
            Replace::Nothing => false,
            Replace::Anything => true,
            Replace::Version(chosen) => stamp == Some(chosen),
        }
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
        let stamp = |len| Stamp { dev: 1, ino: 2, len, modified: None };
        let text = |s: &str| (OnDisk::Text(s.into()), Some(stamp(s.len() as u64)));
        let unreadable = |len| (OnDisk::Unreadable("it isn't UTF-8 text".into()), Some(stamp(len)));
        let none = &Replace::Nothing;
        assert_eq!(before_save(text("a"), Some("a"), "a + mine", none), BeforeSave::Write, "as we left it");
        assert_eq!(before_save(text("b"), Some("a"), "b", none), BeforeSave::Write, "already the same");
        assert_eq!(before_save(text("theirs"), Some("a"), "mine", none), BeforeSave::Changed("theirs".into()));
        assert_eq!(before_save(text("theirs"), Some("a"), "a", none), BeforeSave::Changed("theirs".into()));
        assert_eq!(before_save((OnDisk::Missing, None), Some("a"), "a", none), BeforeSave::Write, "recreate");
        assert_eq!(before_save((OnDisk::Missing, None), None, "a", none), BeforeSave::Write);
        // Deleted, then something else put there: not ours to overwrite.
        assert_eq!(before_save(text("new"), None, "mine", none), BeforeSave::Changed("new".into()));
        assert_eq!(before_save(text(""), None, "mine", none), BeforeSave::Changed("".into()));
        assert!(matches!(before_save(unreadable(4), Some("a"), "a", none), BeforeSave::Unreadable(..)));
        assert!(matches!(before_save(unreadable(4), None, "a", none), BeforeSave::Unreadable(..)));
        // Replace in the save panel: whatever is there.
        assert_eq!(before_save(text("theirs"), None, "mine", &Replace::Anything), BeforeSave::Write);
        // Keep My Version: the version that was seen, and no other.
        let kept = &Replace::Version(stamp(4));
        assert_eq!(before_save(unreadable(4), Some("a"), "mine", kept), BeforeSave::Write);
        assert!(matches!(before_save(unreadable(9), Some("a"), "mine", kept), BeforeSave::Unreadable(..)), "rewritten");
        assert!(matches!(
            before_save((OnDisk::Unreadable("denied".into()), None), Some("a"), "mine", kept),
            BeforeSave::Unreadable(..)
        ));
    }

    #[test]
    fn reading_tells_missing_from_unreadable() {
        let dir = std::env::temp_dir().join(format!("mscribe-disk-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let read = |p: &std::path::Path| read(p).0;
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
