//! Folder scanning: find the text files (Markdown and others) inside a
//! folder the user added.
//!
//! Folders are read where they are. Nothing is moved, copied or indexed into
//! a vault, and a folder is read one level at a time: the sidebar folder
//! itself, then each sub-folder as it's opened. (Reading a large folder such
//! as the home folder all the way down was slow, and asked for access to
//! protected folders the user never opened.) Every sub-folder is listed, even
//! one with no text files in it, so the tree matches the disk; common build
//! or dependency folders are left out, and hidden ones (names starting with a
//! dot) unless the user shows hidden files. Images, PDFs, apps and other
//! binary files are never listed: mscribe is for text.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Folder names never worth showing in a Markdown library.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "build", "dist", "__pycache__", "venv"];

/// Stop descending past this depth, as a guard against huge trees.
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Folder,
    File,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    pub kind: NodeKind,
    /// Folders first, then files, each sorted case-insensitively. Empty for
    /// a folder that hasn't been read (see `loaded`).
    pub children: Vec<Node>,
    /// A folder whose contents have been read. Sub-folders are read when
    /// they're opened.
    pub loaded: bool,
}

impl Node {
    /// The number of text files directly in this folder, once it's been read.
    pub fn file_count(&self) -> Option<usize> {
        (self.kind == NodeKind::Folder && self.loaded)
            .then(|| self.children.iter().filter(|c| c.kind == NodeKind::File).count())
    }

    /// The folder at `path`, if it's this node or among the read ones below it.
    pub fn find(&self, path: &Path) -> Option<&Node> {
        if self.path == path {
            return Some(self);
        }
        if !path.starts_with(&self.path) {
            return None;
        }
        self.children.iter().find_map(|c| c.find(path))
    }
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdown" | "mkd"))
}

/// File extensions listed in the sidebar and opened in mscribe as text.
const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "text",
    "log",
    "csv",
    "tsv",
    "json",
    "jsonc",
    "json5",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "xml",
    "html",
    "htm",
    "css",
    "scss",
    "less",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "rs",
    "py",
    "rb",
    "go",
    "java",
    "kt",
    "kts",
    "swift",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "m",
    "mm",
    "cs",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "ps1",
    "sql",
    "graphql",
    "proto",
    "lua",
    "r",
    "pl",
    "php",
    "tex",
    "bib",
    "rst",
    "adoc",
    "org",
    "lock",
    "gradle",
    "diff",
    "patch",
    "vim",
    "el",
    "hs",
    "ex",
    "exs",
    "erl",
    "clj",
    "dart",
    "zig",
    "nim",
    "vue",
    "svelte",
    // Assembly language.
    "asm",
    "s",
];

/// Files without an extension that are text by convention.
const TEXT_NAMES: &[&str] = &[
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "README",
    "CHANGELOG",
    "CHANGES",
    "TODO",
    "Makefile",
    "Dockerfile",
    "Gemfile",
    "Rakefile",
    "Procfile",
    "Brewfile",
    "Justfile",
    "Vagrantfile",
];

/// Hidden files that are text by convention: shell start-up files and
/// other settings ("dotfiles"). Their names have no extension.
pub const TEXT_DOTFILES: &[&str] = &[
    // Shells.
    ".profile",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".bash_aliases",
    ".zshrc",
    ".zshenv",
    ".zprofile",
    ".zlogin",
    ".zlogout",
    ".kshrc",
    ".cshrc",
    ".tcshrc",
    ".login",
    ".logout",
    ".inputrc",
    // Editors, version control and tools.
    ".vimrc",
    ".gvimrc",
    ".exrc",
    ".gitconfig",
    ".gitignore",
    ".gitattributes",
    ".gitmodules",
    ".editorconfig",
    ".npmrc",
    ".yarnrc",
    ".nvmrc",
    ".env",
    ".envrc",
    ".curlrc",
    ".wgetrc",
    ".screenrc",
];

/// Whether a file is listed in the sidebar: Markdown, or a known text type
/// by its name. (Opening checks the contents too; see [`read_text`].)
pub fn is_text_name(path: &Path) -> bool {
    if is_markdown(path) {
        return true;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if TEXT_DOTFILES.contains(&name) {
        return true;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        return TEXT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str());
    }
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| TEXT_NAMES.contains(&n))
}

