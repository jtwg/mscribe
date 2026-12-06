//! Find in the open document, with the standard Mac commands: Find… (⌘F),
//! Find and Replace… (⌥⌘F), Find Next (⌘G), Find Previous (⇧⌘G) and Use
//! Selection for Find (⌘E).
//!
//! One find bar in every view. It searches what's on screen: the Markdown
//! source in Edit view, the rendered text in Read view, and both in Split
//! view, where the two lists of matches are merged (see `search::merge`): a
//! match counts once whichever side it's on, and both panes go to it.
//! The current match is inverted, the page's colour on the text's; the
//! others are tinted faintly with the text colour: see `match_colors`.

use gpui_kit::assets::IconName;
use gpui_kit::base::{Selectable as _, h_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, TextDecoration, TextDecorationCollection};
use gpui_kit::component::text::RangeHighlight;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::doc::DocView;
use crate::search::{self, Hit, Matcher, Options};
use crate::settings::Layout;

actions!(mscribe, [Find, FindAndReplace, FindNext, FindPrevious, UseSelectionForFind]);

/// Find's state for one document window.
#[derive(Default)]
pub(super) struct FindState {
    /// The find bar, when shown.
    bar: Option<Bar>,
    query: String,
    options: Options,
    hits: Vec<Hit>,
    current: Option<usize>,
    /// Why the query can't be searched (an invalid regular expression).
    error: Option<String>,
    /// The editor's match highlights.
    decorations: Option<TextDecorationCollection>,
    /// The page and text colours the highlights were painted with: a
    /// theme change repaints them.
    painted_with: Option<(Hsla, Hsla)>,
    /// A match to go to once it's been found (from Find in Files), as a
    /// range of the source.
    pending_target: Option<std::ops::Range<usize>>,
}

struct Bar {
    input: Entity<InputState>,
    _subscription: Subscription,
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

/// The hit to make current after searching again: the first at or after
/// where the previous current one was, wrapping to the first.
fn nearest(hits: &[Hit], key: (usize, usize)) -> Option<usize> {
    if hits.is_empty() {
        return None;
    }
    Some(hits.iter().position(|h| order(h) >= key).unwrap_or(0))
}

fn order(hit: &Hit) -> (usize, usize) {
    (hit.source_pos, hit.rendered_near.unwrap_or(0))
}

impl DocView {
    /// Which panes are on screen: (editor, preview).
    fn find_panes(&self) -> (bool, bool) {
        if self.plain_text {
            return (true, false);
        }
        match self.settings.layout {
            Layout::Edit => (true, false),
            Layout::Read => (false, true),
            Layout::Split => (true, true),
        }
    }

    fn has_document(&self) -> bool {
        self.file.is_some() || self.dirty
    }

    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document() {
            return;
        }
        // Start from the selection, if it's a short single-line one.
        let selected = if self.editor.read(cx).focus_handle(cx).contains_focused(window, cx) {
            self.editor.read(cx).selected_text().to_string()
        } else {
            self.preview.read(cx).selected_text()
        };
        let selected = selected.trim();
        let query =
            (!selected.is_empty() && !selected.contains('\n') && selected.len() <= 200).then(|| selected.to_string());
        self.open_find_bar(query, window, cx);
    }

    /// Find and Replace uses the editor's own replace bar, since replacing
    /// works on the source. From the Read view it switches to Split so the
    /// editor is on screen. (The editor's bar searches plain text.)
    pub(super) fn find_and_replace(&mut self, _: &FindAndReplace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document() || !self.editor.read(cx).is_replaceable() {
            return;
        }
        if !self.plain_text && self.settings.layout == Layout::Read {
            self.set_layout(Layout::Split, cx);
        }
        let query = self.find.query.clone();
        let match_case = self.find.options.match_case;
        self.hide_find(cx);
        self.editor.update(cx, |e, cx| {
            e.focus(window, cx);
            if !query.is_empty() {
                e.set_search_query(query, !match_case, cx);
            }
            e.open_search(true, cx);
        });
    }

