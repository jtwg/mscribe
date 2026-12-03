//! Themes the user imported from macOS Terminal.
//!
//! mscribe ships only its built-in Light and Dark themes. Importing a
//! `.terminal` file copies it into `~/Library/Application Support/mscribe/themes`,
//! so the theme keeps working if the original file moves or is deleted.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::settings::app_dir;
use crate::terminal_theme::TerminalTheme;

pub struct ImportedTheme {
    /// Stable id: the stored file's name without extension.
    pub id: String,
    pub theme: TerminalTheme,
}

#[derive(Default)]
pub struct ThemeStore {
    pub themes: Vec<ImportedTheme>,
}

impl ThemeStore {
    pub fn dir() -> PathBuf {
        app_dir().join("themes")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::dir())
    }

    fn load_from(dir: &Path) -> Self {
        let Ok(entries) = std::fs::read_dir(dir) else { return Self::default() };
        let mut themes: Vec<ImportedTheme> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "terminal"))
            .filter_map(|p| {
                let id = p.file_stem()?.to_string_lossy().into_owned();
                match TerminalTheme::load(&p) {
                    Ok(theme) => Some(ImportedTheme { id, theme }),
                    Err(err) => {
                        eprintln!("skipping stored theme: {err:#}");
                        None
                    }
                }
            })
            .collect();
        themes.sort_by_key(|t| t.theme.name.to_lowercase());
        Self { themes }
    }

    pub fn get(&self, id: &str) -> Option<&ImportedTheme> {
        self.themes.iter().find(|t| t.id == id)
    }

    /// Import `.terminal` files. Each is checked first, so a broken file is
    /// reported and never stored. Re-importing a theme replaces it.
    /// Returns the ids imported and a message for each file that failed.
    pub fn import(&mut self, paths: &[PathBuf]) -> (Vec<String>, Vec<String>) {
        self.import_into(&Self::dir(), paths)
    }

    fn import_into(&mut self, dir: &Path, paths: &[PathBuf]) -> (Vec<String>, Vec<String>) {
        let mut imported = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            match Self::import_one(dir, path) {
                Ok(theme) => {
                    self.themes.retain(|t| t.id != theme.id);
                    imported.push(theme.id.clone());
                    self.themes.push(theme);
                }
                Err(err) => errors.push(format!("{err:#}")),
            }
        }
        self.themes.sort_by_key(|t| t.theme.name.to_lowercase());
        (imported, errors)
    }

    fn import_one(dir: &Path, path: &Path) -> Result<ImportedTheme> {
        let theme = TerminalTheme::load(path)?;
        let id = sanitize_id(&theme.name);
        std::fs::create_dir_all(dir).context("creating themes folder")?;
        let dest = dir.join(format!("{id}.terminal"));
        std::fs::copy(path, &dest).with_context(|| format!("copying {}", path.display()))?;
        Ok(ImportedTheme { id, theme })
    }
}

/// A file-name-safe id from a theme name.
fn sanitize_id(name: &str) -> String {
    let id: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '-' })
        .collect();
    let id = id.trim().to_string();
    if id.is_empty() { "theme".into() } else { id }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_id("Ayu Mirage"), "Ayu Mirage");
        assert_eq!(sanitize_id("a/b:c"), "a-b-c");
        assert_eq!(sanitize_id("   "), "theme");
    }

    /// Imports one of the user's own themes into a temporary store, when the
    /// folder exists on this machine.
    #[test]
    fn imports_and_reloads() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let src = PathBuf::from(home).join("Documents/Terminal Themes/gruvbox.terminal");
        if !src.exists() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mscribe-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = ThemeStore::default();
        let bogus = dir.join("missing.terminal");
        let (ok, errs) = store.import_into(&dir, &[src.clone(), bogus]);
        assert_eq!(ok, ["gruvbox"]);
        assert_eq!(errs.len(), 1);
        // Importing again replaces rather than duplicates.
        store.import_into(&dir, &[src]);
        assert_eq!(store.themes.len(), 1);
        let reloaded = ThemeStore::load_from(&dir);
        assert!(reloaded.get("gruvbox").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
