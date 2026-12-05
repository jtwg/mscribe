//! The windows, groups and tabs open when mscribe quits, reopened at the
//! next launch: `~/Library/Application Support/mscribe/session.json`.
//!
//! Only files are kept, with each document's view and reading width;
//! untitled documents aren't (quitting asks about unsaved changes first).
//! Files that no longer exist are skipped when restoring.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::settings::{Layout, ReadingWidth, app_dir};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Front window first.
    pub windows: Vec<SavedWindow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub bounds: SavedBounds,
    #[serde(default)]
    pub state: WindowState,
    pub sidebar_visible: bool,
    pub focused_group: usize,
    pub groups: Vec<SavedGroup>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowState {
    #[default]
    Windowed,
    Maximized,
    FullScreen,
}

/// A window's frame, in points, on the whole desktop.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedGroup {
    pub active: usize,
    pub tabs: Vec<SavedTab>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub file: PathBuf,
    pub layout: Layout,
    pub width: ReadingWidth,
}

fn path() -> PathBuf {
    app_dir().join("session.json")
}

impl Session {
    /// The last saved session, or `None` when there's none (or it can't be
    /// read: it's only a convenience).
    pub fn load() -> Option<Self> {
        let text = std::fs::read_to_string(path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(app_dir())?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic(&path(), text.as_bytes())
    }

    /// Only what can be reopened: tabs whose files still exist, groups with
    /// any, windows with any. Indices are kept within range.
    pub fn restorable(mut self, exists: impl Fn(&std::path::Path) -> bool) -> Self {
        for window in &mut self.windows {
            for group in &mut window.groups {
                let active_file = group.tabs.get(group.active).map(|t| t.file.clone());
                group.tabs.retain(|t| exists(&t.file));
                group.active = active_file
                    .and_then(|f| group.tabs.iter().position(|t| t.file == f))
                    .unwrap_or(0)
                    .min(group.tabs.len().saturating_sub(1));
            }
            let focused = window.focused_group;
            let kept: Vec<bool> = window.groups.iter().map(|g| !g.tabs.is_empty()).collect();
            window.groups.retain(|g| !g.tabs.is_empty());
            // The focused group's new index, or the first.
            window.focused_group = if kept.get(focused).copied().unwrap_or(false) {
                kept[..focused].iter().filter(|k| **k).count()
            } else {
                0
            };
        }
        self.windows.retain(|w| !w.groups.is_empty());
        self
    }
}

impl SavedBounds {
    /// These bounds if most of the window (its title bar, at least) is on
    /// one of the `screens` (x, y, width, height); otherwise `None`, and the
    /// window is placed afresh.
    pub fn on_screen(self, screens: &[(f32, f32, f32, f32)]) -> Option<Self> {
        if self.width < 200. || self.height < 150. {
            return None;
        }
        let visible = screens.iter().any(|&(sx, sy, sw, sh)| {
            // The top 40 points (the title bar), at least 100 points of it.
            let left = self.x.max(sx);
            let right = (self.x + self.width).min(sx + sw);
            let top_visible = self.y >= sy && self.y + 40. <= sy + sh;
            top_visible && right - left >= 100.
        });
        visible.then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{SavedBounds, SavedGroup, SavedTab, SavedWindow, Session, WindowState};
    use crate::settings::{Layout, ReadingWidth};

    fn tab(name: &str) -> SavedTab {
        SavedTab { file: PathBuf::from(name), layout: Layout::Split, width: ReadingWidth::Readable }
    }

    fn window(groups: Vec<SavedGroup>, focused_group: usize) -> SavedWindow {
        SavedWindow {
            bounds: SavedBounds { x: 0., y: 0., width: 1000., height: 700. },
            state: WindowState::Windowed,
            sidebar_visible: true,
            focused_group,
            groups,
        }
    }

    #[test]
    fn round_trips_through_json() {
        let s = Session {
            windows: vec![window(vec![SavedGroup { active: 0, tabs: vec![tab("/a.md"), tab("/b.md")] }], 0)],
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), s);
    }

    #[test]
    fn missing_files_are_skipped_and_indices_follow() {
        let exists = |p: &Path| p != Path::new("/gone.md");
        let s = Session {
            windows: vec![
                window(
                    vec![
                        SavedGroup { active: 0, tabs: vec![tab("/gone.md")] },
                        SavedGroup { active: 2, tabs: vec![tab("/a.md"), tab("/gone.md"), tab("/b.md")] },
                    ],
                    1,
                ),
                window(vec![SavedGroup { active: 0, tabs: vec![tab("/gone.md")] }], 0),
            ],
        }
        .restorable(exists);
        assert_eq!(s.windows.len(), 1, "a window with nothing left goes");
        let w = &s.windows[0];
        assert_eq!(w.groups.len(), 1, "an empty group goes");
        assert_eq!(w.focused_group, 0, "the focused group moved down");
        let files: Vec<_> = w.groups[0].tabs.iter().map(|t| t.file.clone()).collect();
        assert_eq!(files, [PathBuf::from("/a.md"), PathBuf::from("/b.md")]);
        assert_eq!(w.groups[0].active, 1, "still b.md");
    }

    #[test]
    fn windows_off_every_screen_are_placed_afresh() {
        let screens = [(0., 0., 1440., 900.)];
        let on = SavedBounds { x: 100., y: 50., width: 1000., height: 700. };
        assert_eq!(on.on_screen(&screens), Some(on));
        // On a second display that's no longer attached.
        let off = SavedBounds { x: 2000., y: 50., width: 1000., height: 700. };
        assert_eq!(off.on_screen(&screens), None);
        // Title bar above the top of the screen.
        let above = SavedBounds { x: 100., y: -30., width: 1000., height: 700. };
        assert_eq!(above.on_screen(&screens), None);
        // Absurdly small.
        let tiny = SavedBounds { x: 10., y: 10., width: 50., height: 50. };
        assert_eq!(tiny.on_screen(&screens), None);
    }
}
