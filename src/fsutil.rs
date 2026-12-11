//! Safe file writing.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Delete the file at `path`; one that's already gone is fine. On failure,
/// a line naming the file and why, to show the user.
pub fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

/// Write `contents` to `path` so that the file is always either the old
/// version or the new one, never half-written: write a temporary file next
/// to it, flush it to disk, then rename it over the original.
///
/// - If `path` is a symlink, the file it points to is replaced and the link
///   is left alone.
/// - The temporary file is created with the original's permissions, so a
///   private file's new contents are never readable by others, even
///   briefly. A new file gets the usual permissions filtered by the user's
///   umask, like any other app's new files.
/// - Extended attributes, such as Finder tags, are copied across.
/// - The temporary file has an unpredictable name and is created fresh; on
///   failure only a file this call created is removed.
/// - A file with other hard links, a file owned by someone else (in a shared
///   folder), or a file in a folder mscribe can't create files in, is written
///   in place instead. That keeps its links, owner and access control list,
///   and still saves.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = resolve_symlink(path)?;
    let original = fs::metadata(&target).ok();

    // Renaming would split hard links apart; write in place to keep them.
    if original.as_ref().is_some_and(|m| m.nlink() > 1) {
        return write_in_place(&target, contents);
    }

    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .to_string_lossy()
        .into_owned();
    // The original's exact mode; for a new file, 0o666 for the umask to narrow.
    let mode = original.as_ref().map(|m| m.permissions().mode() & 0o7777);

    let mut attempt = 0;
    let (tmp, mut file) = loop {
        let tmp = dir.join(format!(".{name}.mscribe-{}.tmp", random_suffix()));
        match fs::OpenOptions::new().write(true).create_new(true).mode(mode.unwrap_or(0o666)).open(&tmp) {
            Ok(file) => break (tmp, file),
            // Someone else's file at that name: never touch it; try another.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 8 => attempt += 1,
            // Can't create files in this folder (but maybe can write the file).
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && original.is_some() => {
                return write_in_place(&target, contents);
            }
            Err(e) => return Err(e),
        }
    };

    // The temp file belongs to whoever is saving. If the original belongs to
    // someone else, replacing it would take its ownership and drop its ACL.
    if let (Some(orig), Ok(mine)) = (&original, file.metadata())
        && orig.uid() != mine.uid()
    {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return write_in_place(&target, contents);
    }

    let result = (|| {
        if let Some(mode) = mode {
            // The original's exact permissions before any content goes in
            // (the umask may have narrowed them at creation).
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            copy_xattrs(&target, &tmp);
        }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        // Only ever the file this call created.
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Rename `from` to `to`, failing instead of replacing anything already at
/// `to`, in one step (no gap for a sync client or `git pull` to slip a file
/// in between a check and the rename).
///
/// A case-only rename on a case-insensitive disk (`notes.md` to `Notes.md`)
/// names the same file, so it's allowed.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    if let (Ok(a), Ok(b)) = (fs::symlink_metadata(from), fs::symlink_metadata(to))
        && a.dev() == b.dev()
        && a.ino() == b.ino()
    {
        return fs::rename(from, to);
    }
    // rustix's safe wrapper for macOS's renameatx_np with RENAME_EXCL.
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

/// Copy a file to `to`, failing instead of replacing anything already there.
/// The copy keeps the original's permissions and extended attributes,
/// including macOS's "downloaded from the internet" quarantine mark, so a
/// copy of a downloaded file is still checked by Gatekeeper.
pub fn copy_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = fs::File::open(from)?;
    let perms = source.metadata()?.permissions();
    let mut dest = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let result =
        io::copy(&mut source, &mut dest).and_then(|_| dest.set_permissions(perms)).and_then(|_| dest.sync_all());
    if result.is_ok() {
        copy_xattrs(from, to);
    }
    if result.is_err() {
        // Only ever the file this call created.
        let _ = fs::remove_file(to);
    }
    result
}

/// Overwrite a file's contents directly. Not atomic, so only used when
/// replacing the file isn't possible or would lose its hard links.
fn write_in_place(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).truncate(true).open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// Copy extended attributes (Finder tags, comments, encoding hints…) from
/// the original file to its replacement. Best effort: a failure here
/// shouldn't stop the save.
fn copy_xattrs(from: &Path, to: &Path) {
    let Ok(names) = xattr::list(from) else { return };
    for name in names {
        if let Ok(Some(value)) = xattr::get(from, &name) {
            let _ = xattr::set(to, &name, &value);
        }
    }
}

/// A hard-to-guess suffix for temporary file names.
fn random_suffix() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// The file a path ultimately names: follows symlinks, even when the final
/// target doesn't exist yet.
fn resolve_symlink(path: &Path) -> io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = fs::read_link(&current)?;
                current = if link.is_absolute() { link } else { current.parent().unwrap_or(Path::new(".")).join(link) };
            }
            _ => return Ok(current),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mscribe-fs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn leftovers(d: &Path) -> Vec<String> {
        fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn writes_new_and_existing_files() {
        let d = dir("basic");
        let f = d.join("note.md");
        write_atomic(&f, b"one").unwrap();
        // A new file gets the same permissions as any new file here: 0o666
        // narrowed by the umask (0o644 with the usual 022, private with 077).
        fs::write(d.join("reference.md"), "x").unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&f), mode(&d.join("reference.md")), "new files follow the umask");
        write_atomic(&f, b"two").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "two");
        assert!(leftovers(&d).is_empty(), "no temporary files left behind");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keeps_permissions() {
        let d = dir("perms");
        let f = d.join("note.md");
        fs::write(&f, "x").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&f, b"y").unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keeps_finder_tags_and_other_attributes() {
        let d = dir("xattr");
        let f = d.join("note.md");
        fs::write(&f, "x").unwrap();
        xattr::set(&f, "com.apple.metadata:_kMDItemUserTags", b"tagged").unwrap();
        write_atomic(&f, b"y").unwrap();
        assert_eq!(xattr::get(&f, "com.apple.metadata:_kMDItemUserTags").unwrap().as_deref(), Some(&b"tagged"[..]));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writes_through_symlinks_and_keeps_them() {
        let d = dir("link");
        fs::create_dir_all(d.join("real")).unwrap();
        fs::write(d.join("real/note.md"), "old").unwrap();
        std::os::unix::fs::symlink("real/note.md", d.join("link.md")).unwrap();
        write_atomic(&d.join("link.md"), b"new").unwrap();
        assert!(fs::symlink_metadata(d.join("link.md")).unwrap().file_type().is_symlink(), "still a link");
        assert_eq!(fs::read_to_string(d.join("real/note.md")).unwrap(), "new");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keeps_hard_links() {
        let d = dir("hardlink");
        fs::write(d.join("a.md"), "old").unwrap();
        fs::hard_link(d.join("a.md"), d.join("b.md")).unwrap();
        write_atomic(&d.join("a.md"), b"new").unwrap();
        assert_eq!(fs::read_to_string(d.join("b.md")).unwrap(), "new", "both names still share one file");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn saves_in_a_read_only_folder_when_the_file_is_writable() {
        let d = dir("rofolder");
        let f = d.join("note.md");
        fs::write(&f, "old").unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o500)).unwrap();
        let result = write_atomic(&f, b"new");
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        result.unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "new");
        assert!(leftovers(&d).is_empty());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn never_deletes_someone_elses_file() {
        // Fill the folder with decoys at plausible temp names; none may be touched.
        let d = dir("decoy");
        let f = d.join("note.md");
        fs::write(&f, "x").unwrap();
        let decoy = d.join(".note.md.mscribe-decoy.tmp");
        fs::write(&decoy, "not mscribe's").unwrap();
        write_atomic(&f, b"y").unwrap();
        assert_eq!(fs::read_to_string(&decoy).unwrap(), "not mscribe's");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rename_never_replaces() {
        let d = dir("rename");
        fs::write(d.join("a.md"), "a").unwrap();
        fs::write(d.join("b.md"), "b").unwrap();
        let err = rename_no_replace(&d.join("a.md"), &d.join("b.md")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.join("b.md")).unwrap(), "b", "untouched");
        rename_no_replace(&d.join("a.md"), &d.join("c.md")).unwrap();
        assert_eq!(fs::read_to_string(d.join("c.md")).unwrap(), "a");
        // A case-only rename names the same file on a case-insensitive disk.
        rename_no_replace(&d.join("c.md"), &d.join("C.md")).unwrap();
        assert!(fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name() == "C.md"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn copy_never_replaces() {
        let d = dir("copy");
        fs::write(d.join("a.md"), "a").unwrap();
        fs::set_permissions(d.join("a.md"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(d.join("b.md"), "b").unwrap();
        assert_eq!(copy_no_replace(&d.join("a.md"), &d.join("b.md")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.join("b.md")).unwrap(), "b", "untouched");
        copy_no_replace(&d.join("a.md"), &d.join("c.md")).unwrap();
        assert_eq!(fs::read_to_string(d.join("c.md")).unwrap(), "a");
        assert_eq!(fs::metadata(d.join("c.md")).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(&d).unwrap();
    }

    /// A copy of a downloaded file must keep the quarantine mark, or it would
    /// escape Gatekeeper's checks (security review).
    #[test]
    fn copy_keeps_the_quarantine_mark_and_tags() {
        let d = dir("copy-xattr");
        fs::write(d.join("download.md"), "x").unwrap();
        let mark = b"0083;67890abc;Safari;";
        xattr::set(d.join("download.md"), "com.apple.quarantine", mark).unwrap();
        xattr::set(d.join("download.md"), "com.apple.metadata:_kMDItemUserTags", b"tagged").unwrap();
        copy_no_replace(&d.join("download.md"), &d.join("download copy.md")).unwrap();
        assert_eq!(xattr::get(d.join("download copy.md"), "com.apple.quarantine").unwrap().as_deref(), Some(&mark[..]));
        assert_eq!(
            xattr::get(d.join("download copy.md"), "com.apple.metadata:_kMDItemUserTags").unwrap().as_deref(),
            Some(&b"tagged"[..])
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn temp_names_are_unpredictable() {
        assert_ne!(random_suffix(), random_suffix());
    }
}
