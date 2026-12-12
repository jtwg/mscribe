//! Vim keys for reading: with Vim on, the preview (the Read view, or the
//! preview side of Split view) answers to Vim-style reading keys, like
//! `less` or Vim's help viewer, rather than ignoring them.
//!
//! j / k, ↓ / ↑, Ctrl-E / Ctrl-Y   a line (with a count: 5j)
//! Ctrl-D / Ctrl-U                 half a page
//! Ctrl-F / Ctrl-B, Space / ⇧Space a page
//! gg / G                          top / bottom
//! / then n / N                    the find bar, next / previous match
//! i, a                            the Edit view, typing at the text that
//!                                 was at the top of the preview
//! :, Ctrl-W, Ctrl-G               as in the editor
//!
//! Nothing else does anything, so no key can change text that isn't on
//! screen. The status bar shows READ.

use gpui_kit::*;

use super::doc::DocView;
use super::find::Find;
use crate::settings::Layout;
use crate::vim::Key;

/// Keys typed so far: a count, or the first `g` of `gg`.
#[derive(Default)]
pub(super) struct Reader {
    count: Option<usize>,
    pending_g: bool,
}

impl Reader {
    /// What the status bar shows of a half-typed command.
    pub(super) fn pending(&self) -> String {
        let mut s = self.count.map(|n| n.to_string()).unwrap_or_default();
        if self.pending_g {
            s.push('g');
        }
        s
    }
}

impl DocView {
    /// Whether this document's preview is on screen.
    pub(super) fn preview_shown(&self) -> bool {
        !self.plain_text && !self.is_blank() && self.settings.layout != Layout::Edit
    }

    /// The reading keys apply: Vim is on, the preview is showing, and the
    /// keyboard is in this document but not in its editor, find bar or a
    /// review.
    pub(super) fn reading_keys_active(&self, window: &Window, cx: &App) -> bool {
        self.settings.vim_enabled
            && self.preview_shown()
            && self.review.is_none()
            && self.focus_handle.contains_focused(window, cx)
            && !self.editor.read(cx).focus_handle(cx).contains_focused(window, cx)
            && !self.find_bar_focused(window, cx)
    }

    /// Handle a key in the preview. Returns whether it was used.
    pub(super) fn reader_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // `:` commands, Ctrl-W and Ctrl-G go to Vim as in the editor (they
        // don't edit text unless asked to, by :s say).
        let to_vim = self.vim.command_line_open()
            || self.vim.pending_keys() == "^W"
            || matches!(key, Key::Char(':') | Key::Ctrl('w') | Key::Ctrl('g'));
        if to_vim {
            self.reader_reset();
            return self.vim_reader_key(&key, window, cx);
        }

        let line = px(self.settings.text_size * self.settings.reading_line_height);
        let page = self.preview_scroll.bounds().size.height;
        let n = self.reader.count.unwrap_or(1) as f32;
        let g = std::mem::take(&mut self.reader.pending_g);
        match key {
            Key::Char(d @ '0'..='9') if !(d == '0' && self.reader.count.is_none()) => {
                let digit = d.to_digit(10).unwrap() as usize;
                self.reader.count = Some(self.reader.count.unwrap_or(0).saturating_mul(10).saturating_add(digit));
                cx.notify();
                return true;
            }
            Key::Char('j') | Key::Down | Key::Ctrl('e') => self.scroll_preview_by(line * n, window, cx),
            Key::Char('k') | Key::Up | Key::Ctrl('y') => self.scroll_preview_by(-line * n, window, cx),
            Key::Ctrl('d') => self.scroll_preview_by(page * 0.5 * n, window, cx),
            Key::Ctrl('u') => self.scroll_preview_by(-page * 0.5 * n, window, cx),
            Key::Ctrl('f') | Key::Char(' ') => self.scroll_preview_by((page - line * 2.) * n, window, cx),
            Key::Ctrl('b') => self.scroll_preview_by(-(page - line * 2.) * n, window, cx),
            Key::Char('g') if g => self.scroll_preview_to(px(0.), window, cx),
            Key::Char('g') => {
                self.reader.pending_g = true;
                cx.notify();
                return true;
            }
            Key::Char('G') => {
                let bottom = -self.preview_scroll.max_offset().y;
                self.scroll_preview_to(bottom, window, cx);
            }
            Key::Char('/') | Key::Char('?') => self.find(&Find, window, cx),
            Key::Char('n') => self.find_step(true, window, cx),
            Key::Char('N') => self.find_step(false, window, cx),
            Key::Char('i' | 'a' | 'I' | 'A') => self.edit_from_preview(window, cx),
            Key::Esc => {}
            // Anything else: nothing, rather than editing text that isn't
            // on screen.
            _ => {}
        }
        self.reader_reset();
        cx.notify();
        true
    }

    fn reader_reset(&mut self) {
        self.reader = Reader::default();
    }

    fn scroll_preview_by(&mut self, dy: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let y = self.preview_scroll.offset().y - dy;
        self.scroll_preview_to(y, window, cx);
    }

    fn scroll_preview_to(&mut self, y: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.preview_scroll.clone();
        let mut offset = scroll.offset();
        offset.y = y.min(px(0.)).max(-scroll.max_offset().y);
        scroll.set_offset(offset);
        // In Split view the editor follows.
        self.scrolled(super::scroll_sync::Leader::Preview, window, cx);
        cx.notify();
    }

    /// `i`: switch to the Edit view, typing at the start of the text that
    /// was at the top of the preview.
    fn edit_from_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.preview_top_source_offset(cx).unwrap_or(0);
        // Nothing half-typed in the editor before carries over (security
        // review #10).
        self.cancel_vim(cx);
        self.set_layout(Layout::Edit, cx);
        self.vim_head = at;
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(at..at, cx);
            e.reveal_offset(at, cx);
            e.focus(window, cx);
        });
        // Neovim's cursor follows the editor's, then `i` starts typing there.
        self.vim_input("i", window, cx);
    }
}
