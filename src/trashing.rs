//! Moving files and folders to the Trash, putting them back (⌘Z), and
//! counting what's in a folder before it goes.

use std::path::{Path, PathBuf};

use objc2_foundation::{NSFileManager, NSString, NSURL};

/// The folders macOS keeps in a home folder and protects from being deleted
/// (an "everyone deny delete" access rule on each): Finder won't trash them.
const PROTECTED_IN_HOME: &[&str] =
    &["Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public", "Sites"];

/// File flags that mean macOS protects an item: system protection
/// (`restricted`, as on Safari), can't be removed (`sunlnk`, as on /Users),
/// locked, or append-only, by the system or the user.
const PROTECTED_FLAGS: u32 = 0x0008_0000 // SF_RESTRICTED
    | 0x0010_0000 // SF_NOUNLINK
    | 0x0002_0000 // SF_IMMUTABLE
    | 0x0004_0000 // SF_APPEND
    | 0x0000_0002 // UF_IMMUTABLE
    | 0x0000_0004; // UF_APPEND

/// Whether to offer Move to Trash for `path`, as Finder does: only if macOS
/// lets the user delete it (so not /, /Users, /Applications or a home
/// folder), it isn't a folder macOS keeps in a home folder (Documents,
/// Desktop, Library…), and it isn't protected or locked (Safari and other
/// system apps).
pub fn can_trash(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    let Ok(meta) = path.symlink_metadata() else { return false };
    if meta.st_flags() & PROTECTED_FLAGS != 0 || is_home_or_its_own(path) {
        return false;
    }
    objc2::rc::autoreleasepool(|_| {
        NSFileManager::defaultManager().isDeletableFileAtPath(&NSString::from_str(&path.to_string_lossy()))
    })
}

/// /Users/NAME, or one of the folders macOS keeps in it.
fn is_home_or_its_own(path: &Path) -> bool {
    use std::path::Component::{Normal, RootDir};
    let parts: Vec<_> = path.components().collect();
    match parts.as_slice() {
        [RootDir, Normal(users), Normal(_)] => *users == "Users",
        [RootDir, Normal(users), Normal(_), Normal(own)] => {
            *users == "Users" && PROTECTED_IN_HOME.iter().any(|p| *own == *p)
        }
        _ => false,
    }
}

/// Move `path` to the Trash; where it went, to put it back. It's macOS's
/// file manager that moves it: no permission is needed, in the App Store
/// sandbox too (Finder, which would offer Put Back, needs permission to be
/// controlled).
pub fn move_to_trash(path: &Path) -> Result<PathBuf, String> {
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_file_path(path).ok_or("not a file path")?;
        let mut resulting = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
            .map_err(|e| e.localizedDescription().to_string())?;
        resulting.and_then(|u| u.to_file_path()).ok_or_else(|| "macOS didn't say where it went".to_string())
    })
}

/// Move `trashed` back from the Trash to `original`, unless something else
/// is there now (it's never replaced).
pub fn put_back(trashed: &Path, original: &Path) -> Result<(), String> {
    if original.symlink_metadata().is_ok() {
        return Err(format!("something else is at {} now", original.display()));
    }
    if trashed.symlink_metadata().is_err() {
        return Err("it's no longer in the Trash".into());
    }
    objc2::rc::autoreleasepool(|_| {
        let from = NSURL::from_file_path(trashed).ok_or("not a file path")?;
        let to = NSURL::from_file_path(original).ok_or("not a file path")?;
        NSFileManager::defaultManager()
            .moveItemAtURL_toURL_error(&from, &to)
            .map_err(|e| e.localizedDescription().to_string())
    })
}

/// What a folder holds, all the way down, hidden files included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub files: u64,
    pub folders: u64,
    /// Counting stopped at `limit` items: there are more.
    pub more: bool,
    /// Some of it couldn't be read, so there may be more.
    pub unreadable: bool,
}

/// Count what's inside `dir`, through every subfolder, hidden files
/// included. Links count as files and aren't followed. Stops after `limit`
/// items.
pub fn count_contents(dir: &Path, limit: u64) -> Contents {
    let mut c = Contents::default();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(folder) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            c.unreadable = true;
            continue;
        };
        for entry in entries {
            if c.files + c.folders >= limit {
                c.more = true;
                return c;
            }
            let Ok(entry) = entry else {
                c.unreadable = true;
                continue;
            };
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    c.folders += 1;
                    todo.push(entry.path());
                }
                Ok(_) => c.files += 1,
                Err(_) => c.unreadable = true,
            }
        }
    }
    c
}

