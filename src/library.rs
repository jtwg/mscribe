//! Folder scanning: find the text files (Markdown and others) inside a
//! folder the user added.
//!
//! Folders are read where they are. Nothing is moved, copied or indexed into
//! a vault. Every sub-folder is listed, even one with no text files in it,
//! so the tree matches the disk; common build or dependency folders are left
//! out, and hidden ones (names starting with a dot) unless the user shows
//! hidden files. Images, PDFs, apps and other binary files are never listed:
//! mscribe is for text.

use std::path::{Path, PathBuf};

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
    /// Folders first, then files, each sorted case-insensitively.
    pub children: Vec<Node>,
}

impl Node {
    /// Number of listed (text) files at or below this node.
    pub fn file_count(&self) -> usize {
        match self.kind {
            NodeKind::File => 1,
            NodeKind::Folder => self.children.iter().map(Node::file_count).sum(),
        }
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

/// Scan `root` for text files and folders. With `show_hidden`, hidden files
/// and folders (names starting with a dot) are listed too.
pub fn scan(root: &Path, show_hidden: bool) -> Node {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
    let children = scan_children(root, 0, show_hidden);
    Node { name, path: root.to_path_buf(), kind: NodeKind::Folder, children }
}

fn scan_children(dir: &Path, depth: usize, show_hidden: bool) -> Vec<Node> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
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
            let children = scan_children(&path, depth + 1, show_hidden);
            folders.push(Node { name, path, kind: NodeKind::Folder, children });
        } else if is_text_name(&path) {
            files.push(Node { name, path, kind: NodeKind::File, children: Vec::new() });
        }
    }
    let by_name = |a: &Node, b: &Node| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    folders.sort_by(by_name);
    files.sort_by(by_name);
    folders.extend(files);
    folders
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

    #[test]
    fn finds_text_files_and_lists_every_folder() {
        let root = temp_tree("scan");
        fs::create_dir_all(root.join("docs/deep")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("README.md"), "# hi").unwrap();
        fs::write(root.join("Notes.MARKDOWN"), "x").unwrap();
        fs::write(root.join("docs/deep/a.md"), "x").unwrap();
        fs::write(root.join("src/main.rs"), "x").unwrap();
        fs::create_dir_all(root.join("images")).unwrap();
        fs::write(root.join("images/photo.png"), "x").unwrap();
        fs::write(root.join(".git/HEAD.md"), "x").unwrap();
        fs::write(root.join("node_modules/pkg/README.md"), "x").unwrap();

        fs::write(root.join(".zshrc"), "export X=1").unwrap();

        let tree = scan(&root, false);
        let names: Vec<_> = tree.children.iter().map(|n| n.name.as_str()).collect();
        // Folders first. images is listed though it holds only a PNG; .git,
        // .zshrc and node_modules are left out.
        assert_eq!(names, ["docs", "images", "src", "Notes.MARKDOWN", "README.md"]);
        assert_eq!(tree.children[0].children[0].name, "deep");
        assert!(tree.children[1].children.is_empty(), "the PNG isn't listed");
        assert_eq!(tree.file_count(), 4);

        // Showing hidden files lists .git and .zshrc too (node_modules stays out).
        let tree = scan(&root, true);
        let names: Vec<_> = tree.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, [".git", "docs", "images", "src", ".zshrc", "Notes.MARKDOWN", "README.md"]);
        assert_eq!(tree.file_count(), 6);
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
            let names: Vec<_> = scan(&root, show_hidden).children.iter().map(|n| n.name.clone()).collect();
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
        let tree = scan(Path::new("/definitely/not/here"), false);
        assert!(tree.children.is_empty());
        assert_eq!(tree.name, "here");
    }
}
