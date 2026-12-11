//! Reviewing changes as a diff, in a panel over the document:
//!
//! - "Review Changes…" in the save prompt: your edits since the last save,
//!   then Save, Don't Save or Cancel right there.
//! - File › Compare with Saved…: the same, at any time.
//! - "Compare" on the changed-on-disk bar: what the other app changed since
//!   you opened the file, then reload or keep yours.
//!
//! Removed lines are tinted red and struck through, added lines tinted
//! green; inside a changed line, the changed words are marked more strongly.
//! Long unchanged stretches fold into "⋯ N unchanged lines" (click to show).

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::DiskNotice;
use super::doc::DocView;
use crate::diff::{self, Line, Row};

actions!(mscribe, [CompareWithSaved]);

/// What to do after the review, from the save prompt.
pub(super) type Then = Box<dyn FnOnce(&mut DocView, &mut Window, &mut Context<DocView>)>;

pub(super) enum ReviewKind {
    /// From the save prompt; holds what the prompt was for (close, quit…).
    BeforeSave(Option<Then>),
    /// File › Compare with Saved…
    Compare,
    /// The file changed on disk while you had unsaved edits.
    DiskChange,
}

pub(super) struct Review {
    kind: ReviewKind,
    title: String,
    lines: Vec<Line>,
    expanded: HashSet<usize>,
    focus: FocusHandle,
}

impl Review {
    pub(super) fn kind(&self) -> &ReviewKind {
        &self.kind
    }
}

impl DocView {
    /// Cancel a save prompt's review, as Cancel would (the user moved to
    /// another document).
    pub(super) fn cancel_save_review(&mut self, cx: &mut Context<Self>) {
        if matches!(self.review.as_ref().map(Review::kind), Some(ReviewKind::BeforeSave(_))) {
            self.review = None;
            cx.notify();
        }
    }
}

impl DocView {
    fn open_review(
        &mut self,
        kind: ReviewKind,
        title: String,
        old: &str,
        new: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.review = Some(Review { kind, title, lines: diff::diff_lines(old, new), expanded: HashSet::new(), focus });
        cx.notify();
    }

    fn document_name(&self) -> String {
        self.file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// From the save prompt: review, then save or not, then `then`.
    pub(super) fn review_before_save(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.disk_text.clone().unwrap_or_default();
        let current = self.editor.read(cx).value().to_string();
        let title = format!("Changes to \u{201c}{}\u{201d} since it was saved", self.document_name());
        self.open_review(ReviewKind::BeforeSave(Some(then)), title, &saved, &current, window, cx);
    }

    /// File › Compare with Saved…
    pub(super) fn compare_with_saved(&mut self, _: &CompareWithSaved, window: &mut Window, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
        let saved = self.disk_text.clone().unwrap_or_default();
        let current = self.editor.read(cx).value().to_string();
        let title = format!("Changes to \u{201c}{}\u{201d} since it was saved", self.document_name());
        self.open_review(ReviewKind::Compare, title, &saved, &current, window, cx);
    }

    /// "Compare" on the changed-on-disk bar: the other app's changes.
    pub(super) fn compare_disk_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(DiskNotice::Changed(theirs)) = &self.disk_notice else { return };
        let base = self.disk_text.clone().unwrap_or_default();
        let theirs = theirs.clone();
        let title = format!("Changes another app made to \u{201c}{}\u{201d}", self.document_name());
        self.open_review(ReviewKind::DiskChange, title, &base, &theirs, window, cx);
    }

    fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review = None;
        self.editor.update(cx, |e, cx| e.focus(window, cx));
        cx.notify();
    }

    fn review_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let then = match self.review.take().map(|r| r.kind) {
            Some(ReviewKind::BeforeSave(then)) => then,
            _ => None,
        };
        cx.notify();
        match then {
            Some(then) => self.save_then(window, cx, then),
            None => self.save_then(window, cx, |_, _, _| {}),
        }
    }

    fn review_dont_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Review { kind: ReviewKind::BeforeSave(Some(then)), .. }) = self.review.take() else { return };
        // As "Don't Save" in the dialog: not marked saved, in case what this
        // is part of (quitting, say) is cancelled later.
        self.discard_chosen = true;
        cx.notify();
        then(self, window, cx);
    }

    /// The review panel, over the document, when open.
    pub(super) fn render_review(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let review = self.review.as_ref()?;
        let theme = cx.theme();
        let (muted, border, bg) = (theme.muted_foreground, theme.border, theme.background);
        let summary = diff::summary(&review.lines);
        let shown = diff::rows(&review.lines, &review.expanded);
        let size = self.settings.text_size * 0.875;
        let row_height = px((size * 1.6).round());
        let mono = self.mono_family.clone();

        let list = uniform_list(
            "review-rows",
            shown.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let Some(review) = this.review.as_ref() else { return Vec::new() };
                let theme = cx.theme();
                let (red, green, muted) = (theme.danger, theme.success, theme.muted_foreground);
                let shown = diff::rows(&review.lines, &review.expanded);
                shown[range.clone()]
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        let ix = range.start + i;
                        match row {
                            Row::Fold { start, hidden } => {
                                let start = *start;
                                h_flex()
                                    .id(("review-fold", ix))
                                    .h(row_height)
                                    .px_3()
                                    .text_color(muted)
                                    .text_size(px(size))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.secondary_hover))
                                    .child(format!(
                                        "\u{22ef} {hidden} unchanged line{} (click to show)",
                                        if *hidden == 1 { "" } else { "s" }
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(r) = this.review.as_mut() {
                                            r.expanded.insert(start);
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }
                            Row::Line(l) => {
                                let (old, new, sign, parts, tint, mark) = match &review.lines[*l] {
                                    Line::Same { old, new, text } => {
                                        (Some(*old), Some(*new), " ", vec![(false, text.clone())], None, None)
                                    }
                                    Line::Removed { old, parts } => {
                                        (Some(*old), None, "\u{2212}", parts.clone(), Some(red), Some(red))
                                    }
                                    Line::Added { new, parts } => {
                                        (None, Some(*new), "+", parts.clone(), Some(green), Some(green))
                                    }
                                };
                                let removed = new.is_none();
                                let text: String = parts.iter().map(|(_, t)| t.as_str()).collect();
                                let mut at = 0;
                                let mut highlights = Vec::new();
                                for (emphasized, t) in &parts {
                                    let range = at..at + t.len();
                                    at = range.end;
                                    let mut style = HighlightStyle::default();
                                    if *emphasized && let Some(m) = mark {
                                        style.background_color = Some(m.opacity(0.35));
                                    }
                                    if removed {
                                        style.strikethrough = Some(StrikethroughStyle {
                                            thickness: px(1.),
                                            color: Some(red.opacity(0.7)),
                                        });
                                    }
                                    highlights.push((range, style));
                                }
                                let number = |n: Option<usize>| {
                                    div()
                                        .w(px(40.))
                                        .flex_none()
                                        .text_right()
                                        .text_color(muted)
                                        .child(n.map(|n| n.to_string()).unwrap_or_default())
                                };
                                h_flex()
                                    .id(("review-line", ix))
                                    .h(row_height)
                                    .gap_2()
                                    .px_2()
                                    .text_size(px(size))
                                    .when_some(tint, |d, c| d.bg(c.opacity(0.10)))
                                    .child(number(old))
                                    .child(number(new))
                                    .child(div().w(px(12.)).flex_none().text_color(tint.unwrap_or(muted)).child(sign))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .child(StyledText::new(text).with_highlights(highlights)),
                                    )
                                    .into_any_element()
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .font_family(mono);

        let changed = summary.added + summary.removed > 0;
        let footer = match &review.kind {
            ReviewKind::BeforeSave(_) => h_flex()
                .gap_2()
                .child(
                    Button::new("review-cancel")
                        .label("Cancel")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| this.close_review(window, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("review-dont-save")
                        .label("Don't Save")
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, window, cx| this.review_dont_save(window, cx))),
                )
                .child(
                    Button::new("review-save")
                        .label("Save")
                        .small()
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| this.review_save(window, cx))),
                ),
            ReviewKind::Compare => h_flex().child(div().flex_1()).child(
                Button::new("review-done")
                    .label("Done")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.close_review(window, cx))),
            ),
            ReviewKind::DiskChange => h_flex()
                .gap_2()
                .child(
                    Button::new("review-close")
                        .label("Close")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| this.close_review(window, cx))),
                )
                .child(div().flex_1())
                .child(Button::new("review-keep").label("Keep My Version").small().outline().on_click(cx.listener(
                    |this, _, window, cx| {
                        this.close_review(window, cx);
                        this.keep_my_version(window, cx);
                    },
                )))
                .child(Button::new("review-reload").label("Reload from Disk").small().primary().on_click(cx.listener(
                    |this, _, window, cx| {
                        this.close_review(window, cx);
                        this.reload_from_disk(window, cx);
                    },
                ))),
        };

        let card = v_flex()
            .id("review-card")
            .track_focus(&review.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_review(window, cx);
                }
            }))
            // Clicks on the card stay on it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(relative(0.86))
            .max_w(px(1100.))
            .h(relative(0.86))
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded_lg()
            .shadow_lg()
            .overflow_hidden()
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .border_b_1()
                    .border_color(border)
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(review.title.clone()))
                    .child(div().text_sm().text_color(muted).child(if changed {
                        format!("+{}  \u{2212}{}", summary.added, summary.removed)
                    } else {
                        String::new()
                    })),
            )
            .map(|d| {
                if changed {
                    d.child(list)
                } else {
                    d.child(div().flex_1().flex().items_center().justify_center().text_color(muted).child("No changes"))
                }
            })
            .child(div().px_4().py_3().border_t_1().border_color(border).child(footer));

        Some(
            div()
                .id("review-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.35))
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }
}
