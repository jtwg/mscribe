//! Checks how GPUI Kit's editor lays out text, in headless test windows.

use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::{
    AppContext as _, Context, DefiniteLength, Entity, IntoElement, ParentElement as _, Pixels, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div, px, relative,
};

struct Harness {
    state: Entity<EditorState>,
    text_size: Pixels,
    line_height: Option<f32>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut editor = Editor::new(&self.state).text_size(self.text_size);
        if let Some(lh) = self.line_height {
            let lh: DefiniteLength = relative(lh);
            editor = editor.line_height(lh);
        }
        div().size_full().child(editor)
    }
}

/// The row height an editor lays out with, for a text size and an optional
/// line height set on it.
fn row_height(cx: &mut TestAppContext, text_size: f32, line_height: Option<f32>) -> Pixels {
    cx.update(gpui_kit::component::init);
    let mut state = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| EditorState::new(window, cx).default_value("# Heading\n\nSome text.\nMore text."));
        state = Some(editor.clone());
        Harness { state: editor, text_size: px(text_size), line_height }
    });
    let state = state.unwrap();
    VisualTestContext::update(cx, |window, cx| window.draw(cx).clear(cx));
    cx.read(|cx| state.read(cx).line_height().expect("the editor must lay out"))
}

#[gpui_kit::test]
fn default_line_height_is_one_and_a_half(cx: &mut TestAppContext) {
    assert_eq!(row_height(cx, 16., None), px(24.));
}

#[gpui_kit::test]
fn line_height_set_on_the_editor_overrides_the_default(cx: &mut TestAppContext) {
    assert_eq!(row_height(cx, 16., Some(1.25)), px(20.));
    assert_eq!(row_height(cx, 16., Some(2.0)), px(32.));
    assert_eq!(row_height(cx, 20., Some(1.6)), px(32.));
}

// ---- The preview -------------------------------------------------------------

use gpui_kit::component::text::{TextView, TextViewState};

struct PreviewHarness {
    state: Entity<TextViewState>,
    line_height: Option<f32>,
}

impl Render for PreviewHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut container = div().w(px(600.)).text_size(px(16.));
        if let Some(lh) = self.line_height {
            container = container.line_height(relative(lh));
        }
        container.child(TextView::new(&self.state))
    }
}

/// The laid-out height of a ten-line paragraph in the preview.
fn preview_height(cx: &mut TestAppContext, line_height: Option<f32>) -> Pixels {
    cx.update(gpui_kit::component::init);
    // Hard line breaks (two trailing spaces) keep it to exactly ten lines.
    let text: String = (1..=10).map(|i| format!("Line {i}  \n")).collect();
    let mut state = None;
    let (_, cx) = cx.add_window_view(|_, cx| {
        let preview = cx.new(|cx| TextViewState::markdown(&text, cx));
        state = Some(preview.clone());
        PreviewHarness { state: preview, line_height }
    });
    let state = state.unwrap();
    VisualTestContext::update(cx, |window, cx| window.draw(cx).clear(cx));
    cx.read(|cx| state.read(cx).bounds().size.height)
}

#[gpui_kit::test]
fn preview_line_height_follows_its_container(cx: &mut TestAppContext) {
    let tight = preview_height(cx, Some(1.25));
    let loose = preview_height(cx, Some(2.0));
    // Ten lines: 2.0 vs 1.25 at 16px is 10 x (32 - 20) = 120px taller.
    let grew = loose - tight;
    println!("preview: 1.25 -> {tight:?}, 2.0 -> {loose:?}, difference {grew:?}");
    assert!((grew - px(120.)).abs() < px(2.), "difference {grew:?}");
}
