//! Folder scanning: find the Markdown files inside a folder the user added.
//!
//! Folders are read where they are. Nothing is moved, copied or indexed into
//! a vault. Sub-folders with no Markdown anywhere below them are left out,
//! as are hidden folders and common build or dependency folders.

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
    /// Number of Markdown files at or below this node.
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

/// Scan `root` for Markdown files. Returns a folder node even when it holds
/// no Markdown, so an empty folder still shows in the sidebar.
pub fn scan(root: &Path) -> Node {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    let children = scan_children(root, 0);
    Node { name, path: root.to_path_buf(), kind: NodeKind::Folder, children }
}

fn scan_children(dir: &Path, depth: usize) -> Vec<Node> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // symlink_metadata: never follow symlinked folders, which can loop.
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let children = scan_children(&path, depth + 1);
            if !children.is_empty() {
                folders.push(Node { name, path, kind: NodeKind::Folder, children });
            }
        } else if is_markdown(&path) {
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
    fn finds_markdown_and_prunes_empty_folders() {
        let root = temp_tree("scan");
        fs::create_dir_all(root.join("docs/deep")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("README.md"), "# hi").unwrap();
        fs::write(root.join("Notes.MARKDOWN"), "x").unwrap();
        fs::write(root.join("docs/deep/a.md"), "x").unwrap();
        fs::write(root.join("src/main.rs"), "x").unwrap();
        fs::write(root.join(".git/HEAD.md"), "x").unwrap();
        fs::write(root.join("node_modules/pkg/README.md"), "x").unwrap();

        let tree = scan(&root);
        let names: Vec<_> = tree.children.iter().map(|n| n.name.as_str()).collect();
        // Folders first; src (no Markdown), .git and node_modules are left out.
        assert_eq!(names, ["docs", "Notes.MARKDOWN", "README.md"]);
        assert_eq!(tree.children[0].children[0].name, "deep");
        assert_eq!(tree.file_count(), 3);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_folder_scans_empty() {
        let tree = scan(Path::new("/definitely/not/here"));
        assert!(tree.children.is_empty());
        assert_eq!(tree.name, "here");
    }
}
