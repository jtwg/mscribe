//! Find, with the standard Mac commands: Find… (⌘F), Find and Replace… (⌥⌘F),
//! Find Next (⌘G), Find Previous (⇧⌘G) and Use Selection for Find (⌘E).
//!
//! The editor has GPUI Kit's own search bar, which also replaces. The preview
//! (Read view) gets a find bar here, with the same look of highlights: every
//! match faintly, the current one in the selection colour. In Split view,
//! commands go to the side that has the focus.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::base::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::RangeHighlight;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::MainWindow;
use crate::settings::Layout;

actions!(mscribe, [Find, FindAndReplace, FindNext, FindPrevious, UseSelectionForFind]);

/// The Read view's find bar.
pub(super) struct PreviewFind {
    input: Entity<InputState>,
    /// Matches, as ranges of the preview's rendered text.
    matches: Vec<Range<usize>>,
    current: Option<usize>,
    _subscription: Subscription,
}

/// Where `query` occurs in `text`, ignoring case. The query is plain text,
/// never a pattern.
pub(crate) fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .map(|re| re.find_iter(text).map(|m| m.range()).collect())
        .unwrap_or_default()
}

/// The match to show after a fresh search: the first one at or after `from`
/// (where the previous current match was), wrapping to the first.
fn nearest(matches: &[Range<usize>], from: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|m| m.start >= from).unwrap_or(0))
}

/// One step forward or back from `current`, wrapping around.
fn step(current: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => len - 1,
        (Some(i), true) => (i + 1) % len,
        (Some(i), false) => (i + len - 1) % len,
    })
}