    pub(super) fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, window, cx);
    }

    pub(super) fn find_previous(&mut self, _: &FindPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(false, window, cx);
    }

    /// Go to the next or previous match. Works with the bar closed too,
    /// for the last search, as Find Next does in other Mac apps.
    pub(super) fn find_step(&mut self, forward: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_document() || self.find.query.is_empty() {
            return;
        }
        if self.find.hits.is_empty() {
            self.search_again(cx);
        }
        self.find.current = step(self.find.current, self.find.hits.len(), forward);
        self.paint_matches(cx);
        self.go_to_current(cx);
        cx.notify();
    }

    /// Whether the find bar's field has the keyboard.
    pub(super) fn find_bar_focused(&self, window: &Window, cx: &App) -> bool {
        self.find.bar.as_ref().is_some_and(|b| b.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Use Selection for Find (⌘E): the selection becomes the query, for
    /// Find Next, without opening the bar.
    pub(super) fn use_selection_for_find(
        &mut self,
        _: &UseSelectionForFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_editor = self.editor.read(cx).focus_handle(cx).contains_focused(window, cx);
        let selected = if in_editor {
            self.editor.read(cx).selected_text().to_string()
        } else {
            self.preview.read(cx).selected_text()
        };
        if selected.trim().is_empty() {
            return;
        }
        match self.find.bar.as_ref() {
            // The bar's change event searches again.
            Some(bar) => {
                let input = bar.input.clone();
                input.update(cx, |i, cx| i.set_value(selected, window, cx));
            }
            None => {
                self.find.query = selected;
                self.search_again(cx);
            }
        }
    }

    fn open_find_bar(&mut self, query: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(query) = query {
            self.find.query = query;
        }
        let input = match self.find.bar.as_ref() {
            Some(bar) => {
                let (input, query) = (bar.input.clone(), self.find.query.clone());
                input.update(cx, |i, cx| i.set_value(query, window, cx));
                input
            }
            None => {
                let query = self.find.query.clone();
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder("Find in document").default_value(query));
                let sub = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.find.query = input.read(cx).value().to_string();
                        this.refresh_find(true, cx);
                    }
                    InputEvent::PressEnter { shift, .. } => this.find_step(!*shift, window, cx),
                    _ => {}
                });
                self.find.bar = Some(Bar { input: input.clone(), _subscription: sub });
                input
            }
        };
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            let len = i.value().len();
            i.set_selected_range(0..len, cx);
        });
        self.refresh_find(true, cx);
    }

    /// Search again and show the matches; `reveal` goes to the current one.
    pub(super) fn refresh_find(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let jumped = self.search_again(cx);
        self.paint_matches(cx);
        if reveal || jumped {
            self.go_to_current(cx);
        }
        cx.notify();
    }

    /// Recompute the matches in what's on screen, keeping the current match
    /// where it was. Returns whether it settled on a pending target.
    fn search_again(&mut self, cx: &mut Context<Self>) -> bool {
        let key = self.find.current.and_then(|i| self.find.hits.get(i)).map(order).unwrap_or((0, 0));
        self.find.error = None;
        self.find.hits.clear();
        let matcher = match Matcher::new(&self.find.query, self.find.options) {
            None => {
                self.find.current = None;
                return false;
            }
            Some(Err(e)) => {
                self.find.error = Some(e);
                self.find.current = None;
                return false;
            }
            Some(Ok(m)) => m,
        };
        let (in_editor, in_preview) = self.find_panes();
        let source = self.editor.read(cx).value().to_string();
        let source_hits = if in_editor { matcher.find_all(&source) } else { Vec::new() };
        self.find.hits = if in_preview {
            let rendered = self.preview.read(cx).rendered_text();
            // The preview may still be laying out the latest text; its
            // positions only match the source once it has caught up.
            let in_step = rendered.source() == source;
            let rendered_hits = matcher.find_all(rendered.as_str());
            if in_editor && in_step {
                let text = rendered.source();
                let line_of = |pos: usize| {
                    let start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
                    let end = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
                    start..end
                };
                search::merge(
                    &source_hits,
                    &rendered_hits,
                    |r| rendered.range_for_source(r),
                    |pos| rendered.range_for_source(line_of(pos)).map(|r| r.start),
                    |r| {
                        search::source_for_rendered(text, r, |s| {
                            if s == 0 { 0 } else { rendered.range_for_source(0..s).map_or(0, |d| d.end) }
                        })
                    },
                )
            } else if in_editor {
                // Split view while the preview catches up: the source alone
                // for now; a refresh follows.
                search::merge(&source_hits, &[], |_| None, |_| None, |_| 0)
            } else {
                search::merge(&[], &rendered_hits, |_| None, |_| None, |_| 0)
            }
        } else {
            search::merge(&source_hits, &[], |_| None, |_| None, |_| 0)
        };
        self.find.current = nearest(&self.find.hits, key);
        self.take_pending_target(&source, cx)
    }

    /// Make a pending target (from Find in Files) the current match, once
    /// the matches on screen can be lined up with it. In Read view that
    /// waits for the preview to lay out the file.
    fn take_pending_target(&mut self, source: &str, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.find.pending_target.clone() else { return false };
        let (in_editor, _) = self.find_panes();
        let position = if in_editor {
            self.find.hits.iter().position(|h| h.source_pos >= target.start)
        } else {
            let rendered = self.preview.read(cx).rendered_text();
            if rendered.source() != source {
                return false;
            }
            rendered
                .range_for_source(target)
                .and_then(|r| self.find.hits.iter().position(|h| h.rendered_near.is_some_and(|n| n >= r.start)))
        };
        self.find.pending_target = None;
        if !self.find.hits.is_empty() {
            self.find.current = Some(position.unwrap_or(0));
        }
        true
    }

    /// Open the find bar on `query` and go to the match at `target` (a source
    /// range): how Find in Files opens a result.
    pub(super) fn find_at(
        &mut self,
        query: String,
        options: Options,
        target: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find.options = options;
        self.find.pending_target = Some(target);
        self.open_find_bar(Some(query), window, cx);
    }

    /// Repaint the match highlights if the theme changed since they were
    /// painted (switching theme, or macOS changing appearance).
    pub(super) fn repaint_matches_if_theme_changed(&mut self, cx: &mut Context<Self>) {
        let now = (cx.theme().background, cx.theme().foreground);
        if self.find.painted_with.is_some_and(|then| then != now) {
            self.paint_matches(cx);
        }
    }

    /// Highlight the matches in both panes, the current one inverted.
    /// Only while the bar is shown; Find Next with the bar closed just
    /// selects the match.
    fn paint_matches(&mut self, cx: &mut Context<Self>) {
        let showing = self.find.bar.is_some();
        let colors = match_colors(cx.theme().background, cx.theme().foreground);
        self.find.painted_with = Some((cx.theme().background, cx.theme().foreground));
        let current = self.find.current;

        // Every match a text decoration, which fits its text exactly.
        let decorations: Vec<TextDecoration> = if showing {
            self.find
                .hits
                .iter()
                .enumerate()
                .filter_map(|(i, h)| h.source.clone().map(|r| (i, r)))
                .map(|(i, r)| {
                    let (background, text) = colors.of(Some(i) == current);
                    let style =
                        HighlightStyle { color: Some(text), background_color: Some(background), ..Default::default() };
                    TextDecoration::new(r, style)
                })
                .collect()
        } else {
            Vec::new()
        };
        match &self.find.decorations {
            Some(collection) => collection.set(decorations, cx),
            None if !decorations.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| e.create_decorations_collection(decorations, cx));
                self.find.decorations = Some(collection);
            }
            None => {}
        }

        let highlights: Vec<RangeHighlight> = if showing {
            self.find
                .hits
                .iter()
                .enumerate()
                .filter_map(|(i, h)| {
                    h.rendered.clone().map(|r| {
                        let (background, text) = colors.of(Some(i) == current);
                        RangeHighlight::new(r, background).with_foreground(text)
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        self.preview.update(cx, |p, cx| {
            // Ranges go briefly stale while a parse lands; a refresh follows.
            if p.set_range_highlights(highlights, cx).is_err() {
                p.clear_range_highlights(cx);
            }
        });
    }

    /// Bring the current match into view in both panes. In the editor it's
    /// selected, as Find does in other Mac apps.
    fn go_to_current(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.find.current.and_then(|i| self.find.hits.get(i)).cloned() else { return };
        let (in_editor, in_preview) = self.find_panes();
        if in_editor {
            let range = match hit.source.clone() {
                // Vim keeps a caret, not a selection.
                Some(r) if !self.settings.vim_enabled => r,
                Some(r) => r.start..r.start,
                // Only in the rendered text: its source line.
                None => hit.source_pos..hit.source_pos,
            };
            self.vim_head = range.start;
            self.editor.update(cx, |e, cx| e.set_selected_range(range, cx));
        }
        if in_preview && let Some(at) = hit.rendered.clone().or(hit.rendered_near.map(|p| p..p)) {
            self.preview.update(cx, |p, cx| {
                let _ = p.reveal_range(at, cx);
            });
        }
    }

    /// Close the find bar (Esc or Done). The query stays for Find Next.
    fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_find(cx);
        let (in_editor, _) = self.find_panes();
        if in_editor {
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    /// Hide the bar and the highlights.
    pub(super) fn hide_find(&mut self, cx: &mut Context<Self>) {
        self.find.bar = None;
        self.find.hits.clear();
        self.find.current = None;
        self.paint_matches(cx);
        cx.notify();
    }

    /// Before the editor's text is replaced from outside (another file
    /// opened in this tab, or the file changed on disk), drop the painted
    /// matches and their positions. The editor stretches a decoration over
    /// text that replaces it, so the inverted current match would flash
    /// over the whole new document until the refresh; and the old
    /// positions don't describe the new text. The refresh that follows the
    /// change finds and paints the matches again.
    pub(super) fn forget_matches_before_text_change(&mut self, cx: &mut Context<Self>) {
        if self.find.hits.is_empty() && self.find.current.is_none() {
            return;
        }
        self.find.hits.clear();
        self.find.current = None;
        self.paint_matches(cx);
    }

    /// After the document or the view changes, search again once the
    /// preview has laid out the new text.
    pub(super) fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        if self.find.bar.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            this.update(cx, |this, cx| this.refresh_find(false, cx)).ok();
        })
        .detach();
    }

    fn toggle_find_option(&mut self, set: fn(&mut Options), cx: &mut Context<Self>) {
        set(&mut self.find.options);
        self.refresh_find(true, cx);
    }

    /// The find bar, when shown.
    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.find.bar.as_ref()?;
        let (count, bad) = match (&self.find.error, self.find.current, self.find.hits.len()) {
            (Some(e), _, _) => (e.clone(), true),
            (None, _, 0) if self.find.query.is_empty() => (String::new(), false),
            (None, _, 0) => ("No matches".to_string(), true),
            (None, Some(i), n) => (format!("{} of {n}", i + 1), false),
            (None, None, n) => (format!("{n} matches"), false),
        };
        let muted = cx.theme().muted_foreground;
        let options = self.find.options;
        let toggle = |id: &'static str, icon: IconName, tip: &'static str, on: bool, set: fn(&mut Options)| {
            Button::new(id)
                .icon(icon)
                .xsmall()
                .ghost()
                .selected(on)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_find_option(set, cx)))
        };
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
                        this.close_find_bar(window, cx);
                    }
                }))
                .child(Icon::new(IconName::Search).size_4().text_color(muted))
                .child(div().w(px(260.)).child(Input::new(&bar.input).small()))
                .child(toggle("find-case", IconName::CaseSensitive, "Match Case", options.match_case, |o| {
                    o.match_case = !o.match_case
                }))
                .child(toggle("find-word", IconName::WholeWord, "Whole Word", options.whole_word, |o| {
                    o.whole_word = !o.whole_word
                }))
                .child(toggle("find-regex", IconName::Regex, "Regular Expression", options.regex, |o| {
                    o.regex = !o.regex
                }))
                .child(
                    div().min_w(px(90.)).text_sm().text_color(if bad { cx.theme().danger } else { muted }).child(count),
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
                        .on_click(cx.listener(|this, _, window, cx| this.close_find_bar(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob would bring in gpui_kit's `test` macro.
    use super::{nearest, step};
    use crate::search::Hit;

    #[test]
    fn steps_wrap_around() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(Some(0), 0, true), None);
    }

    #[test]
    fn searching_again_keeps_the_place() {
        let hit = |pos| Hit { source: Some(pos..pos + 1), rendered: None, source_pos: pos, rendered_near: None };
        let hits = vec![hit(0), hit(10), hit(20)];
        assert_eq!(nearest(&hits, (9, 0)), Some(1));
        assert_eq!(nearest(&hits, (25, 0)), Some(0), "wraps to the first");
        assert_eq!(nearest(&[], (0, 0)), None);
    }
}

/// Find's highlight colours.
#[derive(Debug)]
struct MatchColors {
    /// The current match: background and text.
    current: (Hsla, Hsla),
    /// The other matches: background and text.
    other: (Hsla, Hsla),
}

impl MatchColors {
    fn of(&self, is_current: bool) -> (Hsla, Hsla) {
        if is_current { self.current } else { self.other }
    }
}

/// How far the other matches' block moves from the page toward the text
/// colour: between the selection (`SELECTION_STRENGTH`, the faintest mark)
/// and the current match (fully inverted), so all three tell apart even
/// where they overlap.
pub(super) const OTHER_MATCH_STRENGTH: f32 = 0.66;

/// Only the theme's own two colours, so they work in any theme, imported
/// ones included, with nothing of ours to clash. The current match is
/// inverted (page colour on text colour); the others' block is 66% of the
/// way from the page to the text colour, with whichever of the two colours
/// stands out more on it as their text. (A dim theme's matches are as
/// dim as the theme: mscribe can't tell a theme is dim, and doesn't try.)
fn match_colors(background: Hsla, text: Hsla) -> MatchColors {
    let (page, ink) = (Rgba::from(background), Rgba::from(text));
    let other: Hsla = mix(page, ink, OTHER_MATCH_STRENGTH).into();
    MatchColors {
        current: (text, background),
        other: (other, gpui_kit::base::input::mark_text(background, text, other)),
    }
}

/// `a` moved toward `b` by `t` (0 to 1).
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1. }
}

