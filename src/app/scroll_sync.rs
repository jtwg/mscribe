//! Split view keeps the editor and the preview scrolled to the same place
//! (View › Sync Scrolling).
//!
//! The pane you scroll leads; the other follows. Positions are matched by
//! block: the preview reports where each top-level block (heading,
//! paragraph, table, code block…) is laid out and which source it came from
//! (a small patch to GPUI Kit, see vendor/README.md), and the editor reports
//! where each source line is. Within a block, the position is interpolated
//! by source lines, so a tall image or table doesn't throw the panes apart.

use std::ops::Range;

use gpui_kit::*;

use super::doc::DocView;
use crate::settings::Layout;

/// Which pane the user is scrolling.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Leader {
    Editor,
    Preview,
}

#[derive(Default)]
pub(super) struct ScrollSync {
    leader: Option<Leader>,
    /// A sync is already scheduled for after the next frame. Scrolling sends
    /// several events per frame; syncing once per frame, after the follower
    /// has been drawn where the last sync put it, keeps every sync working
    /// from positions that match (syncing per event overshot: jitter).
    scheduled: bool,
    /// Frames left to refine the editor's position after an estimate.
    refine: usize,
    /// The editor's scroll position after the last sync, to notice changes.
    last_editor_y: Option<f32>,
    /// Where each source line starts, for the text it was computed from.
    line_starts: Option<(usize, Vec<usize>)>,
}

/// A preview block: its source lines (start, end) and its vertical extent
/// (top, height) on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Block {
    pub lines: (f32, f32),
    pub top: f32,
    pub height: f32,
}

/// Matching points down the document, (source line, preview height): each
/// block's start and end. Both only increase, so the mapping between them is
/// one continuous line: blank lines between blocks spread over the gap
/// between them, rather than pausing one pane while the other moves on.
fn anchors(blocks: &[Block]) -> Vec<(f32, f32)> {
    let mut points: Vec<(f32, f32)> = Vec::with_capacity(blocks.len() * 2);
    for b in blocks {
        for p in [(b.lines.0, b.top), (b.lines.1, b.top + b.height)] {
            // Keep both coordinates increasing (blocks never overlap, but be
            // safe with rounding).
            if points.last().is_none_or(|l| p.0 >= l.0 && p.1 >= l.1) {
                points.push(p);
            }
        }
    }
    points
}

/// Interpolate along `points` from coordinate `from` (0 = line, 1 = height).
fn interpolate(points: &[(f32, f32)], value: f32, by_height: bool) -> Option<f32> {
    let key = |p: &(f32, f32)| if by_height { p.1 } else { p.0 };
    let out = |p: &(f32, f32)| if by_height { p.0 } else { p.1 };
    let first = points.first()?;
    if value <= key(first) {
        return Some(out(first));
    }
    let ix = points.partition_point(|p| key(p) <= value);
    if ix >= points.len() {
        return points.last().map(out);
    }
    let (a, b) = (points[ix - 1], points[ix]);
    let span = key(&b) - key(&a);
    let t = if span > 0.0 { (value - key(&a)) / span } else { 0.0 };
    Some(out(&a) + t * (out(&b) - out(&a)))
}

/// The source line (with a fraction) at height `y` in the preview.
pub(crate) fn line_at(blocks: &[Block], y: f32) -> Option<f32> {
    interpolate(&anchors(blocks), y, true)
}

/// The height in the preview where source line `line` (with a fraction) is.
pub(crate) fn y_for_line(blocks: &[Block], line: f32) -> Option<f32> {
    interpolate(&anchors(blocks), line, false)
}

/// The line holding byte `offset`, given where each line starts.
fn line_of(line_starts: &[usize], offset: usize) -> f32 {
    (line_starts.partition_point(|&s| s <= offset).saturating_sub(1)) as f32
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect()
}

impl DocView {
    fn sync_active(&self) -> bool {
        self.settings.sync_scrolling && !self.plain_text && self.settings.layout == Layout::Split
    }

    /// The user scrolled or moved in a pane: it leads, and the other pane
    /// follows once the new position is laid out.
    pub(super) fn scrolled(&mut self, leader: Leader, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sync_active() {
            return;
        }
        self.scroll_sync.leader = Some(leader);
        self.scroll_sync.refine = 3;
        self.schedule_sync(window, cx);
    }

