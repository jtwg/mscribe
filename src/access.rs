//! Keeping access to the files and folders the user chose, across launches.
//!
//! In the App Sandbox, mscribe can read a folder or file only because the
//! user chose it (an Open panel, a drop, Finder), and only until it quits.
//! A security-scoped bookmark (crates/mscribe-bookmarks) keeps that choice:
//! one is saved for each sidebar folder and each file opened from outside
//! them, in `bookmarks.json`, and at launch they're resolved, before any
//! folder is scanned or window reopened, and their access kept until quit,
//! or until the folder is removed from the sidebar.
//!
//! Launch never waits long for them (security review #16): they're first
//! located on background threads (one per volume), without mounting or asking the
//! user, for at most [`LOCATE_WAIT`]. One that can't be reached now (a
//! server or drive that isn't connected) is kept for next time, and its
//! folder shows as missing meanwhile.
//!
//! Outside the sandbox (building from source) all this is harmless: the
//! bookmarks work, they just aren't needed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Global};
use mscribe_bookmarks::{Access, Location};

use crate::settings::app_dir;

/// The saved bookmarks, and access to what they point at.
#[derive(Default)]
pub struct AccessStore {
    /// By path, the bookmark's bytes.
    bookmarks: BTreeMap<PathBuf, Vec<u8>>,
    /// Kept until quit: dropping one ends its access.
    active: Vec<Access>,
}

impl Global for AccessStore {}

