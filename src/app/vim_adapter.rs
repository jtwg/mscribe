//! Connects the plain-text Vim engine to the GPUI Kit editor.
//!
//! Keys are taken by a keystroke interceptor, which runs before key bindings
//! and text input, so Vim sees them first. In Normal and Visual modes the
//! editor is read-only, so a key that slips past can never type into the
//! document; Vim's own edits go through the editor's undoable API.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{RangeDecoration, RangeDecorationStyle};
use gpui_kit::*;

use super::Save;
use super::doc::{DocEvent, DocView};
use crate::settings::{Layout, app_dir};
use crate::vim::{self, Command, Ctx, Key, Mode, Vim, history};

/// Translate a GPUI keystroke for Vim. `None` = not a Vim key (e.g. ⌘S),
/// which goes through to the app as usual.
pub(super) fn vim_key(ks: &Keystroke) -> Option<Key> {
    let m = &ks.modifiers;
    if m.platform || m.function {
        return None;
    }
    match ks.key.as_str() {
        "escape" => return Some(Key::Esc),
        "enter" => return Some(Key::Enter),
        "backspace" => return Some(Key::Backspace),
        "up" => return Some(Key::Up),
        "down" => return Some(Key::Down),
        "left" if m.shift || m.alt => return Some(Key::WordLeft),
        "right" if m.shift || m.alt => return Some(Key::WordRight),
        "left" => return Some(Key::Left),
        "right" => return Some(Key::Right),
        "home" => return Some(Key::Home),
        "end" => return Some(Key::End),
        "delete" => return Some(Key::Delete),
        _ => {}
    }
    if m.control {
        if ks.key == "[" {
            return Some(Key::Esc);
        }
        let mut chars = ks.key.chars();
        let c = chars.next()?;
        return chars.next().is_none().then_some(Key::Ctrl(c.to_ascii_lowercase()));
    }
    let s = ks.key_char.as_deref()?;
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(Key::Char(c))
}

/// `:` and `/` history, kept between launches like Vim's viminfo.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct History {
    ex: Vec<String>,
    search: Vec<String>,
}

fn history_path() -> std::path::PathBuf {
    app_dir().join("vim_history.json")
}

fn load_history(vim: &mut Vim) {
    if !crate::settings::Settings::load().remember_vim_history {
        let _ = std::fs::remove_file(history_path());
        return;
    }
    let Ok(text) = std::fs::read_to_string(history_path()) else { return };
    if let Ok(h) = serde_json::from_str::<History>(&text) {
        vim.ex_history = h.ex;
        vim.search_history = h.search;
    }
}

fn save_history(vim: &Vim, remember: bool) {
    if !remember {
        let _ = std::fs::remove_file(history_path());
        return;
    }
    let h = History { ex: vim.ex_history.clone(), search: vim.search_history.clone() };
    if let Ok(text) = serde_json::to_string(&h) {
        let _ = std::fs::create_dir_all(app_dir());
        let _ = crate::fsutil::write_atomic(&history_path(), text.as_bytes());
    }
}

/// Delete the saved `:` and `/` history (Remember Vim History turned off).
pub(super) fn forget_saved_history() {
    let _ = std::fs::remove_file(history_path());
}

/// A fresh engine that keeps the saved command history.
pub(super) fn new_vim() -> Vim {
    let mut vim = Vim::default();
    load_history(&mut vim);
    vim
}

