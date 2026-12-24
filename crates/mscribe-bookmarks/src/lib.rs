//! Security-scoped bookmarks: how a sandboxed Mac app keeps access to files
//! and folders the user chose (in an Open panel, by dropping them on the
//! app, or opening them from Finder) after it quits and relaunches.
//!
//! - [`create`] makes a bookmark for something the app can reach now.
//! - [`locate`] finds where a saved bookmark points now, without gaining
//!   access; it can run on any thread.
//! - [`resolve`] turns a saved bookmark back into a path, with access: an
//!   [`Access`] guard that keeps it reachable until it's dropped.
//!
//! Neither mounts a disconnected volume or shows anything on screen: a
//! bookmark to a server or drive that isn't connected fails quickly.
//!
//! This is the only `unsafe` code in mscribe, but for the App Store
//! version's tips (mscribe-store). macOS's Foundation API for this has no
//! safe Rust binding, so the three calls that need it are here,
//! each with the reason it's sound, and the app keeps
//! `#![forbid(unsafe_code)]`.

#![deny(unsafe_op_in_unsafe_fn, missing_docs)]

use std::fmt;
use std::path::{Path, PathBuf};

/// Why a bookmark couldn't be made or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSData, NSString, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions};

    pub fn create(path: &Path) -> Result<Vec<u8>, Error> {
        let path = path.to_str().ok_or_else(|| Error("the path isn't valid UTF-8".into()))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let data = url
            .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
                NSURLBookmarkCreationOptions::WithSecurityScope,
                None,
                None,
            )
            .map_err(|e| Error(e.localizedDescription().to_string()))?;
        Ok(data.to_vec())
    }

    /// Access to a bookmarked file or folder, until dropped.
    pub struct Access {
        url: Retained<NSURL>,
        path: PathBuf,
        stale: bool,
    }

    /// Resolve `bookmark`, never mounting a volume or showing UI (security
    /// review #16): the URL, its path, and whether the bookmark is stale.
    fn resolve_url(bookmark: &[u8], scoped: bool) -> Result<(Retained<NSURL>, PathBuf, bool), Error> {
        let mut options = NSURLBookmarkResolutionOptions::WithoutUI | NSURLBookmarkResolutionOptions::WithoutMounting;
        if scoped {
            options |= NSURLBookmarkResolutionOptions::WithSecurityScope;
        }
        let data = NSData::with_bytes(bookmark);
        let mut stale = Bool::NO;
        // SAFETY: `data` is a valid NSData and `stale` a valid, writable Bool,
        // both alive for the whole call; the out-parameter is why this is
        // `unsafe`, and Foundation writes only a Bool through it.
        let url = unsafe {
            NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                &data, options, None, &mut stale,
            )
        }
        .map_err(|e| Error(e.localizedDescription().to_string()))?;
        let path =
            url.path().map(|p| PathBuf::from(p.to_string())).ok_or_else(|| Error("the bookmark has no path".into()))?;
        Ok((url, path, stale.as_bool()))
    }

    pub fn locate(bookmark: &[u8]) -> Result<Location, Error> {
        // Without the security scope: no access is started, and nothing
        // that isn't Send is kept.
        let (_, path, stale) = resolve_url(bookmark, false)?;
        Ok(Location { path, stale })
    }

    pub fn resolve(bookmark: &[u8]) -> Result<Access, Error> {
        let (url, path, stale) = resolve_url(bookmark, true)?;
        // SAFETY: `url` came from resolving a security-scoped bookmark, as
        // this call requires. Every successful start is balanced by exactly
        // one stop: `Access::drop`, below; an `Access` exists only when this
        // returned true.
        let started = unsafe { url.startAccessingSecurityScopedResource() };
        if !started {
            return Err(Error("macOS didn't grant access".into()));
        }
        Ok(Access { url, path, stale })
    }

    impl Access {
        /// Where the file or folder is now.
        pub fn path(&self) -> &Path {
            &self.path
        }

        /// The bookmark worked, but should be made again (from
        /// [`Access::path`]) to keep working.
        pub fn is_stale(&self) -> bool {
            self.stale
        }
    }

    impl Drop for Access {
        fn drop(&mut self) {
            // SAFETY: access to `url` was started (successfully) when this
            // `Access` was made, and this is the only place it stops: once.
            unsafe { self.url.stopAccessingSecurityScopedResource() };
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::Access;

/// Where a bookmark points now, from [`locate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Where the file or folder is now (it may have been renamed or moved).
    pub path: PathBuf,
    /// The bookmark should be made again, from `path`, to keep working.
    pub stale: bool,
}

/// Where a bookmark from [`create`] points now, without gaining access to
/// it. Unlike [`resolve`] this can run on a background thread, so a slow
/// volume can't hold up the app.
#[cfg(target_os = "macos")]
pub fn locate(bookmark: &[u8]) -> Result<Location, Error> {
    mac::locate(bookmark)
}

/// A security-scoped bookmark for `path`, a file or folder the app can reach
/// now (the user chose it), to keep access to it across launches. Read and
/// write.
#[cfg(target_os = "macos")]
pub fn create(path: &Path) -> Result<Vec<u8>, Error> {
    mac::create(path)
}

/// The file or folder a bookmark from [`create`] refers to now (it may have
/// been renamed or moved), with access to it until the returned guard is
/// dropped. A stale bookmark ([`Access::is_stale`]) still works this time;
/// make a new one from [`Access::path`] to keep it working.
#[cfg(target_os = "macos")]
pub fn resolve(bookmark: &[u8]) -> Result<Access, Error> {
    mac::resolve(bookmark)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{create, locate, resolve};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mscribe-bookmarks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn a_bookmark_resolves_to_its_folder() {
        let dir = temp("round-trip");
        let bookmark = create(&dir).unwrap();
        assert!(!bookmark.is_empty());
        let access = resolve(&bookmark).unwrap();
        assert_eq!(access.path(), dir);
        drop(access);
        // Resolving again works: access can be started and stopped repeatedly.
        assert_eq!(resolve(&bookmark).unwrap().path(), dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bookmark_follows_a_rename() {
        let dir = temp("rename");
        let file = dir.join("note.md");
        std::fs::write(&file, "x").unwrap();
        let bookmark = create(&file).unwrap();
        let moved = dir.join("renamed.md");
        std::fs::rename(&file, &moved).unwrap();
        assert_eq!(resolve(&bookmark).unwrap().path(), moved);
        assert_eq!(locate(&bookmark).unwrap().path, moved);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn locating_works_on_another_thread() {
        let dir = temp("locate");
        let bookmark = create(&dir).unwrap();
        let found = std::thread::spawn(move || locate(&bookmark)).join().unwrap().unwrap();
        assert_eq!(found.path, dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn garbage_is_an_error_not_a_crash() {
        assert!(resolve(b"not a bookmark").is_err());
        assert!(resolve(&[]).is_err());
        assert!(locate(b"not a bookmark").is_err());
    }

    #[test]
    fn a_missing_path_has_no_bookmark() {
        assert!(create(std::path::Path::new("/nonexistent/mscribe/nowhere")).is_err());
    }
}
