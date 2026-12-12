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
    /// This window's sidebar width (none in sessions from before it was
    /// kept: the usual width).
    #[serde(default)]
    pub sidebar_width: Option<f32>,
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

/// Limits on what's restored, so a damaged or hand-edited session file
/// can't ask for something unreasonable at every launch (security review
/// #13).
pub const MAX_WINDOWS: usize = 20;
pub const MAX_TABS_PER_WINDOW: usize = 200;
/// Files in all, so access to them stays well within what macOS lets one
/// sandboxed app hold at once (about 3,000 when tested; security review
/// #19), leaving room for files opened during the session.
pub const MAX_FILES: usize = 1000;
/// Groups side by side (the window code assumes at most two).
pub const MAX_GROUPS: usize = 2;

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
    /// any, windows with any, within the limits above. Indices are kept
    /// within range.
    pub fn restorable(mut self, exists: impl Fn(&std::path::Path) -> bool) -> Self {
        self.windows.truncate(MAX_WINDOWS);
        let mut total_room = MAX_FILES;
        for window in &mut self.windows {
            // Extra groups join the last allowed one.
            if window.groups.len() > MAX_GROUPS {
                let extra: Vec<SavedGroup> = window.groups.drain(MAX_GROUPS..).collect();
                let last = &mut window.groups[MAX_GROUPS - 1];
                for group in extra {
                    last.tabs.extend(group.tabs);
                }
                window.focused_group = window.focused_group.min(MAX_GROUPS - 1);
            }
            // At most so many tabs in the window, and in all, keeping the
            // first ones.
            let mut room = MAX_TABS_PER_WINDOW.min(total_room);
            for group in &mut window.groups {
                group.tabs.truncate(room);
                room -= group.tabs.len();
                total_room -= group.tabs.len();
            }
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

impl Session {
    /// Every file in the session.
    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.windows.iter().flat_map(|w| w.groups.iter()).flat_map(|g| g.tabs.iter()).map(|t| &t.file)
    }
}

impl SavedBounds {
    /// These bounds, fitted to the screen (x, y, width, height) its title
    /// bar is on, if it's on one of `screens`; otherwise `None`, and the
    /// window is placed afresh. A window saved on a big external display
    /// shrinks to fit a laptop's screen.
    pub fn on_screen(self, screens: &[(f32, f32, f32, f32)]) -> Option<Self> {
        if !(self.width >= 200. && self.height >= 150. && self.x.is_finite() && self.y.is_finite()) {
            return None;
        }
        let &(sx, sy, sw, sh) = screens.iter().find(|&&(sx, sy, sw, sh)| {
            // The top 40 points (the title bar), at least 100 points of it.
            let left = self.x.max(sx);
            let right = (self.x + self.width).min(sx + sw);
            let top_visible = self.y >= sy && self.y + 40. <= sy + sh;
            top_visible && right - left >= 100.
        })?;
        let width = self.width.min(sw);
        let height = self.height.min(sh);
        Some(Self { x: self.x.min(sx + sw - width).max(sx), y: self.y.min(sy + sh - height).max(sy), width, height })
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
            sidebar_width: Some(300.),
            focused_group,
            groups,
        }
    }

    #[test]
    fn sessions_from_before_sidebar_widths_open() {
        let old = r#"{"windows":[{"bounds":{"x":0,"y":0,"width":900,"height":600},"sidebar_visible":true,"focused_group":0,"groups":[]}]}"#;
        let s: Session = serde_json::from_str(old).unwrap();
        assert_eq!(s.windows[0].sidebar_width, None);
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

    #[test]
    fn frames_are_fitted_to_their_screen() {
        let screens = [(0., 0., 1440., 900.)];
        let huge = SavedBounds { x: 100., y: 50., width: 1e9, height: 1e9 };
        let fitted = huge.on_screen(&screens).unwrap();
        assert_eq!((fitted.width, fitted.height), (1440., 900.));
        assert_eq!((fitted.x, fitted.y), (0., 0.), "moved to stay on screen");
        let nan = SavedBounds { x: f32::NAN, y: 0., width: 800., height: 600. };
        assert_eq!(nan.on_screen(&screens), None);
    }

    #[test]
    fn a_damaged_session_is_cut_down_to_size() {
        use super::{MAX_FILES, MAX_GROUPS, MAX_TABS_PER_WINDOW, MAX_WINDOWS};
        let many_tabs = |n: usize| SavedGroup { active: 0, tabs: (0..n).map(|i| tab(&format!("/{i}.md"))).collect() };
        let windows: Vec<SavedWindow> =
            (0..50).map(|_| window(vec![many_tabs(150), many_tabs(150), many_tabs(10), many_tabs(10)], 3)).collect();
        let s = Session { windows }.restorable(|_| true);
        // 200 tabs a window, so 5 windows reach 1,000 files; the rest are
        // empty and go.
        assert_eq!(s.windows.len(), MAX_FILES / MAX_TABS_PER_WINDOW);
        assert!(s.windows.len() < MAX_WINDOWS);
        for w in &s.windows {
            assert_eq!(w.groups.len(), MAX_GROUPS, "extra groups joined the last");
            assert!(w.focused_group < MAX_GROUPS);
            let tabs: usize = w.groups.iter().map(|g| g.tabs.len()).sum();
            assert_eq!(tabs, MAX_TABS_PER_WINDOW);
        }
        assert_eq!(s.files().count(), MAX_FILES);
        // Fewer, smaller windows: all kept, up to the window limit.
        let small: Vec<SavedWindow> = (0..50).map(|_| window(vec![many_tabs(3)], 0)).collect();
        assert_eq!(Session { windows: small }.restorable(|_| true).windows.len(), MAX_WINDOWS);
    }
}
