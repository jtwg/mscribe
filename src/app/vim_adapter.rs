//! Connects Neovim (see `crate::nvim`) to the GPUI Kit editor.
//!
//! Keys are taken by a keystroke interceptor, which runs before key bindings
//! and text input, so Vim sees them first, and sent to the document's
//! Neovim buffer; the text, cursor, mode and selection that come back are
//! shown in the editor. While Vim is on the editor is read-only, so a key
//! that slips past can never type into the document; Neovim's changes go
//! through the editor's API.
//!
//! Changes made outside Vim (a reload from disk, Find and Replace, the
//! table editor) and cursor moves (a click, Find) reach Neovim before the
//! next key.

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use std::rc::Rc;

use gpui_kit::base::input::{TextInput, TextInputHook};
use gpui_kit::component::input::{RangeDecoration, RangeDecorationStyle, Rope, RopeExt as _, TextDecoration};
use gpui_kit::*;

use super::Save;
use super::doc::{DocEvent, DocView};
use crate::nvim::{self, Change, Mode, Request, Screen, Session, State};
use crate::settings::Layout;
use crate::vim::{Command, Key, Side};

/// Neovim, shared by every window; started the first time Vim gets a key.
#[derive(Default)]
pub(super) struct NvimHost {
    session: Option<Session>,
    /// Why Neovim couldn't be started, once it was tried.
    failed: Option<String>,
}
impl Global for NvimHost {}

impl NvimHost {
    /// The running session, started (or restarted, if it stopped) as needed,
    /// with the saved `:` and `/` history if it's kept (`remember`).
    fn session(&mut self, remember: bool) -> Result<&mut Session, String> {
        if self.session.as_mut().is_some_and(|s| !s.alive()) {
            self.session = None;
        }
        if self.session.is_none() {
            if let Some(err) = &self.failed {
                return Err(err.clone());
            }
            // The tests don't read the Mac's clipboard.
            let read: nvim::ReadClipboard = if cfg!(test) { std::sync::Arc::new(|| None) } else { std::sync::Arc::new(read_clipboard) };
            match Session::start(200, 60, read) {
                Ok(mut s) => {
                    if remember {
                        let h = load_history();
                        s.add_history(&h.ex, &h.search)?;
                    } else {
                        forget_saved_history();
                    }
                    self.session = Some(s);
                }
                Err(err) => {
                    self.failed = Some(err.clone());
                    return Err(err);
                }
            }
        }
        Ok(self.session.as_mut().unwrap())
    }
}

/// The clipboard's text as mscribe last read or wrote it, by the
/// clipboard's change count then.
static CLIPBOARD: std::sync::Mutex<Option<(isize, Option<String>)>> = std::sync::Mutex::new(None);

/// The clipboard's text, for Neovim to paste (on the RPC thread, when it
/// does). Not what a password manager or the like marks as concealed or
/// transient (nspasteboard.org).
///
/// macOS may ask the user first, as this isn't ⌘V, so it's read only when
/// it changed since mscribe last read or wrote it (the change count and
/// the kinds of data on it can be looked at without asking). If the user
/// says no, it isn't asked again until something else is copied.
fn read_clipboard() -> Option<String> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::NSString;
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        let count = pasteboard.changeCount();
        let mut known = CLIPBOARD.lock().ok()?;
        if let Some((seen, text)) = known.as_ref()
            && *seen == count
        {
            return text.clone();
        }
        let private = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"];
        let text = if pasteboard.types().is_some_and(|ts| ts.iter().any(|t| private.contains(&t.to_string().as_str()))) {
            None
        } else {
            // NSPasteboardTypeString.
            pasteboard.stringForType(&NSString::from_str("public.utf8-plain-text")).map(|s| s.to_string())
        };
        *known = Some((count, text.clone()));
        text
    })
}

/// What mscribe just put on the clipboard: Neovim pastes it without
/// reading the clipboard again.
fn wrote_clipboard(text: String) {
    use objc2_app_kit::NSPasteboard;
    let count = objc2::rc::autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount());
    if let Ok(mut known) = CLIPBOARD.lock() {
        *known = Some((count, Some(text)));
    }
}

const NO_TERMINAL: &str = "mscribe's Vim has no terminal";

/// Input held while Neovim waits for mscribe.
enum Held {
    Keys(String),
    Paste(String),
}