    /// Sync once, after the next frame is drawn.
    fn schedule_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_sync.scheduled {
            return;
        }
        self.scroll_sync.scheduled = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.scroll_sync.scheduled = false;
            this.sync_scroll(window, cx);
        });
    }

    /// The editor changed (scrolled by the keyboard, say): follow it if it's
    /// the leader and its position moved.
    pub(super) fn editor_maybe_scrolled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sync_active() || self.scroll_sync.leader != Some(Leader::Editor) {
            return;
        }
        let y = f32::from(self.editor.read(cx).scroll_offset().y);
        if self.scroll_sync.last_editor_y != Some(y) {
            self.schedule_sync(window, cx);
        }
    }

    /// The text changed: line positions must be recomputed.
    pub(super) fn sync_text_changed(&mut self) {
        self.scroll_sync.line_starts = None;
    }

    /// Move the follower to where the leader is.
    fn sync_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sync_active() {
            return;
        }
        let Some(blocks) = self.preview_blocks(cx) else { return };
        match self.scroll_sync.leader {
            Some(Leader::Editor) => self.preview_follow_editor(&blocks, window, cx),
            Some(Leader::Preview) => self.editor_follow_preview(&blocks, window, cx),
            None => {}
        }
    }

    /// The preview's blocks with their source lines, if it's showing the
    /// editor's current text.
    pub(super) fn preview_blocks(&mut self, cx: &mut Context<Self>) -> Option<Vec<Block>> {
        let source = self.editor.read(cx).value();
        let len = source.len();
        if self.scroll_sync.line_starts.as_ref().is_none_or(|(l, _)| *l != len) {
            self.scroll_sync.line_starts = Some((len, line_starts(&source)));
        }
        let (_, starts) = self.scroll_sync.line_starts.as_ref()?;
        let preview = self.preview.read(cx);
        // Mid-parse the preview's blocks belong to older text.
        if preview.rendered_text().source() != source.as_str() {
            return None;
        }
        let blocks: Vec<Block> = preview
            .block_layout()
            .into_iter()
            .map(|(span, bounds): (Range<usize>, Bounds<Pixels>)| Block {
                lines: (line_of(starts, span.start), line_of(starts, span.end.saturating_sub(1)) + 1.0),
                top: f32::from(bounds.top()),
                height: f32::from(bounds.size.height),
            })
            .collect();
        (!blocks.is_empty()).then_some(blocks)
    }

    /// Where in the source the text at the top of the preview comes from:
    /// the start of that line.
    pub(super) fn preview_top_source_offset(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let blocks = self.preview_blocks(cx)?;
        let line = line_at(&blocks, f32::from(self.preview_scroll.bounds().top()))?.floor() as usize;
        let (_, starts) = self.scroll_sync.line_starts.as_ref()?;
        starts.get(line).copied().or_else(|| starts.last().copied())
    }

    /// The source line (with a fraction) at the top of the editor.
    pub(super) fn editor_top_line(&self, cx: &App) -> Option<f32> {
        let e = self.editor.read(cx);
        let top = e.input_bounds().top();
        let mut line = e.visible_row_range()?.start;
        // Visible rows count wrapped lines; source lines are at or before.
        loop {
            match e.row_bounds(line) {
                Some(b) if b.top() <= top || line == 0 => {
                    let frac = if b.size.height > px(0.) { (top - b.top()) / b.size.height } else { 0.0 };
                    return Some(line as f32 + frac.clamp(0.0, 1.0));
                }
                Some(_) => line -= 1,
                None if line > 0 => line -= 1,
                None => return None,
            }
        }
    }

    fn preview_follow_editor(&mut self, blocks: &[Block], window: &mut Window, cx: &mut Context<Self>) {
        let editor_y = f32::from(self.editor.read(cx).scroll_offset().y);
        self.scroll_sync.last_editor_y = Some(editor_y);
        let scroll = self.preview_scroll.clone();
        let mut offset = scroll.offset();
        let target = if editor_y >= 0.0 {
            // At the very top: the preview's top too.
            px(0.)
        } else {
            let Some(line) = self.editor_top_line(cx) else { return };
            let Some(y) = y_for_line(blocks, line) else { return };
            offset.y - (px(y) - scroll.bounds().top())
        };
        offset.y = target.min(px(0.)).max(-scroll.max_offset().y);
        if (offset.y - scroll.offset().y).abs() > px(0.5) {
            scroll.set_offset(offset);
            window.refresh();
        }
    }

    /// Scroll the editor to the preview's position. The editor scrolls by
    /// pixels, and a line far off screen hasn't been laid out yet, so the
    /// first move may be an estimate, refined over the next few frames.
    fn editor_follow_preview(&mut self, blocks: &[Block], window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.preview_scroll.clone();
        let line = if scroll.offset().y >= px(0.) {
            0.0
        } else {
            let Some(line) = line_at(blocks, f32::from(scroll.bounds().top())) else { return };
            line
        };
        let settled = self.scroll_editor_to_line(line, cx);
        self.scroll_sync.last_editor_y = Some(f32::from(self.editor.read(cx).scroll_offset().y));
        if !settled && self.scroll_sync.refine > 0 {
            self.scroll_sync.refine -= 1;
            self.schedule_sync(window, cx);
        }
    }

    /// Scroll the editor so source `line` (with a fraction) is at its top;
    /// whether it's there. The editor scrolls by pixels, and a line off
    /// screen hasn't been laid out, so a far move is an estimate the next
    /// frames refine (call again then).
    pub(super) fn scroll_editor_to_line(&mut self, line: f32, cx: &mut Context<Self>) -> bool {
        let (row, frac) = (line.floor() as usize, line.fract());
        self.editor.update(cx, |e, cx| {
            let top = e.input_bounds().top();
            let current = e.scroll_offset();
            let new_y = match e.row_bounds(row) {
                Some(b) => current.y - (b.top() - top) - b.size.height * frac,
                // Off screen: estimate from the nearest line that is laid
                // out, at the visible lines' average height (which counts
                // wrapping), so the next frame's correction is small.
                None => {
                    let Some(visible) = laid_out_lines(e) else { return false };
                    let (first, first_b, last, last_b) = visible;
                    let rows = (last - first + 1) as f32;
                    let avg = (last_b.bottom() - first_b.top()) / rows;
                    if (row as f32) < first as f32 {
                        current.y - (first_b.top() - top) + avg * (first as f32 - line)
                    } else {
                        current.y - (last_b.top() - top) - avg * (line - last as f32)
                    }
                }
            };
            let new_y = new_y.min(px(0.));
            let close = (new_y - current.y).abs() <= px(0.5);
            if !close {
                e.set_scroll_offset(point(current.x, new_y), cx);
            }
            close && e.row_bounds(row).is_some()
        })
    }
}