fn path() -> PathBuf {
    app_dir().join("bookmarks.json")
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn load() -> BTreeMap<PathBuf, Vec<u8>> {
    let Ok(text) = std::fs::read_to_string(path()) else { return BTreeMap::new() };
    let Ok(map) = serde_json::from_str::<BTreeMap<PathBuf, String>>(&text) else { return BTreeMap::new() };
    map.into_iter().filter_map(|(p, hex)| Some((p, from_hex(&hex)?))).collect()
}

fn save(bookmarks: &BTreeMap<PathBuf, Vec<u8>>) {
    let map: BTreeMap<&PathBuf, String> = bookmarks.iter().map(|(p, b)| (p, to_hex(b))).collect();
    let Ok(text) = serde_json::to_string_pretty(&map) else { return };
    let _ = std::fs::create_dir_all(app_dir());
    if let Err(err) = crate::fsutil::write_atomic(&path(), text.as_bytes()) {
        eprintln!("mscribe: couldn't save folder access: {err}");
    }
}

/// The longest launch waits for bookmarks to be located.
pub const LOCATE_WAIT: Duration = Duration::from_secs(2);

/// The volume `path` was on, as far as its path tells: bookmarks on the
/// same volume are looked up one after another, and different volumes in
/// parallel, so one server that's slow to answer can't hold up the rest.
/// Each cloud provider (Dropbox, Google Drive, OneDrive and others, under
/// `~/Library/CloudStorage`) and iCloud Drive (`~/Library/Mobile Documents`)
/// counts as a volume of its own.
fn volume_of(path: &Path) -> PathBuf {
    let parts: Vec<_> = path.components().collect();
    let name = |i: usize| parts.get(i).and_then(|c| c.as_os_str().to_str());
    if let Some("Volumes" | "net" | "Network") = name(1) {
        return parts.iter().take(3).collect();
    }
    // A home folder's Library, wherever the home folder is.
    if let Some(i) = (0..parts.len()).find(|&i| name(i) == Some("Library")) {
        match name(i + 1) {
            Some("CloudStorage") => return parts.iter().take(i + 3).collect(),
            Some("Mobile Documents") => return parts.iter().take(i + 2).collect(),
            _ => {}
        }
    }
    PathBuf::from("/")
}

/// Where each bookmark points now, found on background threads (one per
/// volume). Those that fail, or aren't found within `wait`, are missing
/// from the result.
fn locate_all(bookmarks: &BTreeMap<PathBuf, Vec<u8>>, wait: Duration) -> BTreeMap<PathBuf, Location> {
    let mut by_volume: BTreeMap<PathBuf, Vec<(PathBuf, Vec<u8>)>> = BTreeMap::new();
    for (path, bookmark) in bookmarks {
        by_volume.entry(volume_of(path)).or_default().push((path.clone(), bookmark.clone()));
    }
    let (tx, rx) = mpsc::channel();
    for (_, work) in by_volume {
        let tx = tx.clone();
        // Left running if it's slow; it stops at its next send once nobody's
        // listening.
        std::thread::spawn(move || {
            for (path, bookmark) in work {
                if tx.send((path, mscribe_bookmarks::locate(&bookmark).ok())).is_err() {
                    return;
                }
            }
        });
    }
    drop(tx);
    let deadline = Instant::now() + wait;
    let mut found = BTreeMap::new();
    for _ in 0..bookmarks.len() {
        let Ok((path, location)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else { break };
        if let Some(location) = location {
            found.insert(path, location);
        }
    }
    found
}

/// Whether `path` is in a Trash: the user threw it away, so it isn't
/// followed there (security review #18).
pub fn in_trash(path: &Path) -> bool {
    path.components().any(|c| matches!(c.as_os_str().to_str(), Some(".Trash" | ".Trashes")))
}

/// At launch, before any window: regain access to what's `wanted` (the
/// sidebar folders and the files that will reopen) and forget the other
/// bookmarks, left from a session that didn't quit cleanly. Returns the
/// paths that were renamed or moved since (old, new), so the sidebar and
/// the session can follow them.
pub fn restore(wanted: &BTreeSet<PathBuf>, cx: &mut App) -> Vec<(PathBuf, PathBuf)> {
    let mut store = AccessStore::default();
    let mut moved = Vec::new();
    let mut saved = load();
    let before = saved.len();
    saved.retain(|p, _| wanted.contains(p));
    let mut changed = saved.len() != before;
    let located = locate_all(&saved, LOCATE_WAIT);
    for (path, bookmark) in saved {
        let Some(location) = located.get(&path) else {
            // Can't be reached now (or not quickly): keep it for next time.
            store.bookmarks.insert(path, bookmark);
            continue;
        };
        if in_trash(&location.path) {
            // Thrown away: forget it, and leave the folder or tab missing.
            changed = true;
            continue;
        }
        // It was just found, so this is quick.
        match mscribe_bookmarks::resolve(&bookmark) {
            Ok(access) => {
                let now = access.path().to_path_buf();
                // Moved, or stale: make it again for where it is now.
                let renewed =
                    (now != path || access.is_stale()).then(|| mscribe_bookmarks::create(&now).ok()).flatten();
                if now != path {
                    moved.push((path.clone(), now.clone()));
                }
                changed |= renewed.is_some() || now != path;
                store.bookmarks.insert(now, renewed.unwrap_or(bookmark));
                store.active.push(access);
            }
            // Not allowed now: keep it, in case it is next time.
            Err(err) => {
                eprintln!("mscribe: no access to {} now: {err}", path.display());
                store.bookmarks.insert(path, bookmark);
            }
        }
    }
    if changed {
        save(&store.bookmarks);
    }
    eprintln!("mscribe: access regained to {} of {} bookmarked items", store.active.len(), store.bookmarks.len());
    cx.set_global(store);
    moved
}

/// Remember access to `path`, a folder or file the user just chose (so the
/// app can reach it now). Already remembered: nothing to do.
pub fn remember(path: &Path, cx: &mut App) {
    if cx.try_global::<AccessStore>().is_some_and(|s| s.bookmarks.contains_key(path)) {
        return;
    }
    let Ok(bookmark) = mscribe_bookmarks::create(path) else { return };
    let store = cx.default_global::<AccessStore>();
    store.bookmarks.insert(path.to_path_buf(), bookmark);
    save(&store.bookmarks);
}

/// Forget `path` (a folder removed from the sidebar): its bookmark goes,
/// and access to it ends now (security review #17).
pub fn forget(path: &Path, cx: &mut App) {
    let store = cx.default_global::<AccessStore>();
    if store.forget(path) {
        save(&store.bookmarks);
    }
}

/// Forget every bookmark and end all access (Reset mscribe…). Returns
/// why the saved bookmarks couldn't be deleted, if they couldn't.
pub fn forget_all(cx: &mut App) -> Option<String> {
    let store = cx.default_global::<AccessStore>();
    store.active.clear();
    store.bookmarks.clear();
    crate::fsutil::remove_if_present(&path()).err()
}

impl AccessStore {
    /// Drop the bookmark and any access for `path`. Returns whether a
    /// bookmark was dropped.
    fn forget(&mut self, path: &Path) -> bool {
        self.active.retain(|a| a.path() != path);
        self.bookmarks.remove(path).is_some()
    }
}

/// Keep only the bookmarks for `keep` (the sidebar folders and the files
/// that will reopen), as mscribe quits, so they don't pile up.
pub fn keep_only(keep: &[PathBuf], cx: &mut App) {
    let store = cx.default_global::<AccessStore>();
    let before = store.bookmarks.len();
    store.bookmarks.retain(|p, _| keep.contains(p));
    if store.bookmarks.len() != before {
        save(&store.bookmarks);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::time::Duration;

    use super::{AccessStore, from_hex, in_trash, locate_all, to_hex, volume_of};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mscribe-access-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn forgetting_a_folder_drops_its_bookmark_and_access() {
        let (a, b) = (temp("forget-a"), temp("forget-b"));
        let mut store = AccessStore::default();
        for dir in [&a, &b] {
            let bookmark = mscribe_bookmarks::create(dir).unwrap();
            store.active.push(mscribe_bookmarks::resolve(&bookmark).unwrap());
            store.bookmarks.insert(dir.clone(), bookmark);
        }
        assert!(store.forget(&a));
        assert!(!store.bookmarks.contains_key(&a));
        assert!(store.active.iter().all(|x| x.path() != a), "access to it ended");
        assert_eq!(store.active.len(), 1, "the other folder keeps its access");
        assert!(!store.forget(&a), "already forgotten");
        for dir in [a, b] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn locating_keeps_what_it_finds_and_skips_the_rest() {
        let dir = temp("locate-all");
        let mut saved = BTreeMap::new();
        saved.insert(dir.clone(), mscribe_bookmarks::create(&dir).unwrap());
        saved.insert("/junk".into(), b"not a bookmark".to_vec());
        let found = locate_all(&saved, Duration::from_secs(5));
        assert_eq!(found.len(), 1);
        assert_eq!(found[&dir].path, dir);
        // Nothing waits past the deadline (here, none at all).
        assert!(locate_all(&saved, Duration::ZERO).len() <= 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_volume_is_looked_up_separately() {
        assert_eq!(volume_of(Path::new("/Volumes/Share/notes/a.md")), Path::new("/Volumes/Share"));
        assert_eq!(volume_of(Path::new("/net/nas/home/a.md")), Path::new("/net/nas"));
        assert_eq!(volume_of(Path::new("/Users/me/Notes")), Path::new("/"));
        assert_eq!(volume_of(Path::new("/Volumes")), Path::new("/Volumes"));
        assert_eq!(
            volume_of(Path::new("/Users/me/Library/CloudStorage/Dropbox/Notes/a.md")),
            Path::new("/Users/me/Library/CloudStorage/Dropbox")
        );
        assert_eq!(
            volume_of(Path::new("/Users/me/Library/CloudStorage/GoogleDrive-me@example.com/My Drive")),
            Path::new("/Users/me/Library/CloudStorage/GoogleDrive-me@example.com")
        );
        assert_eq!(
            volume_of(Path::new("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.md")),
            Path::new("/Users/me/Library/Mobile Documents")
        );
        assert_eq!(volume_of(Path::new("/Users/me/Library/Application Support/x")), Path::new("/"));
    }

    #[test]
    fn the_trash_is_recognised() {
        assert!(in_trash(Path::new("/Users/me/.Trash/Notes")));
        assert!(in_trash(Path::new("/Volumes/Disk/.Trashes/501/Notes/a.md")));
        assert!(!in_trash(Path::new("/Users/me/Documents/Notes")));
        assert!(!in_trash(Path::new("/Users/me/Trash talk/a.md")));
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        let bytes = vec![0, 1, 0x7f, 0x80, 0xff];
        assert_eq!(to_hex(&bytes), "00017f80ff");
        assert_eq!(from_hex(&to_hex(&bytes)), Some(bytes));
        assert_eq!(from_hex("abc"), None, "odd length");
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("é1"), None, "not ASCII");
    }
}
