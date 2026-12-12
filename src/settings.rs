//! Settings that persist between launches, stored as JSON in
//! `~/Library/Application Support/mscribe/settings.json`.

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    Edit,
    #[default]
    Split,
    Read,
}

/// The pane the Settings window shows; it reopens on the last one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingsPane {
    #[default]
    Text,
    Appearance,
    Editor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadingWidth {
    #[default]
    Readable,
    Wide,
    Full,
}

/// Which color theme to use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Built-in Light or Dark, following the macOS appearance.
    #[default]
    System,
    Light,
    Dark,
    /// An imported Terminal theme, by its id in the theme store.
    Imported(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folders added to the sidebar, in the order they were added.
    pub folders: Vec<PathBuf>,
    pub theme: ThemeChoice,
    /// Brighten imported themes whose text is too dim to read comfortably.
    pub raise_contrast: bool,
    pub layout: Layout,
    pub width: ReadingWidth,
    pub sidebar_visible: bool,
    /// The sidebar's width (points): each window keeps its own (in the
    /// session); this is the last one saved, which new windows start with.
    pub sidebar_width: f32,
    /// The file open when mscribe last quit.
    pub last_file: Option<PathBuf>,
    /// Vim keys in the editor.
    pub vim_enabled: bool,
    /// Keep Vim's `:` and `/` history between launches. It can contain
    /// anything searched for, so it can be turned off.
    pub remember_vim_history: bool,
    /// Vim's yanks, deletes and puts use the macOS clipboard (Neovim's
    /// `clipboard=unnamedplus`); `"+` and `"*` always do.
    pub vim_clipboard: bool,
    /// Document text size in points (editor and preview), as changed by
    /// Format > Font > Bigger / Smaller.
    pub text_size: f32,
    /// The size Actual Size (Cmd-0) returns to, set in Settings.
    pub base_text_size: f32,
    /// Font for rendered Markdown; `None` = the system font.
    pub reading_font: Option<String>,
    /// Fixed-width font for the editor and code; `None` = the default (Menlo).
    pub mono_font: Option<String>,
    /// Line height in the preview, as a multiple of the text size.
    pub reading_line_height: f32,
    /// Line height in the editor.
    pub editor_line_height: f32,
    pub show_line_numbers: bool,
    /// List hidden files and folders (names starting with a dot) in the sidebar.
    pub show_hidden_files: bool,
    /// Split view keeps the editor and preview scrolled together.
    pub sync_scrolling: bool,
    pub wrap_lines: bool,
    pub settings_pane: SettingsPane,
    /// The sidebar folders (and folders in them) that were open, so they
    /// open again next time; `None` until first saved, when every sidebar
    /// folder starts open.
    pub open_folders: Option<Vec<PathBuf>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            theme: ThemeChoice::System,
            raise_contrast: true,
            layout: Layout::Split,
            width: ReadingWidth::Readable,
            sidebar_visible: true,
            sidebar_width: 272.,
            last_file: None,
            vim_enabled: false,
            remember_vim_history: true,
            vim_clipboard: true,
            text_size: 16.,
            base_text_size: 16.,
            reading_font: None,
            mono_font: None,
            reading_line_height: 1.6,
            editor_line_height: 1.4,
            show_line_numbers: true,
            show_hidden_files: false,
            sync_scrolling: true,
            wrap_lines: true,
            settings_pane: SettingsPane::Text,
            open_folders: None,
        }
    }
}

/// `~/Library/Application Support/mscribe`.
pub fn app_dir() -> PathBuf {
    // Tests never touch the real settings, themes or history.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("mscribe-tests-{}", std::process::id()));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    home.join("Library/Application Support/mscribe")
}

/// What Reset mscribe… forgets, in `app_dir()`: the settings, the windows
/// to reopen and the Vim history. (Folder access is `access::forget_all`;
/// imported themes, in `themes/`, stay.)
const SAVED_STATE: [&str; 3] = ["settings.json", "session.json", "vim_history.json"];

/// Delete the saved settings, windows and Vim history, so mscribe starts
/// on its defaults. Returns what couldn't be deleted, with why.
pub fn forget_saved_state() -> Vec<String> {
    forget_saved_state_in(&app_dir())
}

fn forget_saved_state_in(dir: &std::path::Path) -> Vec<String> {
    SAVED_STATE.iter().filter_map(|name| crate::fsutil::remove_if_present(&dir.join(name)).err()).collect()
}

impl Settings {
    fn path() -> PathBuf {
        app_dir().join("settings.json")
    }

    /// Load saved settings; missing or unreadable settings fall back to defaults.
    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                eprintln!("ignoring unreadable {}: {err}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(app_dir()).context("creating settings folder")?;
        let text = serde_json::to_string_pretty(self)?;
        crate::fsutil::write_atomic(&path, text.as_bytes()).with_context(|| format!("saving {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_width_is_kept_and_old_settings_have_the_usual_one() {
        let old: Settings = serde_json::from_str(r#"{"folders": []}"#).unwrap();
        assert_eq!(old.sidebar_width, 272.);
        let set = Settings { sidebar_width: 340., ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(back.sidebar_width, 340.);
    }

    #[test]
    fn open_folders_are_remembered_and_old_settings_open_every_folder() {
        let old: Settings = serde_json::from_str(r#"{"folders": ["/tmp/notes"]}"#).unwrap();
        assert_eq!(old.open_folders, None, "settings from before open folders were kept");
        let s = Settings { open_folders: Some(vec![PathBuf::from("/tmp/notes/drafts")]), ..Default::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.open_folders, s.open_folders);
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = Settings::default();
        s.folders.push(PathBuf::from("/tmp/notes"));
        s.theme = ThemeChoice::Imported("gruvbox".into());
        s.layout = Layout::Read;
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.folders, s.folders);
        assert_eq!(back.theme, s.theme);
        assert_eq!(back.layout, Layout::Read);
    }

    #[test]
    fn reset_forgets_settings_windows_and_history_but_keeps_themes() {
        let dir = std::env::temp_dir().join(format!("mscribe-reset-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        for name in SAVED_STATE {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        std::fs::write(dir.join("themes/gruvbox.terminal"), "theme").unwrap();
        assert!(forget_saved_state_in(&dir).is_empty());
        assert!(forget_saved_state_in(&dir).is_empty(), "already gone is fine");
        for name in SAVED_STATE {
            assert!(!dir.join(name).exists(), "{name} should be gone");
        }
        assert!(dir.join("themes/gruvbox.terminal").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str(r#"{"folders": ["/a"]}"#).unwrap();
        assert_eq!(s.folders, vec![PathBuf::from("/a")]);
        assert!(s.raise_contrast);
        assert!(s.sidebar_visible);
        assert_eq!(s.theme, ThemeChoice::System);
    }
}
