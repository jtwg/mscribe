//! Back and Forward: each tab remembers the places it showed, a document
//! and how far down it was read, so going back returns there. Following a
//! link to a heading in the same document counts too, as in a browser.

use std::path::PathBuf;

use gpui_kit::*;

use super::doc::DocView;
use super::scroll_sync::{Leader, line_at, y_for_line};
use crate::settings::Layout;

/// A place in a document: its file, and the source line (with a fraction)
/// at the top of the view.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub file: PathBuf,
    pub line: f32,
}

/// How many times scrolling back to a place is checked, a frame apart, for
/// it to settle: a document just opened is still being parsed and laid out
/// (about a second at most).
const SETTLE_FRAMES: usize = 60;

impl DocView {
    /// Where this document is being read, if it has a file.
    pub(super) fn place(&mut self, cx: &mut Context<Self>) -> Option<Place> {
        let file = self.file.clone()?;
        Some(Place { file, line: self.top_line(cx).unwrap_or(0.0) })
    }

    /// The source line at the top of what's shown: the preview's in Read
    /// view, else the editor's.
    fn top_line(&mut self, cx: &mut Context<Self>) -> Option<f32> {
        if self.shows_preview_only() {
            if self.preview_scroll.offset().y >= px(0.) {
                return Some(0.0);
            }
            let blocks = self.preview_blocks(cx)?;
            line_at(&blocks, f32::from(self.preview_scroll.bounds().top()))
        } else {
            self.editor_top_line(cx)
        }
    }

    fn shows_preview_only(&self) -> bool {
        self.settings.layout == Layout::Read && !self.plain_text
    }

    /// About to go somewhere else (another document, a heading): this
    /// place goes in the history, and there's no way forward any more.
    pub(super) fn remember_place(&mut self, cx: &mut Context<Self>) {
        if let Some(place) = self.place(cx) {
            self.back.push(place);
            self.forward.clear();
        }
    }

    /// The place Back (or Forward) would go to.
    pub(super) fn history_target(&self, back: bool) -> Option<&Place> {
        if back { self.back.last() } else { self.forward.last() }
    }

    /// Go Back (or Forward): there, and this place goes the other way. In
    /// the same document it's a scroll; another one is opened first.
    /// Unsaved changes are asked about by the caller.
    pub(super) fn go(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if back { self.back.pop() } else { self.forward.pop() };
        let Some(target) = target else { return };
        if let Some(here) = self.place(cx) {
            if back { self.forward.push(here) } else { self.back.push(here) }
        }
        if self.file.as_ref() == Some(&target.file) {
            self.scroll_to_line(target.line, SETTLE_FRAMES, window, cx);
        } else {
            self.pending_anchor = None;
            self.pending_line = Some(target.line);
            self.load_file(target.file, window, cx);
        }
    }

    /// A document just opened by Back or Forward: to its place.
    pub(super) fn scroll_to_pending_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(line) = self.pending_line.take() {
            self.scroll_to_line(line, SETTLE_FRAMES, window, cx);
        }
    }

    /// Scroll so source `line` is at the top of what's shown. Layout may
    /// still be settling (a document just opened, images loading), so it's
    /// checked again over the next frames until it holds.
    pub(super) fn scroll_to_line(&mut self, line: f32, tries: usize, window: &mut Window, cx: &mut Context<Self>) {
        let settled = if self.shows_preview_only() {
            match self.preview_blocks(cx).and_then(|blocks| y_for_line(&blocks, line)) {
                Some(y) => {
                    let scroll = self.preview_scroll.clone();
                    let mut offset = scroll.offset();
                    let target = (offset.y - (px(y) - scroll.bounds().top())).min(px(0.)).max(-scroll.max_offset().y);
                    let close = (target - offset.y).abs() <= px(0.5);
                    if !close {
                        offset.y = target;
                        scroll.set_offset(offset);
                        window.refresh();
                    }
                    close
                }
                None => false,
            }
        } else {
            let settled = self.scroll_editor_to_line(line, cx);
            // In Split view the preview follows.
            self.scrolled(Leader::Editor, window, cx);
            settled
        };
        // Checked again a frame's time later. (Not at the next frame: until
        // the preview has parsed the document, nothing may be drawn.)
        if !settled && tries > 0 {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let _ = this.update_in(cx, |this, window, cx| this.scroll_to_line(line, tries - 1, window, cx));
            })
            .detach();
        }
    }
}