impl MainWindow {
    /// Whether find commands go to the editor rather than the preview.
    fn find_in_editor(&self, window: &Window, cx: &App) -> bool {
        if self.plain_text {
            return true;
        }
        match self.settings.layout {
            Layout::Edit => true,
            Layout::Read => false,
            // Split: the side with the focus. The preview's find bar counts
            // as the preview.
            Layout::Split => {
                let bar_focused =
                    self.preview_find.as_ref().is_some_and(|f| f.input.read(cx).focus_handle(cx).is_focused(window));
                !bar_focused && self.editor.read(cx).focus_handle(cx).contains_focused(window, cx)
            }
        }
    }

    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.file.is_none() && !self.dirty {
            return;
        }
        if self.find_in_editor(window, cx) {
            self.editor.update(cx, |e, cx| {
                e.focus(window, cx);
                e.open_search(false, cx);
            });
        } else {
            let selected = self.preview.read(cx).selected_text();
            self.open_preview_find((!selected.trim().is_empty()).then_some(selected), window, cx);
        }
    }

    /// Find and Replace works in the editor; from the Read view it switches
    /// to Split so the editor is on screen.
    pub(super) fn find_and_replace(&mut self, _: &FindAndReplace, window: &mut Window, cx: &mut Context<Self>) {
        if (self.file.is_none() && !self.dirty) || !self.editor.read(cx).is_replaceable() {
            return;
        }
        if !self.plain_text && self.settings.layout == Layout::Read {
            self.set_layout(Layout::Split, cx);
        }
        self.close_preview_find(window, cx);
        self.editor.update(cx, |e, cx| {
            e.focus(window, cx);
            e.open_search(true, cx);
        });
    }

    pub(super) fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, window, cx);
    }

    pub(super) fn find_previous(&mut self, _: &FindPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(false, window, cx);
    }

    fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_in_editor(window, cx) {
            let query = self.find_query.clone();
            self.editor.update(cx, |e, cx| {
                // Resume the last search if its highlights were closed.
                if !e.search_session().is_active() {
                    if query.is_empty() {
                        return;
                    }
                    e.set_search_query(query, true, cx);
                }
                let range = if forward { e.next_search_match(cx) } else { e.previous_search_match(cx) };
                if let Some(range) = range {
                    e.set_selected_range(range, cx);
                }
            });
        } else if let Some(find) = self.preview_find.as_mut() {
            find.current = step(find.current, find.matches.len(), forward);
            self.show_preview_matches(true, cx);
        } else if !self.find_query.is_empty() {
            self.open_preview_find(None, window, cx);
        }
    }

    /// Use Selection for Find (⌘E): the selection becomes what Find Next looks
    /// for, without opening a find bar.
    pub(super) fn use_selection_for_find(
        &mut self,
        _: &UseSelectionForFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_in_editor(window, cx) {
            let selected = self.editor.read(cx).selected_text().to_string();
            if selected.is_empty() {
                return;
            }
            self.find_query = selected.clone();
            self.editor.update(cx, |e, cx| e.set_search_query(selected, true, cx));
        } else {
            let selected = self.preview.read(cx).selected_text();
            if selected.trim().is_empty() {
                return;
            }
            self.find_query = selected.clone();
            match self.preview_find.as_ref() {
                Some(find) => {
                    let input = find.input.clone();
                    input.update(cx, |i, cx| i.set_value(selected, window, cx));
                }
                None => self.open_preview_find(Some(selected), window, cx),
            }
        }
    }

    /// Show the Read view's find bar, with `query` or the last search.
    fn open_preview_find(&mut self, query: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(query) = query {
            self.find_query = query;
        }
        if self.preview_find.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Find in document").default_value(self.find_query.clone())
            });
            let sub = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.find_query = input.read(cx).value().to_string();
                    this.refresh_preview_find(true, cx);
                }
                InputEvent::PressEnter { shift, .. } => this.find_step(!*shift, window, cx),
                _ => {}
            });
            self.preview_find = Some(PreviewFind { input, matches: Vec::new(), current: None, _subscription: sub });
        } else if let Some(find) = self.preview_find.as_ref() {
            let (input, query) = (find.input.clone(), self.find_query.clone());
            input.update(cx, |i, cx| i.set_value(query, window, cx));
        }
        if let Some(find) = self.preview_find.as_ref() {
            let input = find.input.clone();
            input.update(cx, |i, cx| {
                i.focus(window, cx);
                let len = i.value().len();
                i.set_selected_range(0..len, cx);
            });
        }
        self.refresh_preview_find(true, cx);
        cx.notify();
    }

    /// Search the preview again (after the query or the document changed).
    /// `reveal` scrolls to the current match.
    pub(super) fn refresh_preview_find(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let Some(find) = self.preview_find.as_mut() else { return };
        let text = self.preview.read(cx).rendered_text();
        let from = find.current.and_then(|i| find.matches.get(i)).map_or(0, |m| m.start);
        find.matches = find_all(text.as_str(), &self.find_query);
        find.current = nearest(&find.matches, from);
        self.show_preview_matches(reveal, cx);
    }

    /// Highlight every match, the current one more strongly, and scroll to it.
    fn show_preview_matches(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let Some(find) = self.preview_find.as_ref() else { return };
        let selection = cx.theme().selection;
        let highlights: Vec<RangeHighlight> = find
            .matches
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let color = if Some(i) == find.current { selection } else { selection.opacity(0.4) };
                RangeHighlight::new(m.clone(), color)
            })
            .collect();
        let current = find.current.and_then(|i| find.matches.get(i)).cloned();
        self.preview.update(cx, |p, cx| {
            // A parse still landing makes ranges briefly stale; the next
            // refresh catches up.
            let _ = p.set_range_highlights(highlights, cx);
            if reveal && let Some(range) = current {
                let _ = p.reveal_range(range, cx);
            }
        });
        cx.notify();
    }

    /// Hide the Read view's find bar and its highlights.
    pub(super) fn close_preview_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_find.take().is_some() {
            self.preview.update(cx, |p, cx| p.clear_range_highlights(cx));
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    /// After the document changes, search the preview again once its new
    /// text has been laid out.
    pub(super) fn schedule_preview_find_refresh(&mut self, cx: &mut Context<Self>) {
        if self.preview_find.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            this.update(cx, |this, cx| this.refresh_preview_find(false, cx)).ok();
        })
        .detach();
    }

    /// The Read view's find bar, when open.
    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.preview_find.as_ref()?;
        let count = match (find.current, find.matches.len()) {
            (_, 0) if self.find_query.is_empty() => String::new(),
            (_, 0) => "No matches".to_string(),
            (Some(i), n) => format!("{} of {n}", i + 1),
            (None, n) => format!("{n} matches"),
        };
        let none = !self.find_query.is_empty() && find.matches.is_empty();
        let muted = cx.theme().muted_foreground;
        Some(
            h_flex()
                .id("find-bar")
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().title_bar)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_preview_find(window, cx);
                    }
                }))
                .child(Icon::new(IconName::Search).size_4().text_color(muted))
                .child(div().w(px(260.)).child(Input::new(&find.input).small()))
                .child(
                    div()
                        .min_w(px(80.))
                        .text_sm()
                        .text_color(if none { cx.theme().danger } else { muted })
                        .child(count),
                )
                .child(
                    Button::new("find-prev")
                        .icon(IconName::ChevronUp)
                        .small()
                        .ghost()
                        .tooltip("Find Previous (⇧⌘G)")
                        .on_click(cx.listener(|this, _, window, cx| this.find_step(false, window, cx))),
                )
                .child(
                    Button::new("find-next")
                        .icon(IconName::ChevronDown)
                        .small()
                        .ghost()
                        .tooltip("Find Next (⌘G)")
                        .on_click(cx.listener(|this, _, window, cx| this.find_step(true, window, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("find-done")
                        .label("Done")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| this.close_preview_find(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob would bring in gpui_kit's `test` macro.
    use super::{find_all, nearest, step};

    #[test]
    fn finds_plain_text_ignoring_case() {
        assert_eq!(find_all("Cat cat CAT", "cat"), vec![0..3, 4..7, 8..11]);
        assert_eq!(find_all("a.b axb", "a.b"), vec![0..3], "the query isn't a pattern");
        assert_eq!(find_all("anything", ""), Vec::<std::ops::Range<usize>>::new());
        assert_eq!(find_all("naïve NAÏVE", "naïve"), vec![0..6, 7..13]);
    }

    #[test]
    fn steps_wrap_around() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(Some(0), 0, true), None);
    }

    #[test]
    fn fresh_search_starts_near_the_last_match() {
        let m = vec![0..2, 10..12, 20..22];
        assert_eq!(nearest(&m, 9), Some(1));
        assert_eq!(nearest(&m, 25), Some(0), "wraps to the first");
        assert_eq!(nearest(&[], 0), None);
    }
}