/// The confirmation's detail for trashing a folder with `c` in it.
pub fn describe_contents(c: &Contents) -> String {
    let n = |count: u64, one: &str, many: &str| {
        if count == 1 { format!("1 {one}") } else { format!("{} {many}", thousands(count)) }
    };
    let what = match (c.files, c.folders) {
        (0, 0) if !c.unreadable => return "It's empty.".into(),
        (0, 0) => "nothing mscribe can read".to_string(),
        (files, 0) => n(files, "file", "files"),
        (0, folders) => format!("no files, but {}", n(folders, "folder", "folders")),
        (files, folders) => format!("{} in {}", n(files, "file", "files"), n(folders, "folder", "folders")),
    };
    let more = if c.more { "more than " } else { "" };
    let unsure = if c.unreadable && !c.more { " (and possibly more it can't read)" } else { "" };
    format!("It contains {more}{what}{unsure}, hidden files included.")
}

/// 1234567 as "1,234,567".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mscribe-trashing-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn counts_everything_hidden_files_included() {
        let dir = temp("count");
        std::fs::write(dir.join("notes.md"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        std::fs::write(dir.join("photo.jpg"), "").unwrap();
        std::fs::create_dir_all(dir.join("sub/.git")).unwrap();
        std::fs::write(dir.join("sub/.git/config"), "").unwrap();
        std::os::unix::fs::symlink("/", dir.join("link")).unwrap();
        let c = count_contents(&dir, 1000);
        assert_eq!(c, Contents { files: 5, folders: 2, more: false, unreadable: false }, "the link counts, unfollowed");
        assert_eq!(describe_contents(&c), "It contains 5 files in 2 folders, hidden files included.");
        let c = count_contents(&dir, 3);
        assert!(c.more);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn describes_contents() {
        let d = |files, folders, more| describe_contents(&Contents { files, folders, more, unreadable: false });
        assert_eq!(d(0, 0, false), "It's empty.");
        assert_eq!(d(1, 0, false), "It contains 1 file, hidden files included.");
        assert_eq!(d(0, 3, false), "It contains no files, but 3 folders, hidden files included.");
        assert_eq!(d(1234, 1, false), "It contains 1,234 files in 1 folder, hidden files included.");
        assert_eq!(d(100000, 20, true), "It contains more than 100,000 files in 20 folders, hidden files included.");
    }

    /// Read-only: nothing here is moved.
    #[test]
    fn only_what_finder_would_trash() {
        for protected in ["/", "/Users", "/Applications", "/System", "/Library"] {
            assert!(!can_trash(Path::new(protected)), "{protected}");
        }
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        assert!(!can_trash(&home), "the home folder");
        for own in PROTECTED_IN_HOME {
            assert!(!can_trash(&home.join(own)), "{own}");
        }
        if Path::new("/Applications/Safari.app").exists() {
            assert!(!can_trash(Path::new("/Applications/Safari.app")), "a system app");
        }
        assert!(!can_trash(Path::new("/nonexistent/mscribe")));
        // Ordinary files and folders can go.
        let dir = temp("can");
        std::fs::write(dir.join("note.md"), "").unwrap();
        std::fs::create_dir(dir.join("folder")).unwrap();
        assert!(can_trash(&dir.join("note.md")));
        assert!(can_trash(&dir.join("folder")));
        // A folder with a protected name elsewhere is ordinary.
        std::fs::create_dir(dir.join("Documents")).unwrap();
        assert!(can_trash(&dir.join("Documents")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    /// Uses the real Trash: the file goes there and comes straight back.
    #[test]
    fn to_the_trash_and_back() {
        let dir = temp("roundtrip");
        let file = dir.join("doc.md");
        std::fs::write(&file, "keep me").unwrap();
        let trashed = move_to_trash(&file).unwrap();
        assert!(!file.exists());
        assert!(trashed.exists(), "{}", trashed.display());
        // Not over something new in its place.
        std::fs::write(&file, "new").unwrap();
        assert!(put_back(&trashed, &file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        std::fs::remove_file(&file).unwrap();
        put_back(&trashed, &file).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep me");
        assert!(!trashed.exists());
        // A folder, with what's in it.
        let folder = dir.join("folder");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("sub/.hidden"), "x").unwrap();
        let trashed = move_to_trash(&folder).unwrap();
        put_back(&trashed, &folder).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("sub/.hidden")).unwrap(), "x");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