/// A document's side of Vim.
#[derive(Default)]
pub(super) struct VimDoc {
    pub mode: Mode,
    /// Waiting for more keys (an operator, `"`, the command line).
    pub pending: bool,
    /// Its Neovim buffer: (session generation, buffer).
    buf: Option<(u64, i64)>,
    tick: u64,
    /// The text both sides last agreed on (a rope: copying it is cheap).
    synced: Option<Rope>,
    /// Where Neovim last put the cursor; the editor's cursor elsewhere
    /// means it was moved outside Vim (a click), so Neovim's moves to it.
    cursor: Option<usize>,
    /// The saved state last told to Neovim (for Ctrl-G's [Modified]).
    modified: Option<bool>,
    /// Visual block's ranges, one per line.
    block: Vec<Range<usize>>,
    /// The view both sides last agreed on: the line at the top (from 0) and
    /// how many lines are shown.
    view: Option<(usize, usize)>,
    /// The editor's selection as Vim last left it; a different one, not
    /// empty, was made with the mouse, and is Visual mode's from the next key.
    selection: Option<Range<usize>>,
    /// Whether there's such a selection (it shows as VISUAL).
    mouse_selection: bool,
    /// Whether the editor's text input comes to Vim (`vim_text_input`).
    text_input_hooked: bool,
    /// Text an input method (or a dead key) is composing, not yet typed.
    pub composing: Option<String>,
    /// Neovim is waiting for mscribe (macOS asking whether it may read the
    /// clipboard): what's typed meanwhile, sent once that's done.
    waiting: bool,
    held: Vec<Held>,
    /// The command line, message and pending keys after this document's
    /// last key.
    pub screen: Screen,
}

impl VimDoc {
    /// The `:` or `/` line split at its cursor: (prompt and text before the
    /// cursor, text after it).
    pub fn command_line_parts(&self) -> Option<(String, String)> {
        let (prompt, text, pos) = self.screen.cmdline.as_ref()?;
        let pos = (*pos).min(text.len());
        let pos = (0..=pos).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        Some((format!("{prompt}{}", &text[..pos]), text[pos..].to_string()))
    }

    pub fn command_line_open(&self) -> bool {
        self.screen.cmdline.is_some()
    }

    /// Keys typed so far for an unfinished command, e.g. `2d`.
    pub fn pending_keys(&self) -> &str {
        &self.screen.showcmd
    }
}

/// A GPUI keystroke in Neovim's key notation. `None` = not a Vim key
/// (⌘S and the like), which goes through to the app as usual.
pub(super) fn nvim_key(ks: &Keystroke) -> Option<String> {
    let m = &ks.modifiers;
    if m.platform || m.function {
        return None;
    }
    let special = match ks.key.as_str() {
        "escape" => Some("Esc"),
        "enter" => Some("CR"),
        "backspace" => Some("BS"),
        "tab" => Some("Tab"),
        "up" => Some("Up"),
        "down" => Some("Down"),
        "left" => Some("Left"),
        "right" => Some("Right"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "delete" => Some("Del"),
        "pageup" => Some("PageUp"),
        "pagedown" => Some("PageDown"),
        "space" if m.control => Some("Space"),
        _ => None,
    };
    let mut mods = String::new();
    if m.control {
        mods.push_str("C-");
    }
    if let Some(name) = special {
        if m.shift {
            mods.push_str("S-");
        }
        if m.alt {
            mods.push_str("M-");
        }
        return Some(format!("<{mods}{name}>"));
    }
    if m.control {
        let mut chars = ks.key.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        if m.shift {
            mods.push_str("S-");
        }
        let c = if c == '<' { "lt".to_string() } else { c.to_ascii_lowercase().to_string() };
        return Some(format!("<{mods}{c}>"));
    }
    let typed = ks.key_char.as_deref()?;
    (!typed.is_empty()).then(|| escape(typed))
}

/// Text typed as-is: `<` must be written `<lt>`.
/// A key that types text (no Control or ⌘; Option can make a character
/// or start a dead key).
fn is_text_key(ks: &Keystroke) -> bool {
    let m = &ks.modifiers;
    !m.control
        && !m.platform
        && !m.function
        && (m.alt || ks.key_char.as_deref().is_some_and(|c| !c.is_empty() && c.chars().all(|c| !c.is_control())))
}

fn escape(text: &str) -> String {
    text.replace('<', "<lt>")
}

/// A key of the reading keys (in the preview) for Neovim.
fn key_notation(key: &Key) -> String {
    match key {
        Key::Char(c) => escape(&c.to_string()),
        Key::Ctrl(c) => format!("<C-{c}>"),
        Key::Esc => "<Esc>".into(),
        Key::Enter => "<CR>".into(),
        Key::Backspace => "<BS>".into(),
        Key::Up => "<Up>".into(),
        Key::Down => "<Down>".into(),
        Key::Left => "<Left>".into(),
        Key::Right => "<Right>".into(),
        Key::WordLeft => "<S-Left>".into(),
        Key::WordRight => "<S-Right>".into(),
        Key::Home => "<Home>".into(),
        Key::End => "<End>".into(),
        Key::Delete => "<Del>".into(),
    }
}

/// Translate a GPUI keystroke for the preview's reading keys.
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

/// `:` and `/` history, kept between launches like Vim's viminfo, oldest
/// first.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct History {
    ex: Vec<String>,
    search: Vec<String>,
}

/// Most of each kept.
const HISTORY_KEPT: usize = 200;

fn history_path() -> std::path::PathBuf {
    crate::settings::app_dir().join("vim_history.json")
}