#[cfg(test)]
mod match_color_tests {
    use super::match_colors;
    use gpui_kit::{Hsla, Rgba, rgb};

    /// WCAG contrast ratio between two colours.
    fn contrast(x: Rgba, y: Rgba) -> f32 {
        let lum = |c: Rgba| {
            let f = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
        };
        let (a, b) = (lum(x), lum(y));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn selection_other_matches_and_the_current_match_are_three_steps() {
        // (name, page, text) as mscribe uses them: its own, then imported
        // themes of every kind, dim ones included.
        for (name, page, text) in [
            ("mscribe Light", 0xF4EEE2, 0x2D2924),
            ("mscribe Dark", 0x221F1C, 0xDAD3C7),
            ("AdventureTime", 0x1F1D45, 0xF8DCC0),
            ("Belafonte Night", 0x20111B, 0x968C83),
            ("Gruber Darker", 0x181818, 0xE4E4E4),
            ("Seafoam Pastel", 0x243435, 0xD4E7D4),
            ("Solarized Darcula", 0x3D3F41, 0xD2D8D9),
            ("Synthwave", 0x1C1A29, 0xE0E0E0),
            ("SynthWave '84", 0x262335, 0xFFFFFF),
            ("Tomorrow Night Bright", 0x000000, 0xEAEAEA),
        ] {
            let (page, text): (Rgba, Rgba) = (rgb(page), rgb(text));
            let c = match_colors(Hsla::from(page), Hsla::from(text));
            let selection = gpui_kit::base::input::selection_fill(
                Hsla::from(page),
                Hsla::from(text),
                gpui_kit::base::input::SELECTION_STRENGTH,
            );
            // The current match is inverted; the others' text is whichever theme colour reads best.
            assert_eq!(c.current.1, Hsla::from(page), "{name}");
            let best = gpui_kit::base::input::mark_text(Hsla::from(page), Hsla::from(text), c.other.0);
            assert_eq!(c.other.1, best, "{name}");
            // Each step's block is further from the page, so it reads more strongly.
            let from_page = |h: Hsla| contrast(Rgba::from(h), page);
            let (s, o, cur) = (from_page(selection), from_page(c.other.0), from_page(c.current.0));
            assert!(s < o && o < cur, "{name}: selection {s:.2}, other {o:.2}, current {cur:.2}");
            // The current match is as readable as the theme itself.
            assert!((cur - contrast(page, text)).abs() < 0.05, "{name}");
        }
    }
}

/// The patched gpui-base: a preview highlight with a text colour recolours
/// its range's text, and only that (vendor/README.md).
#[cfg(test)]
mod preview_recolour_tests {
    use gpui_kit::base::test_support::range_highlight_text_runs;
    use gpui_kit::component::text::RangeHighlight;
    use gpui_kit::{Hsla, TextStyle, black, red, white};