/// A file with no extension is listed if it's empty or its first
/// kilobyte has no NUL bytes and is UTF-8 (a script called `deploy`, a new
/// `Untitled`). Programs and other binaries have NULs early on. Reads the
/// file, so only from the background scan, and only a regular file already
/// on this Mac: a cloud file that isn't downloaded is skipped (reading it
/// would download it), and the file is opened without following a symlink
/// and without waiting, so one swapped for a symlink or a named pipe after
/// it was looked at can't hang the scan or reach a device.
pub fn looks_like_text(path: &Path) -> bool {
    use std::io::Read as _;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if !meta.is_file() || meta.st_flags() & SF_DATALESS != 0 {
        return false;
    }
    // Through the folder's real path (its own symlinks, such as /tmp,
    // resolved now), then following no symlink anywhere on the way: a
    // folder swapped for a symlink after this makes the open fail.
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return false };
    let Ok(dir) = std::fs::canonicalize(dir) else { return false };
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK | O_NOFOLLOW_ANY).open(dir.join(name));
    let Ok(file) = opened else { return false };
    // What was opened, not what was looked at before.
    if !file.metadata().is_ok_and(|m| m.is_file() && m.st_flags() & SF_DATALESS == 0) {
        return false;
    }
    let mut head = Vec::with_capacity(1024);
    if file.take(1024).read_to_end(&mut head).is_err() {
        return false;
    }
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&head) {
        Ok(_) => true,
        // Cut off in the middle of a character at the end is still text.
        Err(e) => e.error_len().is_none(),
    }
}

/// macOS `open(2)` flags (`<sys/fcntl.h>`): don't wait (a named pipe with no
/// writer), and follow no symlink in any part of the path (macOS 11 and
/// later).
const O_NONBLOCK: i32 = 0x0004;
const O_NOFOLLOW_ANY: i32 = 0x2000_0000;
/// `st_flags` (`<sys/stat.h>`): the file's contents are in the cloud, not
/// on this Mac.
const SF_DATALESS: u32 = 0x4000_0000;

/// Folder extensions macOS treats as packages: apps, installers, plug-ins
/// and the like. They look like folders but open as a single item, and
/// opening one can launch or install something.
const PACKAGE_EXTENSIONS: &[&str] = &[
    "app",
    "appex",
    "bundle",
    "framework",
    "plugin",
    "prefpane",
    "kext",
    "xpc",
    "saver",
    "qlgenerator",
    "mdimporter",
    "wdgt",
    "service",
    "action",
    "definition",
    "pkg",
    "mpkg",
    "workflow",
    "scptd",
    "rtfd",
    "xcodeproj",
    "xcworkspace",
    "playground",
    "photoslibrary",
    "logicx",
    "band",
    "fcpbundle",
    "dSYM",
];

/// Whether a folder is a macOS package (an app, installer, plug-in…): by its
/// extension, or by the `Contents/Info.plist` every bundle has. Packages are
/// never listed in the sidebar or opened as folders.
pub fn is_package(dir: &Path) -> bool {
    let by_extension = dir
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PACKAGE_EXTENSIONS.iter().any(|p| p.eq_ignore_ascii_case(e)));
    by_extension || dir.join("Contents").join("Info.plist").is_file()
}

/// Largest file mscribe opens.
const MAX_TEXT_BYTES: u64 = 20 * 1024 * 1024;

/// Read a file as text, refusing binary files, files that aren't UTF-8, and
/// very large files. The error is a short reason for the status bar.
pub fn read_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("it isn't a file".into());
    }
    if meta.len() > MAX_TEXT_BYTES {
        return Err(format!("it's larger than {} MB", MAX_TEXT_BYTES / 1024 / 1024));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // A NUL byte early on means binary data, not text.
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err("it isn't a text file".into());
    }
    String::from_utf8(bytes).map_err(|_| "it isn't UTF-8 text".into())
}

/// Read `root` one level down, and each folder in `open` below it that's
/// reachable through other open folders: what the sidebar shows. With
/// `show_hidden`, hidden files and folders are listed too. Stops early, with
/// what it has, once `cancel` is set (the folder was removed meanwhile).
pub fn scan(root: &Path, show_hidden: bool, open: &HashSet<PathBuf>, cancel: &AtomicBool) -> Node {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
    let mut node = Node { name, path: root.to_path_buf(), kind: NodeKind::Folder, children: Vec::new(), loaded: false };
    load(&mut node, 0, show_hidden, open, cancel);
    node
}

/// Read `node`'s folder, then the open folders inside it.
fn load(node: &mut Node, depth: usize, show_hidden: bool, open: &HashSet<PathBuf>, cancel: &AtomicBool) {
    if depth > MAX_DEPTH || cancel.load(Ordering::Relaxed) {
        return;
    }
    node.children = read_level(&node.path, show_hidden, cancel);
    node.loaded = true;
    for child in &mut node.children {
        if child.kind == NodeKind::Folder && open.contains(&child.path) {
            load(child, depth + 1, show_hidden, open, cancel);
        }
    }
}