impl DocView {
    pub(super) fn install_vim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let sub = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let Some(view) = view.upgrade() else { return };
            let handled = view.update(cx, |this, cx| this.vim_keystroke(&event.keystroke, window, cx));
            if handled {
                cx.stop_propagation();
            }
        });
        self.subscriptions.push(sub);
        self.apply_vim_mode(cx);
    }

    /// Start Vim afresh after it was turned on or off.
    pub(super) fn reset_vim(&mut self, cx: &mut Context<Self>) {
        self.vim = new_vim();
        self.vim_message = None;
        self.vim_undo.clear();
        self.apply_vim_mode(cx);
        cx.notify();
    }

    /// Forget `:` and `/` history in memory (each document has its own
    /// Vim; the window does this for all of them).
    pub(super) fn forget_vim_history(&mut self) {
        self.vim.ex_history.clear();
        self.vim.search_history.clear();
    }

    /// Returns true if Vim consumed the keystroke.
    fn vim_keystroke(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.settings.vim_enabled || self.file.is_none() && !self.dirty {
            return false;
        }
        let Some(key) = vim_key(ks) else { return false };
        if self.editor.read(cx).focus_handle(cx).is_focused(window) {
            return self.vim_engine_key(key, window, cx);
        }
        // In the preview: Vim's reading keys.
        if self.reading_keys_active(window, cx) {
            return self.reader_key(key, window, cx);
        }
        false
    }

    /// Run a key through the Vim engine, on the editor's text.
    pub(super) fn vim_engine_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let editor = self.editor.read(cx);
        let text = editor.value();
        let cursor = match self.vim.mode {
            Mode::Visual | Mode::VisualLine => self.vim_head.min(text.len()),
            _ => editor.cursor(),
        };
        let page_lines = editor.visible_row_range().map(|r| r.len()).filter(|n| *n > 0).unwrap_or(30);
        let was_mode = self.vim.mode;
        let ran_command_line = self.vim.command_line().is_some() && key == Key::Enter;
        let out = self.vim.handle(key, &Ctx { text: &text, cursor, page_lines });
        if ran_command_line {
            save_history(&self.vim, self.settings.remember_vim_history);
        }
        if !out.handled {
            return false;
        }
        if was_mode == Mode::Insert && self.vim.mode == Mode::Insert {
            return true;
        }
        if history::starts_change(was_mode, self.vim.mode, out.edit.is_some()) {
            self.vim_undo.record(&text, cursor);
        }

        self.vim_message = out.message.map(Into::into);
        if let Some((range, with)) = out.edit {
            self.editor.update(cx, |e, cx| {
                e.set_selected_range(range, cx);
                e.replace(with, window, cx);
            });
        }
        if let Some(c) = out.cursor {
            self.vim_head = c;
            self.editor.update(cx, |e, cx| e.set_selected_range(c..c, cx));
        }
        if let Some(command) = out.command {
            self.run_vim_command(command, window, cx);
        }
        self.apply_vim_mode(cx);
        cx.notify();
        true
    }

    /// Carry out a command from Vim (undo, :w, :q…).
    pub(super) fn run_vim_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Undo(n) => self.vim_undo_redo(true, n, window, cx),
            Command::Redo(n) => self.vim_undo_redo(false, n, window, cx),
            Command::Save => self.save(&Save, window, cx),
            // As in Vim, :q and friends close the one document (its tab;
            // the window with its last tab), never other tabs' changes.
            Command::SaveQuit => self.save_then(window, cx, |_, _, cx| cx.emit(DocEvent::Close)),
            Command::Quit => self.request_close(window, cx),
            Command::ForceQuit => {
                self.dirty = false;
                cx.emit(DocEvent::Close);
            }
            Command::FocusSide(side) => cx.emit(DocEvent::FocusSide(side)),
            Command::SplitRight => cx.emit(DocEvent::SplitRight),
            Command::FileInfo => {
                let name = self.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
                let (line, col, lines) = self.cursor_line_col(cx);
                let message = vim::file_info(name.as_deref(), self.dirty, line, col, lines);
                self.vim_message = Some(crate::links::display_safe(&message).into());
            }
        }
    }

    /// The cursor's line and column (from 1; the column in characters) and
    /// the number of lines, from the editor's rope without copying the text.
    /// In Visual mode, Vim's cursor is the moving end of the selection.
    pub(super) fn cursor_line_col(&self, cx: &App) -> (usize, usize, usize) {
        let e = self.editor.read(cx);
        let visual = self.settings.vim_enabled && matches!(self.vim.mode, Mode::Visual | Mode::VisualLine);
        line_col(e.text(), if visual { self.vim_head } else { e.cursor() })
    }

    /// Whether undo should go through Vim's history (Vim on, a document open).
    pub(super) fn vim_owns_undo(&self) -> bool {
        self.settings.vim_enabled && (self.file.is_some() || self.dirty)
    }

    /// Undo or redo `count` whole changes from Vim's history. Also used for
    /// ⌘Z and Edit → Undo while Vim is on.
    pub(super) fn vim_undo_redo(&mut self, undo: bool, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let e = self.editor.read(cx);
            (e.value().to_string(), e.cursor())
        };
        let snap =
            if undo { self.vim_undo.undo(&text, cursor, count) } else { self.vim_undo.redo(&text, cursor, count) };
        let Some(snap) = snap else {
            self.vim_message = Some(if undo { "Already at oldest change" } else { "Already at newest change" }.into());
            cx.notify();
            return;
        };
        // Apply only the difference, so the rest of the document and the
        // scroll position stay put.
        let (range, with) = vim::diff_edit(&text, &snap.text);
        let c = vim::text::clamp_normal(&snap.text, snap.cursor);
        self.vim.mode = Mode::Normal;
        self.vim_head = c;
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(range, cx);
            e.replace(with, window, cx);
            e.set_selected_range(c..c, cx);
        });
        self.apply_vim_mode(cx);
        cx.notify();
    }

    /// Match the editor to the Vim mode: read-only outside Insert, the
    /// Visual selection, and a block cursor in Normal mode.
    pub(super) fn apply_vim_mode(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.vim_enabled;
        let mode = self.vim.mode;
        self.editor.update(cx, |e, cx| e.set_readonly(enabled && mode != Mode::Insert, cx));
        if enabled && matches!(mode, Mode::Visual | Mode::VisualLine) {
            let text = self.editor.read(cx).value();
            if let Some((range, reversed)) = self.vim.visual_selection(&text, self.vim_head) {
                let head = self.vim_head;
                self.editor.update(cx, |e, cx| {
                    e.set_selected_range_with_direction(range, reversed, cx);
                    // Selecting scrolls to the selection's fixed end; keep
                    // the end that moves (Vim's cursor) in view instead.
                    e.reveal_offset(head, cx);
                });
            }
        }
        self.block_cursor_at = None;
        self.sync_vim_cursor(cx);
    }

    /// Draw (or clear) the Normal-mode block cursor where the editor's cursor is.
    pub(super) fn sync_vim_cursor(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let want = (self.settings.vim_enabled && self.vim.mode == Mode::Normal).then(|| {
            let text = editor.value();
            let c = editor.cursor().min(text.len());
            let end = vim::text::next(&text, c);
            // On an empty line, draw over the newline so the cursor shows.
            c..if end > c { end } else { (c + 1).min(text.len()).max(c) }
        });
        if want == self.block_cursor_at {
            return;
        }
        self.block_cursor_at = want.clone();
        let color = cx.theme().caret.opacity(0.45);
        let decorations = match want {
            Some(range) if range.end > range.start => {
                vec![RangeDecoration::new(range).with_style(RangeDecorationStyle::Fill).with_color(color)]
            }
            _ => Vec::new(),
        };
        match &self.block_cursor {
            Some(collection) => collection.set(decorations, cx),
            None => {
                let collection = self.editor.update(cx, |e, cx| e.create_range_decorations_collection(decorations, cx));
                self.block_cursor = Some(collection);
            }
        }
    }

    /// The Vim part of the status bar: mode, then the command line, a
    /// message, or keys typed so far.
    pub(super) fn vim_status(&self) -> Option<VimStatus> {
        if !self.settings.vim_enabled {
            return None;
        }
        // In the Read view, the reading keys.
        let reading = self.preview_shown() && self.settings.layout == Layout::Read;
        let mode = if reading { "READ".into() } else { self.vim.mode.label().into() };
        if let Some((before, after)) = self.vim.command_line_parts() {
            return Some(VimStatus { mode, text: before.into(), command_line_after: Some(after.into()) });
        }
        let pending =
            if reading && self.vim.pending_keys().is_empty() { self.reader.pending() } else { self.vim.pending_keys() };
        let text = self.vim_message.as_ref().map(|m| m.to_string()).unwrap_or(pending);
        Some(VimStatus { mode, text: text.into(), command_line_after: None })
    }
}