    /// Each byte's colour, from the runs.
    fn colours(text: &str, highlights: &[RangeHighlight], selection: Option<std::ops::Range<usize>>) -> Vec<Hsla> {
        let style = TextStyle { color: black(), ..Default::default() };
        let runs = range_highlight_text_runs(text, &style, highlights, selection, white());
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len(), "runs cover the text");
        runs.iter().flat_map(|r| std::iter::repeat_n(r.color, r.len)).collect()
    }

    #[test]
    fn a_highlight_with_a_text_colour_recolours_only_its_range() {
        let text = "Find the build here";
        let colours = colours(text, &[RangeHighlight::new(9..14, white()).with_foreground(red())], None);
        for (i, colour) in colours.iter().enumerate() {
            let expected = if (9..14).contains(&i) { red() } else { black() };
            assert_eq!(*colour, expected, "byte {i} ({:?})", &text[i..i + 1]);
        }
    }

    #[test]
    fn a_faint_selection_keeps_the_text_colour_and_a_highlight_wins_over_it() {
        // "the build" selected on a white page; "build" is also Find's match (red text).
        let text = "Find the build here";
        let colours = colours(text, &[RangeHighlight::new(9..14, black()).with_foreground(red())], Some(5..14));
        for (i, colour) in colours.iter().enumerate() {
            // A faint selection keeps the text colour (black stands out more on its light fill).
            let expected = if (9..14).contains(&i) { red() } else { black() };
            assert_eq!(*colour, expected, "byte {i} ({:?})", &text[i..i + 1]);
        }
    }

