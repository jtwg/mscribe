//! Keeping access to the files and folders the user chose, across launches.
//!
//! In the App Sandbox, mscribe can read a folder or file only because the
//! user chose it (an Open panel, a drop, Finder), and only until it quits.
//! A security-scoped bookmark (crates/mscribe-bookmarks) keeps that choice:
//! one is saved for each sidebar folder and each file opened from outside
//! them, in `bookmarks.json`, and at launch they're resolved, before any
//! folder is scanned or window reopened, and their access kept until quit.
//!
//! Outside the sandbox (building from source) all this is harmless: the
//! bookmarks work, they just aren't needed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use mscribe_bookmarks::Access;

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
    if s.len() % 2 != 0 {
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

/// At launch, before any window: regain access to everything bookmarked.
/// Returns the paths that were renamed or moved since (old, new), so the
/// sidebar and the session can follow them.
pub fn restore(cx: &mut App) -> Vec<(PathBuf, PathBuf)> {
    let mut store = AccessStore::default();
    let mut moved = Vec::new();
    let mut changed = false;
    for (path, bookmark) in load() {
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
            // Gone, or no longer allowed: forget it.
            Err(_) => changed = true,
        }
    }
    if changed {
        save(&store.bookmarks);
    }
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
    use super::{from_hex, to_hex};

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