/// What the status bar shows for Vim.
pub(super) struct VimStatus {
    pub mode: SharedString,
    /// The message or pending keys; on the command line, the part before the cursor.
    pub text: SharedString,
    /// On the command line: the part from the cursor on.
    pub command_line_after: Option<SharedString>,
}
/// The line and column (from 1; the column in characters) of byte `offset`,
/// and the number of lines, using the rope's index rather than the text.
pub(super) fn line_col(rope: &gpui_kit::component::input::Rope, offset: usize) -> (usize, usize, usize) {
    use gpui_kit::component::input::RopeExt as _;
    let position = rope.offset_to_position(offset);
    // A final newline ends the last line; it doesn't start another.
    let mut lines = rope.lines_len();
    if lines > 1 && rope.char_at(rope.len().saturating_sub(1)) == Some('\n') {
        lines -= 1;
    }
    (position.line as usize + 1, position.character as usize + 1, lines)
}

#[cfg(test)]
mod line_col_tests {
    use super::line_col;
    use gpui_kit::component::input::Rope;

    #[test]
    fn lines_and_character_columns() {
        let rope = Rope::from("ab\ncafé ✓ x\n");
        assert_eq!(line_col(&rope, 0), (1, 1, 2));
        assert_eq!(line_col(&rope, 4), (2, 2, 2), "line 2, after 'c'");
        // After "café ✓ ": é and ✓ are one column each, though several bytes.
        let x = "ab\ncafé ✓ ".len();
        assert_eq!(line_col(&rope, x), (2, 8, 2));
        assert_eq!(line_col(&Rope::from(""), 0), (1, 1, 1));
        assert_eq!(line_col(&Rope::from("no newline"), 3).2, 1);
    }
}
