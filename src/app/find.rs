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
use gpui_kit::component::input::{
    Input, InputEvent, InputState, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle, TextDecoration,
    TextDecorationCollection,
};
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
    decorations: Option<RangeDecorationCollection>,
    /// The editor's current match, inverted.
    current_decoration: Option<TextDecorationCollection>,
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

        let decorations: Vec<RangeDecoration> = if showing {
            self.find
                .hits
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != current)
                .filter_map(|(_, h)| h.source.clone())
                .map(|r| RangeDecoration::new(r).with_style(RangeDecorationStyle::Fill).with_color(colors.other))
                .collect()
        } else {
            Vec::new()
        };
        match &self.find.decorations {
            Some(collection) => collection.set(decorations, cx),
            None if !decorations.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| e.create_range_decorations_collection(decorations, cx));
                self.find.decorations = Some(collection);
            }
            None => {}
        }
        // The current match, inverted.
        let inverted: Vec<TextDecoration> = current
            .filter(|_| showing)
            .and_then(|i| self.find.hits.get(i))
            .and_then(|h| h.source.clone())
            .map(|r| {
                let style = HighlightStyle {
                    color: Some(colors.current_text),
                    background_color: Some(colors.current),
                    ..Default::default()
                };
                vec![TextDecoration::new(r, style)]
            })
            .unwrap_or_default();
        match &self.find.current_decoration {
            Some(collection) => collection.set(inverted, cx),
            None if !inverted.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| e.create_decorations_collection(inverted, cx));
                self.find.current_decoration = Some(collection);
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
                        if Some(i) == current {
                            RangeHighlight::new(r, colors.current).with_foreground(colors.current_text)
                        } else {
                            RangeHighlight::new(r, colors.other)
                        }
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
    /// The current match: its background and its text, inverted.
    current: Hsla,
    current_text: Hsla,
    /// The other matches' background.
    other: Hsla,
}

/// Only the theme's own two colours, so they work in any theme, imported
/// ones included, with nothing to clash: the current match inverted (the
/// page's colour on the text's), as readable as the theme itself and
/// unmistakable; the others tinted with the text colour, which moves the
/// page toward the text, so they're visible and stay readable.
fn match_colors(background: Hsla, text: Hsla) -> MatchColors {
    MatchColors { current: text, current_text: background, other: text.opacity(0.20) }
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

    /// `top` (translucent) painted over `under`.
    fn over(top: Hsla, under: Rgba) -> Rgba {
        let t = Rgba::from(top);
        let a = t.a;
        Rgba {
            r: t.r * a + under.r * (1. - a),
            g: t.g * a + under.g * (1. - a),
            b: t.b * a + under.b * (1. - a),
            a: 1.,
        }
    }

    #[test]
    fn matches_are_visible_and_readable_in_themes_with_readable_text() {
        // (name, background, text): ours, then imported themes of different kinds.
        for (name, bg, text) in [
            ("mscribe Light", 0xF4EEE2, 0x2D2924),
            ("mscribe Dark", 0x221F1C, 0xDAD3C7),
            ("SynthWave", 0x262335, 0xFFFFFF),
            ("Gruber Darker", 0x181818, 0xE4E4EF),
            ("Black on white", 0xFFFFFF, 0x000000),
            ("Green on black", 0x000000, 0x00FF00),
        ] {
            let (bg, text): (Rgba, Rgba) = (rgb(bg), rgb(text));
            let c = match_colors(Hsla::from(bg), Hsla::from(text));
            // The current match is as readable as the theme: its colours swapped.
            let (inverted, theme) = (contrast(Rgba::from(c.current), Rgba::from(c.current_text)), contrast(bg, text));
            assert!((inverted - theme).abs() < 0.05, "{name}: {inverted:.2} vs {theme:.2}");
            // The others: readable, and visible on the page.
            let other = over(c.other, bg);
            let ratio = contrast(other, text);
            assert!(ratio >= 4.5, "{name}: text on another match {ratio:.1}:1");
            let d = ((other.r - bg.r).powi(2) + (other.g - bg.g).powi(2) + (other.b - bg.b).powi(2)).sqrt();
            assert!(d >= 0.2, "{name}: other matches only {d:.2} from the page");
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
    fn colours(text: &str, highlights: &[RangeHighlight]) -> Vec<Hsla> {
        let style = TextStyle { color: black(), ..Default::default() };
        let runs = range_highlight_text_runs(text, &style, highlights);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len(), "runs cover the text");
        runs.iter().flat_map(|r| std::iter::repeat_n(r.color, r.len)).collect()
    }

    #[test]
    fn a_highlight_with_a_text_colour_recolours_only_its_range() {
        let text = "Find the build here";
        let colours = colours(text, &[RangeHighlight::new(9..14, white()).with_foreground(red())]);
        for (i, colour) in colours.iter().enumerate() {
            let expected = if (9..14).contains(&i) { red() } else { black() };
            assert_eq!(*colour, expected, "byte {i} ({:?})", &text[i..i + 1]);
        }
    }

    #[test]
    fn a_background_only_highlight_leaves_the_text_alone() {
        let colours = colours("Find the build here", &[RangeHighlight::new(9..14, white())]);
        assert!(colours.iter().all(|c| *c == black()));
    }
}
