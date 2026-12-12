//! mscribe's help: Markdown pages bundled in the app
//! (`Contents/Resources/help`, from `help/` in the source), opened in
//! mscribe itself, read-only.

use std::path::{Path, PathBuf};

/// The first page, Help → mscribe Help.
pub const INDEX: &str = "mscribe Help.md";

/// The help folder: in the app, or, run from source, the source's. Found
/// once.
pub fn dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(find_dir).clone()
}

fn find_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if let Some(contents) = exe.parent().and_then(Path::parent) {
        let bundled = contents.join("Resources/help");
        if bundled.is_dir() {
            return bundled.canonicalize().ok();
        }
    }
    if cfg!(debug_assertions) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("help");
        if source.is_dir() {
            return source.canonicalize().ok();
        }
    }
    None
}

/// The first help page, if the help is there.
pub fn index() -> Option<PathBuf> {
    dir().map(|d| d.join(INDEX)).filter(|p| p.is_file())
}

/// Whether `path` is one of the help pages (they're read-only).
pub fn is_help(path: &Path) -> bool {
    let Some(dir) = dir() else { return false };
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    path.starts_with(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_pages_are_found_and_known() {
        let index = index().expect("help/ in the source");
        assert!(is_help(&index));
        assert!(!is_help(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md").as_path()));
        // Every page linked from another is there.
        let dir = dir().unwrap();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let page = entry.unwrap().path();
            if page.extension().is_some_and(|e| e == "md") {
                let text = std::fs::read_to_string(&page).unwrap();
                for link in text.split("](").skip(1).filter_map(|rest| rest.split(')').next()) {
                    if link.contains("://") || link.starts_with('#') || link.starts_with("mailto:") {
                        continue;
                    }
                    let file = link.split('#').next().unwrap().replace("%20", " ");
                    assert!(dir.join(&file).is_file(), "{} links to missing {file}", page.display());
                }
            }
        }
    }
}