fn load_history() -> History {
    std::fs::read_to_string(history_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_history(s: &mut Session) -> Result<(), String> {
    let (ex, search) = s.history_lists(HISTORY_KEPT)?;
    if let Ok(text) = serde_json::to_string(&History { ex, search }) {
        let _ = std::fs::create_dir_all(crate::settings::app_dir());
        let _ = crate::fsutil::write_atomic(&history_path(), text.as_bytes());
    }
    Ok(())
}

/// Delete the saved `:` and `/` history (Remember history turned off).
pub(super) fn forget_saved_history() {
    let _ = std::fs::remove_file(history_path());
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
        // The document's Neovim buffer goes with it.
        let release = cx.on_release(|this: &mut DocView, cx: &mut App| this.drop_vim_buffer(cx));
        self.subscriptions.push(release);
        self.apply_vim_mode(cx);
    }

    /// Start Vim afresh: turned on or off, or a new document loaded.
    pub(super) fn reset_vim(&mut self, cx: &mut Context<Self>) {
        self.drop_vim_buffer(cx);
        // Whether the editor's text input comes to Vim is the editor's state,
        // not this document's Vim's: kept, so apply_vim_mode knows to take
        // it away (a help page opened with Vim on kept it, and typed into
        // Neovim).
        let hooked = self.vim.text_input_hooked;
        self.vim = VimDoc::default();
        self.vim.text_input_hooked = hooked;
        self.vim_message = None;
        self.apply_vim_mode(cx);
        cx.notify();
    }

    fn drop_vim_buffer(&mut self, cx: &mut App) {
        let Some((generation, buf)) = self.vim.buf.take() else { return };
        if let Some(host) = cx.try_global::<NvimHost>().is_some().then(|| cx.global_mut::<NvimHost>())
            && let Some(s) = host.session.as_mut()
            && s.generation == generation
        {
            s.delete_buffer(buf);
        }
    }

    /// The document's file moved or was saved under a new name: Neovim's
    /// buffer is renamed to match (Ctrl-G shows it).
    pub(super) fn rename_vim_buffer(&mut self, path: &std::path::Path, cx: &mut App) {
        let Some((generation, buf)) = self.vim.buf else { return };
        if let Some(s) = cx.default_global::<NvimHost>().session.as_mut()
            && s.generation == generation
        {
            s.rename_buffer(buf, Some(path));
        }
    }

    /// Kill Neovim, as a crash would.
    #[cfg(test)]
    pub(super) fn kill_neovim_for_tests(&mut self, cx: &mut App) {
        if let Some(s) = cx.global_mut::<NvimHost>().session.as_mut() {
            s.kill();
        }
    }

    #[cfg(test)]
    pub(super) fn vim_block_for_tests(&self) -> Vec<Range<usize>> {
        self.vim.block.clone()
    }

    /// The `:` and `/` history, newest last.
    #[cfg(test)]
    pub(super) fn vim_history_for_tests(&mut self, cx: &mut App) -> Vec<String> {
        cx.default_global::<NvimHost>().session.as_mut().map(|s| s.history()).unwrap_or_default()
    }

    /// Forget `:` and `/` history (Remember Vim History turned off).
    pub(super) fn forget_vim_history(&mut self, cx: &mut App) {
        if let Some(s) = cx.try_global::<NvimHost>().is_some().then(|| cx.global_mut::<NvimHost>()).and_then(|h| h.session.as_mut()) {
            s.forget_history();
        }
    }

    /// Returns true if Vim consumed the keystroke.
    fn vim_keystroke(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.vim_active() || self.file.is_none() && !self.dirty {
            return false;
        }
        if self.editor.read(cx).focus_handle(cx).is_focused(window) {
            // Typing goes through macOS's text input (vim_text_input), so
            // input methods, dead keys and press-and-hold accents work:
            // everything while something's being composed, and text keys
            // where Vim takes text.
            if self.vim.composing.is_some() || self.vim.mode.takes_text() && is_text_key(ks) {
                return false;
            }
            let Some(keys) = nvim_key(ks) else { return false };
            return self.vim_input(&keys, window, cx);
        }
        // In the preview: Vim's reading keys.
        if self.reading_keys_active(window, cx) {
            let Some(key) = vim_key(ks) else { return false };
            return self.reader_key(key, window, cx);
        }
        false
    }

    /// Text from macOS's text input while Vim has the editor: typed, from an
    /// input method, a dead key or press-and-hold. Typed into Neovim;
    /// what's still being composed is shown in the status bar.
    fn vim_text_input(&mut self, input: TextInput, window: &mut Window, cx: &mut Context<Self>) {
        // Only to a document Vim has.
        if !self.vim_active() {
            return;
        }
        match input {
            TextInput::Insert(text) => {
                self.vim.composing = None;
                if text.is_empty() {
                } else if self.vim.mode.takes_text() && !text.chars().any(char::is_control) {
                    // Typed (keys, an input method): as keys, so `.` repeats it.
                    self.vim_input(&escape(&text), window, cx);
                } else {
                    // Text that isn't typed in Insert mode or on the command
                    // line (dictation, the Character Viewer, a text
                    // expander), or has line breaks or other control
                    // characters: pasted, so it's text and never commands.
                    self.vim_paste(&text, window, cx);
                }
            }
            TextInput::Mark(text) => self.vim.composing = (!text.is_empty()).then_some(text),
        }
        cx.notify();
    }

    /// A reading key that goes to Vim (`:`, Ctrl-W, Ctrl-G in the preview).
    pub(super) fn vim_reader_key(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.vim_input(&key_notation(key), window, cx)
    }

    /// Send keys (Neovim's notation) to this document's buffer and show
    /// what comes back. Returns whether Vim took them.
    pub(super) fn vim_input(&mut self, keys: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.vim.waiting {
            self.vim.held.push(Held::Keys(keys.to_string()));
            return true;
        }
        self.vim_exchange(window, cx, |s, buf, tick| s.input(buf, keys, tick))
    }

    /// ⌘V while Vim is on: the clipboard's text, as if typed.
    pub(super) fn vim_paste(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim.waiting {
            self.vim.held.push(Held::Paste(text.to_string()));
            return;
        }
        self.vim_exchange(window, cx, |s, buf, tick| s.paste(buf, text, tick));
    }

    /// Neovim is waiting for mscribe (macOS is asking the user whether
    /// mscribe may read the clipboard): hold what's typed, and carry on
    /// once it's done, without holding up the app meanwhile.
    fn wait_for_neovim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vim_message = Some("Waiting for the clipboard…".into());
        cx.notify();
        if self.vim.waiting {
            return;
        }
        self.vim.waiting = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let waiting = this.update(cx, |_, cx| {
                    cx.default_global::<NvimHost>().session.as_ref().is_some_and(Session::waiting_on_us)
                });
                if !waiting.unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update_in(cx, |d, window, cx| {
                d.vim.waiting = false;
                d.vim_message = None;
                let held = std::mem::take(&mut d.vim.held);
                // What Neovim did meanwhile, then what was typed.
                d.vim_input("", window, cx);
                for input in held {
                    match input {
                        Held::Keys(keys) => {
                            d.vim_input(&keys, window, cx);
                        }
                        Held::Paste(text) => d.vim_paste(&text, window, cx),
                    }
                }
            });
        })
        .detach();
    }

    fn vim_exchange(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        send: impl FnOnce(&mut Session, i64, &mut u64) -> Result<State, String>,
    ) -> bool {
        let (text, editor_cursor) = {
            let e = self.editor.read(cx);
            (e.text().clone(), e.cursor())
        };
        let file = self.file.clone();
        let dirty = self.dirty;
        let view = self.editor_view(cx);
        let use_clipboard = self.settings.vim_clipboard;
        let remember = self.settings.remember_vim_history;
        // A selection made with the mouse: (anchor, head), both selected.
        let mouse_selection = self.vim.mouse_selection.then(|| {
            let e = self.editor.read(cx);
            let (range, reversed) = (e.selected_range(), e.is_selection_reversed());
            let point = |offset: usize| {
                let p = text.offset_to_point(offset);
                (p.row, p.column)
            };
            let last = text.floor_char_boundary(range.end.saturating_sub(1)).max(range.start);
            if reversed { (point(last), point(range.start)) } else { (point(range.start), point(last)) }
        });
        let doc = &mut self.vim;
        let result = cx.default_global::<NvimHost>().session(remember).and_then(|s| {
            // This document's buffer, made (again, if Neovim restarted).
            if doc.buf.is_none_or(|(g, _)| g != s.generation) {
                let buf = s.create_buffer(&text.to_string(), file.as_deref())?;
                doc.buf = Some((s.generation, buf));
                doc.tick = s.tick(buf);
                doc.synced = Some(text.clone());
                doc.cursor = None;
                doc.modified = None;
            }
            let buf = doc.buf.unwrap().1;
            // What changed outside Vim since the last key, unless Neovim is
            // in the middle of a command.
            let between_commands = !doc.pending && !doc.mode.is_typing() && !doc.mode.is_visual();
            if between_commands || !s.is_current(buf) {
                if doc.synced.as_ref() != Some(&text) {
                    s.set_text(buf, &text.to_string())?;
                    doc.tick = s.tick(buf);
                    doc.synced = Some(text.clone());
                }
                let moved = doc.cursor != Some(editor_cursor);
                let cursor = moved.then(|| {
                    let point = text.offset_to_point(editor_cursor);
                    (point.row, point.column)
                });
                // The editor scrolled, or was resized, since.
                let new_view = view.filter(|v| doc.view != Some(*v));
                s.prepare(buf, cursor, (doc.modified != Some(dirty)).then_some(dirty), new_view)?;
                doc.modified = Some(dirty);
                if new_view.is_some() {
                    doc.view = new_view;
                }
            }
            if let Some((anchor, head)) = mouse_selection {
                s.select(buf, anchor, head)?;
                doc.mouse_selection = false;
            }
            s.use_clipboard(use_clipboard)?;
            let had_command_line = doc.screen.cmdline.is_some();
            let state = send(s, buf, &mut doc.tick)?;
            if state.lost {
                // Made again, from the editor's text, at the next key.
                s.delete_buffer(buf);
                doc.buf = None;
            }
            doc.screen = s.screen.clone();
            // A `:` or `/` line just closed: keep the history it added to.
            if remember && had_command_line && doc.screen.cmdline.is_none() {
                save_history(s)?;
            }
            let requests = s.take_requests();
            Ok((state, requests, s.take_copied()))
        });
        let (state, requests, copied) = match result {
            Ok(r) => r,
            Err(err) if err == nvim::rpc::WAITING => {
                self.wait_for_neovim(window, cx);
                return true;
            }
            Err(err) => {
                // Without Neovim, keys type as usual (the editor isn't
                // read-only then).
                self.vim_message = Some(format!("Vim isn't available: {err}").into());
                self.apply_vim_mode(cx);
                cx.notify();
                return false;
            }
        };
        if let Some(text) = copied {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            if !cfg!(test) {
                wrote_clipboard(text);
            }
        }
        let lost = state.lost;
        self.show_vim_state(state, window, cx);
        if lost {
            // Its buffer became a terminal (the request about it names
            // that buffer, gone now).
            self.vim_message = Some(NO_TERMINAL.into());
        }
        for (buf, request) in requests {
            if self.vim.buf.is_some_and(|(_, b)| b == buf) {
                self.run_vim_request(request, window, cx);
            }
        }
        true
    }

    /// Show Neovim's text, cursor, mode and selection in the editor.
    fn show_vim_state(&mut self, state: State, window: &mut Window, cx: &mut Context<Self>) {
        self.vim.mode = state.mode;
        self.vim.pending = state.blocking;
        self.vim_message = self.vim.screen.message.clone().map(|m| crate::links::display_safe(&m).into());
        match state.change {
            Some(Change::Text(new)) => {
                let old = self.editor.read(cx).value().to_string();
                if old != new {
                    let (range, with) = crate::vim::diff_edit(&old, &new);
                    self.replace_for_vim(range, &with, window, cx);
                }
            }
            Some(Change::Lines { edits, eol }) => {
                for edit in &edits {
                    let (range, with) = {
                        let text = self.editor.read(cx).text();
                        // Neovim's lines: a final line break ends the last.
                        let lines = text.lines_len() - usize::from(eol);
                        nvim::edit_range(edit, text.len(), lines, eol, |k| text.line_start_offset(k))
                    };
                    self.replace_for_vim(range, &with, window, cx);
                }
            }
            None => {}
        }
        self.vim.synced = Some(self.editor.read(cx).text().clone());
        if !state.blocking {
            // Neovim scrolled (`zz`, Ctrl-E, a jump): the editor too, rather
            // than just showing the cursor.
            let scrolled = self.vim.view.is_some_and(|(top, _)| top != state.top);
            if let Some(view) = self.vim.view.as_mut() {
                view.0 = state.top;
            }
            let text = self.editor.read(cx).text().clone();
            let cursor = offset_in(&text, state.cursor.0, state.cursor.1);
            self.vim.cursor = Some(cursor);
            self.vim_head = cursor;
            self.vim.block.clear();
            let regions: Vec<Range<usize>> = state
                .visual
                .iter()
                .map(|&(line, start, end)| {
                    let from = offset_in(&text, line, start);
                    let to = match end {
                        Some(end) => offset_in(&text, line, end).max(from),
                        None => text.line_end_offset(line),
                    };
                    from..to
                })
                .collect();
            match state.mode {
                // One selection, so ⌘C copies it.
                Mode::Visual | Mode::VisualLine if !regions.is_empty() => {
                    let start = regions.first().unwrap().start;
                    let last = regions.last().unwrap();
                    let mut end = last.end;
                    if state.mode == Mode::VisualLine && end < text.len() {
                        end += 1;
                    }
                    let reversed = cursor <= start && end > start + 1;
                    self.editor.update(cx, |e, cx| {
                        e.set_selected_range_with_direction(start..end, reversed, cx);
                        if !scrolled {
                            e.reveal_offset(cursor, cx);
                        }
                    });
                }
                Mode::VisualBlock => {
                    self.vim.block = regions;
                    self.editor.update(cx, |e, cx| {
                        e.set_selected_range(cursor..cursor, cx);
                        if !scrolled {
                            e.reveal_offset(cursor, cx);
                        }
                    });
                }
                _ => {
                    self.editor.update(cx, |e, cx| {
                        e.set_selected_range(cursor..cursor, cx);
                        if !scrolled {
                            e.reveal_offset(cursor, cx);
                        }
                    });
                }
            }
            if scrolled {
                self.vim_scroll_to(state.top, 4, window, cx);
            }
            self.vim.selection = Some(self.editor.read(cx).selected_range());
            self.vim.mouse_selection = false;
        }
        self.apply_vim_mode(cx);
        cx.notify();
    }

    /// Replace `range` with `with` in the editor, for Neovim (only when
    /// it differs, so the document isn't marked changed for nothing).
    fn replace_for_vim(&mut self, range: Range<usize>, with: &str, window: &mut Window, cx: &mut Context<Self>) {
        let same = {
            let text = self.editor.read(cx).text();
            range.end <= text.len() && text.slice(range.clone()) == with
        };
        if !same {
            self.editor.update(cx, |e, cx| {
                e.set_selected_range(range, cx);
                e.replace(with.to_string(), window, cx);
            });
        }
    }

    /// The editor's view: the first source line wholly shown and how many
    /// are (wrapped lines count once); `None` before it's laid out.
    fn editor_view(&self, cx: &App) -> Option<(usize, usize)> {
        let e = self.editor.read(cx);
        let bounds = e.input_bounds();
        let (top, bottom) = (bounds.top() - px(0.5), bounds.bottom() + px(0.5));
        // Visible rows count wrapped lines, so source lines are at or before.
        let mut line = e.visible_row_range()?.start;
        while line > 0 && e.row_bounds(line).is_none() {
            line -= 1;
        }
        while line > 0 && e.row_bounds(line - 1).is_some_and(|b| b.top() >= top) {
            line -= 1;
        }
        while e.row_bounds(line)?.top() < top {
            line += 1;
        }
        let mut rows = 0;
        while e.row_bounds(line + rows).is_some_and(|b| b.bottom() <= bottom) {
            rows += 1;
        }
        Some((line, rows.max(1)))
    }

    /// Scroll the editor so `line` is at its top, as Neovim's window is,
    /// over a few frames if it's far (it isn't laid out yet). Then the
    /// cursor is made visible, in case wrapped lines pushed it off.
    fn vim_scroll_to(&mut self, line: usize, tries: u8, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim.view.is_none_or(|(top, _)| top != line) {
            return; // Scrolled elsewhere since.
        }
        if self.scroll_editor_to_line(line as f32, cx) || tries == 0 {
            let head = self.vim_head;
            self.editor.update(cx, |e, cx| e.reveal_offset(head, cx));
            return;
        }
        cx.on_next_frame(window, move |this, window, cx| this.vim_scroll_to(line, tries - 1, window, cx));
    }

    /// Carry out something Neovim asked of mscribe.
    fn run_vim_request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let command = match request {
            Request::Save => Command::Save,
            Request::Quit => Command::Quit,
            Request::ForceQuit => Command::ForceQuit,
            Request::SaveQuit => Command::SaveQuit,
            Request::FocusLeft => Command::FocusSide(Side::Left),
            Request::FocusRight => Command::FocusSide(Side::Right),
            Request::FocusOther => Command::FocusSide(Side::Other),
            Request::SplitRight => Command::SplitRight,
            Request::SplitBelow => {
                self.vim_message = Some("mscribe splits side by side only: Ctrl-W v".into());
                cx.notify();
                return;
            }
            Request::OpenLink(href) => {
                if href.trim().is_empty() {
                    self.vim_message = Some("No link under the cursor".into());
                    cx.notify();
                } else {
                    self.follow_link(href.trim(), window, cx);
                }
                return;
            }
            Request::NoTerminal => {
                self.vim_message = Some(NO_TERMINAL.into());
                cx.notify();
                return;
            }
            Request::RefusedWrite => {
                self.vim_message = Some("mscribe writes only this document, to its own file (:w)".into());
                cx.notify();
                return;
            }
        };
        self.run_vim_command(command, window, cx);
    }

    /// Carry out a command from Vim (:w, :q…).
    pub(super) fn run_vim_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Save => self.save(&Save, window, cx),
            // As in Vim, :q and friends close the one document (its tab,
            // as ⌘W does), never other tabs' changes.
            Command::SaveQuit => self.save_then(window, cx, |_, _, cx| cx.emit(DocEvent::Close)),
            Command::Quit => self.request_close(window, cx),
            Command::ForceQuit => {
                self.dirty = false;
                cx.emit(DocEvent::Close);
            }
            Command::FocusSide(side) => cx.emit(DocEvent::FocusSide(side)),
            Command::SplitRight => cx.emit(DocEvent::SplitRight),
        }
    }

    /// The cursor's line and column (from 1; the column in characters) and
    /// the number of lines, from the editor's rope without copying the text.
    /// In Visual mode, Vim's cursor is the moving end of the selection.
    pub(super) fn cursor_line_col(&self, cx: &App) -> (usize, usize, usize) {
        let e = self.editor.read(cx);
        let visual = self.vim_active() && self.vim.mode.is_visual();
        line_col(e.text(), if visual { self.vim_head } else { e.cursor() })
    }

    /// Whether undo should go through Vim (Vim on, a document open).
    /// Vim has this document: it's on, and this isn't a help page (those
    /// are read-only, and Vim would edit them).
    pub(super) fn vim_active(&self) -> bool {
        self.settings.vim_enabled && !self.is_help()
    }

    /// One of mscribe's help pages, which are read-only.
    pub(super) fn is_help(&self) -> bool {
        let Some(file) = self.file.as_ref() else { return false };
        let mut known = self.help_page.borrow_mut();
        match known.as_ref() {
            Some((for_file, help)) if for_file == file => *help,
            _ => {
                let help = crate::help::is_help(file);
                *known = Some((file.clone(), help));
                help
            }
        }
    }

    pub(super) fn vim_owns_undo(&self) -> bool {
        self.vim_active() && (self.file.is_some() || self.dirty)
    }

    /// ⌘Z and ⌘⇧Z (Edit › Undo, Redo) while Vim is on: Neovim's undo, from
    /// Normal mode.
    pub(super) fn vim_undo_redo(&mut self, undo: bool, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        let n = if count > 1 { count.to_string() } else { String::new() };
        let key = if undo { "u" } else { "<C-r>" };
        self.vim_input(&format!("<C-\\><C-n>{n}{key}"), window, cx);
    }

    /// End whatever Vim command is half-typed, and Insert or Visual mode,
    /// as Esc would: the editor went off screen, and a half-typed command
    /// mustn't run later, on keys typed after coming back (security review
    /// #10). Ending them doesn't change the text.
    pub(super) fn cancel_vim(&mut self, cx: &mut Context<Self>) {
        let Some((generation, buf)) = self.vim.buf else { return };
        if !self.vim.pending && self.vim.mode == Mode::Normal {
            return;
        }
        if let Some(s) = cx.default_global::<NvimHost>().session.as_mut()
            && s.generation == generation
        {
            let mut tick = self.vim.tick;
            let _ = s.input(buf, "<C-\\><C-n>", &mut tick);
        }
        self.vim.mode = Mode::Normal;
        self.vim.pending = false;
        self.vim.screen = Screen::default();
        self.vim.block.clear();
        self.apply_vim_mode(cx);
        cx.notify();
    }

    /// Match the editor to Vim: read-only while it's on (unless Neovim
    /// couldn't start), the Visual block, and a block cursor outside
    /// Insert mode.
    pub(super) fn apply_vim_mode(&mut self, cx: &mut Context<Self>) {
        let available = cx.try_global::<NvimHost>().is_none_or(|h| h.failed.is_none());
        let vim = self.vim_active() && available;
        // Help pages are read-only, Vim or not.
        let help = self.is_help();
        self.editor_readonly = vim || help;
        self.editor.update(cx, |e, cx| e.set_readonly(vim || help, cx));
        let readonly = vim;
        // Text input comes to Vim while it has the editor. The hook runs
        // while the editor is being changed, so it waits until that's done.
        if readonly != self.vim.text_input_hooked {
            self.vim.text_input_hooked = readonly;
            self.vim.composing = None;
            let hook: Option<TextInputHook> = readonly.then(|| {
                let view = cx.entity().downgrade();
                Rc::new(move |input: TextInput, window: &mut Window, cx: &mut App| {
                    let view = view.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |d, cx| d.vim_text_input(input, window, cx));
                    });
                }) as TextInputHook
            });
            self.editor.update(cx, |e, _| e.set_text_input_hook(hook));
        }
        // Redraw whatever was drawn before (a position nothing has).
        self.block_cursor_at = Some(usize::MAX..usize::MAX);
        self.sync_vim_cursor(cx);
    }

    /// Draw (or clear) the block cursor where the editor's cursor is, and
    /// Visual block's ranges.
    pub(super) fn sync_vim_cursor(&mut self, cx: &mut Context<Self>) {
        // A selection Vim didn't make (dragged with the mouse): Visual mode.
        let selected = self.editor.read(cx).selected_range();
        let mouse_selection = self.vim_active()
            && !selected.is_empty()
            && self.vim.selection.as_ref() != Some(&selected)
            && !self.vim.pending
            && (self.vim.mode == Mode::Normal || self.vim.mode.is_visual());
        if mouse_selection != self.vim.mouse_selection {
            self.vim.mouse_selection = mouse_selection;
            cx.notify();
        }
        let editor = self.editor.read(cx);
        let on = self.vim_active();
        let want = (on && !self.vim.mode.is_typing() && self.vim.mode != Mode::CommandLine).then(|| {
            let text = editor.text();
            let c = if self.vim.mode.is_visual() { self.vim_head } else { editor.cursor() }.min(text.len());
            let end = c + text.char_at(c).map_or(0, char::len_utf8);
            // On an empty line, draw over the newline so the cursor shows.
            c..if end > c { end } else { (c + 1).min(text.len()).max(c) }
        });
        let block = if on { self.vim.block.clone() } else { Vec::new() };
        // Only when something moved: setting the decorations changes the
        // editor, which calls this again.
        if want == self.block_cursor_at && block == self.block_drawn {
            return;
        }
        self.block_cursor_at = want.clone();
        self.block_drawn = block.clone();
        // Visual block looks like the selection: a block 33% of the way from
        // the page colour to the text colour, its text whichever of the two
        // reads better on it (as the editor draws its own selection).
        let (page, ink) = (cx.theme().background, cx.theme().foreground);
        let fill = gpui_kit::base::input::selection_fill(page, ink, gpui_kit::base::input::SELECTION_STRENGTH);
        let style = HighlightStyle {
            color: Some(gpui_kit::base::input::mark_text(page, ink, fill)),
            background_color: Some(fill),
            ..Default::default()
        };
        let block: Vec<TextDecoration> =
            block.into_iter().filter(|r| r.end > r.start).map(|r| TextDecoration::new(r, style)).collect();
        match &self.visual_block {
            Some(collection) => collection.set(block, cx),
            None if !block.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| e.create_decorations_collection(block, cx));
                self.visual_block = Some(collection);
            }
            None => {}
        }
        let caret = cx.theme().caret.opacity(0.45);
        let mut decorations: Vec<RangeDecoration> = Vec::new();
        if let Some(range) = want.filter(|r| r.end > r.start) {
            decorations.push(RangeDecoration::new(range).with_style(RangeDecorationStyle::Fill).with_color(caret));
        }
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
        if !self.vim_active() {
            return None;
        }
        // In the Read view, the reading keys.
        let reading = self.preview_shown() && self.settings.layout == Layout::Read;
        let mode = if reading {
            "READ".into()
        } else if self.vim.mouse_selection {
            Mode::Visual.label().into()
        } else {
            self.vim.mode.label().into()
        };
        if let Some((before, after)) = self.vim.command_line_parts() {
            return Some(VimStatus { mode, text: before.into(), command_line_after: Some(after.into()) });
        }
        let pending = if reading && self.vim.pending_keys().is_empty() {
            self.reader.pending()
        } else {
            self.vim.pending_keys().to_string()
        };
        // An input method's text, until it's typed.
        if let Some(composing) = &self.vim.composing {
            return Some(VimStatus { mode, text: composing.clone().into(), command_line_after: None });
        }
        let text = self
            .vim_message
            .as_ref()
            .map(|m| m.to_string())
            .or_else(|| self.vim.screen.recording.clone().filter(|_| pending.is_empty()))
            .unwrap_or(pending);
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
/// The byte offset of `line` (from 0), byte `col`, kept inside the line and
/// on a character boundary.
fn offset_in(text: &Rope, line: usize, col: usize) -> usize {
    let start = text.line_start_offset(line);
    let at = (start + col).min(text.line_end_offset(line));
    text.floor_char_boundary(at)
}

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
    use super::{line_col, offset_in};
    use gpui_kit::component::input::Rope;

    #[test]
    fn neovim_positions_become_offsets() {
        let text = Rope::from("ab\ncafé\n");
        assert_eq!(offset_in(&text, 1, 3), 6);
        assert_eq!(offset_in(&text, 1, 4), 6, "inside é: back to its start");
        assert_eq!(offset_in(&text, 1, 99), 8, "past the end: the line's end");
        assert_eq!(offset_in(&text, 0, 0), 0);
        assert_eq!(offset_in(&text, 2, 0), 9, "the empty line after the last line break");
    }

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