/// The first and last source lines the editor has laid out, with their
/// bounds.
fn laid_out_lines(
    e: &gpui_kit::component::input::EditorState,
) -> Option<(usize, Bounds<Pixels>, usize, Bounds<Pixels>)> {
    let start = e.visible_row_range()?.start;
    // Visible rows count wrapped lines, so source lines are at or before.
    let mut line = start;
    while line > 0 && e.row_bounds(line).is_none() {
        line -= 1;
    }
    let mut first = line;
    while first > 0 && e.row_bounds(first - 1).is_some() {
        first -= 1;
    }
    let first_b = e.row_bounds(first)?;
    let mut last = first;
    while e.row_bounds(last + 1).is_some() {
        last += 1;
    }
    Some((first, first_b, last, e.row_bounds(last)?))
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob would bring in gpui_kit's `test` macro.
    use super::{Block, line_at, line_of, line_starts, y_for_line};

    /// A heading (line 0, 40 px), a tall image (line 2, 400 px) and a
    /// paragraph (lines 4-7, 120 px), with gaps between them.
    fn blocks() -> Vec<Block> {
        vec![
            Block { lines: (0.0, 1.0), top: 100.0, height: 40.0 },
            Block { lines: (2.0, 3.0), top: 160.0, height: 400.0 },
            Block { lines: (4.0, 8.0), top: 580.0, height: 120.0 },
        ]
    }

    #[test]
    fn preview_height_to_source_line() {
        let b = blocks();
        assert_eq!(line_at(&b, 50.0), Some(0.0), "above the first block");
        assert_eq!(line_at(&b, 120.0), Some(0.5), "half way down the heading");
        assert_eq!(line_at(&b, 360.0), Some(2.5), "half way down the image");
        assert_eq!(line_at(&b, 150.0), Some(1.5), "half way across a gap");
        assert_eq!(line_at(&b, 640.0), Some(6.0));
        assert_eq!(line_at(&[], 0.0), None);
    }

    #[test]
    fn source_line_to_preview_height() {
        let b = blocks();
        assert_eq!(y_for_line(&b, 0.0), Some(100.0));
        assert_eq!(y_for_line(&b, 2.5), Some(360.0), "inside the image");
        assert_eq!(y_for_line(&b, 3.5), Some(570.0), "a blank line spreads over the gap");
        assert_eq!(y_for_line(&b, 6.0), Some(640.0));
    }

    #[test]
    fn round_trip() {
        let b = blocks();
        for line in [0.25, 1.5, 2.0, 2.75, 3.5, 4.0, 5.5, 7.9] {
            let y = y_for_line(&b, line).unwrap();
            assert!((line_at(&b, y).unwrap() - line).abs() < 1e-4, "line {line}");
        }
    }

    #[test]
    fn lines() {
        let starts = line_starts("a\nbc\n\nd");
        assert_eq!(starts, vec![0, 2, 5, 6]);
        assert_eq!(line_of(&starts, 0), 0.0);
        assert_eq!(line_of(&starts, 3), 1.0);
        assert_eq!(line_of(&starts, 6), 3.0);
    }
}