/// The entries of one folder, sub-folders unread: listed folders first, then
/// text files, each sorted case-insensitively.
fn read_level(dir: &Path, show_hidden: bool, cancel: &AtomicBool) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        // symlink_metadata: never follow symlinked folders, which can loop.
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) || is_package(&path) {
                continue;
            }
            // Listed even with no text files in it: left out, a folder looked
            // like a missing one.
            folders.push(Node { name, path, kind: NodeKind::Folder, children: Vec::new(), loaded: false });
        } else if is_text_name(&path) || (meta.is_file() && path.extension().is_none() && looks_like_text(&path)) {
            files.push(Node { name, path, kind: NodeKind::File, children: Vec::new(), loaded: false });
        }
    }
    let by_name = |a: &Node, b: &Node| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    folders.sort_by(by_name);
    files.sort_by(by_name);
    folders.extend(files);
    folders
}

/// Every text file anywhere under `root`, as the sidebar would list them
/// (same folders left out), for Find in Files: walked only when the user
/// searches, and stopped once `cancel` is set (a newer search, or the folder
/// was removed).
pub fn text_files_below(root: &Path, show_hidden: bool, cancel: &AtomicBool) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, show_hidden: bool, cancel: &AtomicBool, out: &mut Vec<PathBuf>) {
        if depth > MAX_DEPTH || cancel.load(Ordering::Relaxed) {
            return;
        }
        for node in read_level(dir, show_hidden, cancel) {
            match node.kind {
                NodeKind::Folder => walk(&node.path, depth + 1, show_hidden, cancel, out),
                NodeKind::File => out.push(node.path),
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, show_hidden, cancel, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_tree(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mscribe-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn names(node: &Node) -> Vec<&str> {
        node.children.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn files_with_no_extension_are_listed_when_they_are_text() {
        let root = temp_tree("extensionless");
        fs::write(root.join("Untitled"), "").unwrap();
        fs::write(root.join("deploy"), "#!/bin/sh\necho hi\n").unwrap();
        fs::write(root.join("program"), b"\xcf\xfa\xed\xfe\x07\x00\x00\x01").unwrap();
        fs::write(root.join("latin1"), b"caf\xe9 au lait").unwrap();
        // UTF-8 cut off mid-character at the 1 KB mark is still text.
        let mut long = "a".repeat(1023).into_bytes();
        long.extend("é".as_bytes());
        fs::write(root.join("long"), long).unwrap();
        let tree = scan(&root, false, &HashSet::new(), &no_cancel());
        assert_eq!(names(&tree), ["deploy", "long", "Untitled"]);
        let _ = fs::remove_dir_all(&root);
    }

    /// Security review: a named pipe or a symlink, swapped in after the
    /// scan looked, is neither waited on nor followed.
    #[test]
    fn pipes_and_symlinks_are_not_read() {
        let root = temp_tree("pipes");
        fs::write(root.join("deploy"), "#!/bin/sh\n").unwrap();
        std::os::unix::fs::symlink(root.join("deploy"), root.join("link")).unwrap();
        let made = std::process::Command::new("mkfifo").arg(root.join("pipe")).status().unwrap();
        assert!(made.success());
        assert!(looks_like_text(&root.join("deploy")));
        assert!(!looks_like_text(&root.join("link")), "a symlink isn't followed");
        assert!(!looks_like_text(&root.join("pipe")), "a pipe returns at once, unread");
        // The temporary folder is itself under a symlink (/var → /private/var):
        // the folder's own symlinks are fine, but not one in the file's place.
        fs::create_dir_all(root.join("real")).unwrap();
        fs::write(root.join("real/notes"), "text").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
        assert!(looks_like_text(&root.join("real/notes")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_one_level_and_opened_folders_only() {
        let root = temp_tree("scan");
        fs::create_dir_all(root.join("docs/deep")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("README.md"), "# hi").unwrap();
        fs::write(root.join("Notes.MARKDOWN"), "x").unwrap();
        fs::write(root.join("docs/a.md"), "x").unwrap();
        fs::write(root.join("docs/deep/b.md"), "x").unwrap();
        fs::write(root.join("src/main.rs"), "x").unwrap();
        fs::create_dir_all(root.join("images")).unwrap();
        fs::write(root.join("images/photo.png"), "x").unwrap();
        fs::write(root.join(".git/HEAD.md"), "x").unwrap();
        fs::write(root.join("node_modules/pkg/README.md"), "x").unwrap();
        fs::write(root.join(".zshrc"), "export X=1").unwrap();

        // Only the top level is read: sub-folders are listed but not read.
        let tree = scan(&root, false, &HashSet::new(), &no_cancel());
        // Folders first. images is listed though it holds only a PNG; .git,
        // .zshrc and node_modules are left out.
        assert_eq!(names(&tree), ["docs", "images", "src", "Notes.MARKDOWN", "README.md"]);
        assert_eq!(tree.file_count(), Some(2));
        assert!(!tree.children[0].loaded && tree.children[0].children.is_empty(), "docs isn't read");
        assert_eq!(tree.children[0].file_count(), None);

        // Opening docs reads it (and only it: deep stays unread).
        let open = HashSet::from([root.join("docs")]);
        let tree = scan(&root, false, &open, &no_cancel());
        let docs = tree.find(&root.join("docs")).unwrap();
        assert_eq!(names(docs), ["deep", "a.md"]);
        assert_eq!(docs.file_count(), Some(1));
        assert!(!docs.children[0].loaded);
        // An open folder inside an unopened one isn't reached.
        let tree = scan(&root, false, &HashSet::from([root.join("docs/deep")]), &no_cancel());
        assert!(!tree.find(&root.join("docs")).unwrap().loaded);

        // Showing hidden files lists .git and .zshrc too (node_modules stays out).
        let tree = scan(&root, true, &HashSet::new(), &no_cancel());
        assert_eq!(names(&tree), [".git", "docs", "images", "src", ".zshrc", "Notes.MARKDOWN", "README.md"]);

        // Find in Files walks the whole folder, as the sidebar would list it.
        let mut all = text_files_below(&root, false, &no_cancel());
        all.sort();
        let all: Vec<_> = all.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(all, ["Notes.MARKDOWN", "README.md", "docs/a.md", "docs/deep/b.md", "src/main.rs"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_cancelled_scan_stops() {
        let root = temp_tree("cancel");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/c.md"), "x").unwrap();
        let cancelled = AtomicBool::new(true);
        assert!(scan(&root, false, &HashSet::new(), &cancelled).children.is_empty());
        assert!(text_files_below(&root, false, &cancelled).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Security review: app bundles are folders full of text files; they
    /// must never be listed (where "Open in Finder" would launch them).
    #[test]
    fn packages_are_never_listed() {
        let root = temp_tree("packages");
        fs::create_dir_all(root.join("Evil.app/Contents/Resources")).unwrap();
        fs::write(root.join("Evil.app/Contents/Resources/x.json"), "{}").unwrap();
        fs::create_dir_all(root.join("Installer.PKG")).unwrap();
        fs::write(root.join("Installer.PKG/notes.txt"), "x").unwrap();
        // A bundle without a telling extension is spotted by its Info.plist.
        fs::create_dir_all(root.join("Sneaky/Contents")).unwrap();
        fs::write(root.join("Sneaky/Contents/Info.plist"), "x").unwrap();
        fs::write(root.join("Sneaky/Contents/readme.md"), "x").unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.md"), "x").unwrap();
        for show_hidden in [false, true] {
            let tree = scan(&root, show_hidden, &HashSet::new(), &no_cancel());
            let names: Vec<_> = tree.children.iter().map(|n| n.name.clone()).collect();
            assert_eq!(names, ["docs"], "show hidden: {show_hidden}");
        }
        assert!(is_package(&root.join("Evil.app")));
        assert!(is_package(&root.join("Sneaky")));
        assert!(!is_package(&root.join("docs")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn text_files_and_binaries() {
        for name in [
            "a.md",
            "b.json",
            "c.TOML",
            "LICENSE",
            "Makefile",
            "x.rs",
            "notes.txt",
            ".zshrc",
            ".bash_profile",
            ".cshrc",
            ".gitignore",
            "setup.csh",
            "env.ksh",
            "boot.asm",
            "start.S",
        ] {
            assert!(is_text_name(Path::new(name)), "{name}");
        }
        for name in ["a.png", "b.pdf", "c.app", "d.zip", "LICENSE.bin", "noext", ".DS_Store", ".Trash"] {
            assert!(!is_text_name(Path::new(name)), "{name}");
        }
        let dir = temp_tree("read");
        fs::write(dir.join("ok.txt"), "héllo").unwrap();
        fs::write(dir.join("bin.txt"), [0x89u8, b'P', b'N', b'G', 0, 1, 2]).unwrap();
        fs::write(dir.join("latin1.txt"), [b'c', b'a', b'f', 0xE9]).unwrap();
        assert_eq!(read_text(&dir.join("ok.txt")).unwrap(), "héllo");
        assert_eq!(read_text(&dir.join("bin.txt")).unwrap_err(), "it isn't a text file");
        assert_eq!(read_text(&dir.join("latin1.txt")).unwrap_err(), "it isn't UTF-8 text");
        assert!(read_text(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_folder_scans_empty() {
        let tree = scan(Path::new("/definitely/not/here"), false, &HashSet::new(), &no_cancel());
        assert!(tree.children.is_empty());
        assert_eq!(tree.name, "here");
    }
}