#[cfg(test)]
mod key_tests {
    use super::nvim_key;
    use gpui_kit::{Keystroke, Modifiers};

    fn ks(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke { modifiers, key: key.into(), key_char: key_char.map(Into::into) }
    }

    #[test]
    fn text_keys_go_through_text_input() {
        use super::is_text_key;
        assert!(is_text_key(&ks("a", Some("a"), Modifiers::none())));
        assert!(is_text_key(&ks("A", Some("A"), Modifiers::shift())));
        assert!(is_text_key(&ks("space", Some(" "), Modifiers::none())));
        assert!(is_text_key(&ks("e", None, Modifiers { alt: true, ..Default::default() })), "a dead key");
        assert!(!is_text_key(&ks("a", Some("a"), Modifiers::control())));
        assert!(!is_text_key(&ks("v", Some("v"), Modifiers::command())));
        assert!(!is_text_key(&ks("escape", None, Modifiers::none())));
        assert!(!is_text_key(&ks("enter", Some("\n"), Modifiers::none())), "control characters are keys");
        assert!(!is_text_key(&ks("tab", Some("\t"), Modifiers::none())));
    }

    #[test]
    fn keystrokes_become_neovim_keys() {
        let none = Modifiers::default();
        let ctrl = Modifiers { control: true, ..Default::default() };
        let cmd = Modifiers { platform: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..Default::default() };
        assert_eq!(nvim_key(&ks("a", Some("a"), none)).as_deref(), Some("a"));
        assert_eq!(nvim_key(&ks(",", Some("<"), shift)).as_deref(), Some("<lt>"));
        assert_eq!(nvim_key(&ks("escape", None, none)).as_deref(), Some("<Esc>"));
        assert_eq!(nvim_key(&ks("v", None, ctrl)).as_deref(), Some("<C-v>"));
        assert_eq!(nvim_key(&ks("tab", None, none)).as_deref(), Some("<Tab>"));
        assert_eq!(nvim_key(&ks("left", None, shift)).as_deref(), Some("<S-Left>"));
        assert_eq!(nvim_key(&ks("é", Some("é"), none)).as_deref(), Some("é"));
        assert_eq!(nvim_key(&ks("s", Some("s"), cmd)), None, "⌘S is the app's");
    }
}