    #[test]
    fn a_background_only_highlight_leaves_the_text_alone() {
        let colours = colours("Find the build here", &[RangeHighlight::new(9..14, white())], None);
        assert!(colours.iter().all(|c| *c == black()));
    }
}

/// Opening another file in a tab with Find open: the old matches mustn't be
/// stretched over the new text (the inverted current match flashed over the
/// whole document until the refresh).
#[cfg(test)]
mod text_change_tests {
    use crate::app::MainWindow;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::time::Duration;

    #[gpui_kit::test]
    fn opening_another_file_drops_the_old_matches_first(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx): (_, &mut VisualTestContext) =
            cx.add_window_view(|window, cx| MainWindow::new(None, false, window, cx));
        let dir = std::env::temp_dir().join(format!("mscribe-find-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.md"), dir.join("b.md"));
        std::fs::write(&a, "# A\n\nOne theme, two theme.\n").unwrap();
        std::fs::write(&b, "# B\n\nA longer document with nothing in it that matches the search at all.\n").unwrap();

        let doc = view.read_with(cx, |this, _| this.doc().clone());
        doc.update_in(cx, |d, window, cx| {
            d.load_file(a.clone(), window, cx);
            d.open_find_bar(Some("theme".into()), window, cx);
        });
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        let painted =
            doc.read_with(cx, |d, cx| d.find.decorations.as_ref().map(|c| c.get_ranges(cx)).unwrap_or_default());
        assert_eq!(painted.len(), 2, "both matches are painted in a.md");

        // Open b.md in the same tab, and look before Find's refresh runs.
        doc.update_in(cx, |d, window, cx| d.load_file(b.clone(), window, cx));
        let (current, others) = doc.read_with(cx, |d, cx| {
            let all = d.find.decorations.as_ref().map(|c| c.get_ranges(cx)).unwrap_or_default();
            (all.clone(), all)
        });
        assert!(current.is_empty(), "the old current match was kept over the new text: {current:?}");
        assert!(others.is_empty(), "old matches were kept over the new text: {others:?}");

        // The refresh finds nothing in b.md.
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        let current =
            doc.read_with(cx, |d, cx| d.find.decorations.as_ref().map(|c| c.get_ranges(cx)).unwrap_or_default());
        assert!(current.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
