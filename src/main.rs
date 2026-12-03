//! mscribe technical spike: editor + live preview, reading width, sideways
//! scrolling tables with a pop-out window, and Terminal theme import.
//!
//! Run with `cargo run -- path/to/file.md` (defaults to samples/roadmap.md).

#![recursion_limit = "512"]

mod terminal_theme;

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::text::{TableData, TextView, TextViewStyle};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeConfig, ThemeMode, h_resizable,
    resizable_panel,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::base::{Selectable as _, h_flex, v_flex};
use gpui_kit::*;

use terminal_theme::{MarkdownPalette, TerminalTheme};

actions!(mscribe, [Quit]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Edit,
    Split,
    Read,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadingWidth {
    Readable,
    Wide,
    Full,
}

impl ReadingWidth {
    fn max(self) -> Option<Pixels> {
        match self {
            ReadingWidth::Readable => Some(px(720.)),
            ReadingWidth::Wide => Some(px(1120.)),
            ReadingWidth::Full => None,
        }
    }
}

struct MainWindow {
    path: PathBuf,
    editor: Entity<EditorState>,
    layout: Layout,
    width: ReadingWidth,
    themes: Vec<TerminalTheme>,
    /// `None` = the built-in light theme.
    theme_ix: Option<usize>,
    raise_contrast: bool,
    palette: Option<MarkdownPalette>,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| format!("# Could not open file\n\n{}: {err}", path.display()));
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .default_value(text)
        });
        let sub = cx.subscribe_in(&editor, window, |_, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let theme_dir = dirs_home().join("Documents/Terminal Themes");
        let themes = TerminalTheme::load_dir(&theme_dir);
        eprintln!("loaded {} Terminal themes from {}", themes.len(), theme_dir.display());
        Self {
            path,
            editor,
            layout: Layout::Split,
            width: ReadingWidth::Readable,
            themes,
            theme_ix: None,
            raise_contrast: true,
            palette: None,
            _subscriptions: vec![sub],
        }
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.theme_ix.and_then(|ix| self.themes.get(ix)) {
            None => {
                self.palette = None;
                Theme::change(ThemeMode::Light, Some(window), cx);
            }
            Some(t) => {
                let palette = MarkdownPalette::from_terminal(t, self.raise_contrast);
                match serde_json::from_value::<ThemeConfig>(palette.to_theme_json()) {
                    Ok(config) => {
                        let config = Rc::new(config);
                        Theme::update(cx, |theme| theme.apply_config(&config));
                    }
                    Err(err) => eprintln!("theme {}: {err}", t.name),
                }
                self.palette = Some(palette);
            }
        }
        cx.notify();
    }

    fn cycle_theme(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.themes.len() as isize + 1; // +1 for the built-in theme
        let cur = self.theme_ix.map(|i| i as isize + 1).unwrap_or(0);
        let next = (cur + step).rem_euclid(n);
        self.theme_ix = if next == 0 { None } else { Some(next as usize - 1) };
        self.apply_theme(window, cx);
    }

    fn theme_label(&self) -> SharedString {
        match &self.palette {
            None => "mscribe Light".into(),
            Some(p) => p.name.clone().into(),
        }
    }

    fn contrast_note(&self) -> Option<SharedString> {
        let p = self.palette.as_ref()?;
        if p.original_text_contrast >= 4.5 {
            return None;
        }
        Some(if p.text_brightened {
            format!("Dim theme: text {:.1}:1, brightened for reading", p.original_text_contrast).into()
        } else {
            format!("Dim theme: text {:.1}:1", p.original_text_contrast).into()
        })
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout_btn = |id: &'static str, label: &'static str, value: Layout, cx: &mut Context<Self>| {
            Button::new(id)
                .label(label)
                .small()
                .selected(self.layout == value)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.layout = value;
                    cx.notify();
                }))
        };
        let width_btn = |id: &'static str, label: &'static str, value: ReadingWidth, cx: &mut Context<Self>| {
            Button::new(id)
                .label(label)
                .small()
                .selected(self.width == value)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.width = value;
                    cx.notify();
                }))
        };
        let file_name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(file_name))
            .child(div().flex_1())
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Layout"))
            .child(layout_btn("edit", "Edit", Layout::Edit, cx))
            .child(layout_btn("split", "Split", Layout::Split, cx))
            .child(layout_btn("read", "Read", Layout::Read, cx))
            .child(div().w_4())
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Width"))
            .child(width_btn("readable", "Readable", ReadingWidth::Readable, cx))
            .child(width_btn("wide", "Wide", ReadingWidth::Wide, cx))
            .child(width_btn("full", "Full", ReadingWidth::Full, cx))
            .child(div().w_4())
            .child(
                Button::new("theme-prev")
                    .label("◀")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(-1, window, cx))),
            )
            .child(
                div()
                    .min_w(px(170.))
                    .text_sm()
                    .text_center()
                    .child(self.theme_label()),
            )
            .child(
                Button::new("theme-next")
                    .label("▶")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(1, window, cx))),
            )
            .child(
                Button::new("contrast")
                    .label("Boost dim text")
                    .small()
                    .selected(self.raise_contrast)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.raise_contrast = !this.raise_contrast;
                        this.apply_theme(window, cx);
                    })),
            )
    }

    fn preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.editor.read(cx).value();
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let style = TextViewStyle::default().table(table);

        let column = div()
            .w_full()
            .mx_auto()
            .px_10()
            .py_8()
            .when_some(self.width.max(), |d, w| d.max_w(w))
            .child(
                TextView::markdown("preview", source)
                    .style(style)
                    .selectable(true)
                    .table_actions(|table: &TableData, _, _| {
                        let table = table.clone();
                        h_flex().justify_end().child(
                            Button::new("pop-out")
                                .label("Open in window")
                                .xsmall()
                                .ghost()
                                .on_click(move |_, _, cx| open_table_window(table.clone(), cx)),
                        )
                    }),
            );

        div()
            .id("preview-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(column)
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let editor = div().size_full().child(
            Editor::new(&self.editor).h_full().bordered(false),
        );
        let body: AnyElement = match self.layout {
            Layout::Edit => editor.into_any_element(),
            Layout::Read => self.preview(cx).into_any_element(),
            Layout::Split => h_resizable("split")
                .child(resizable_panel().child(editor))
                .child(resizable_panel().child(self.preview(cx)))
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.toolbar(cx))
            .child(div().flex_1().min_h_0().child(body))
            .child(
                h_flex()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().status_bar)
                    .text_color(cx.theme().muted_foreground)
                    .child(self.path.display().to_string())
                    .child(div().flex_1())
                    .children(self.contrast_note())
                    .child(format!("{} Terminal themes found", self.themes.len())),
            )
    }
}

/// A table popped out of the preview into its own window.
struct TableWindow {
    table: TableData,
}

impl Render for TableWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        div()
            .id("table-window")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .p_6()
            .child(
                TextView::markdown("popped-table", self.table.markdown.clone())
                    .style(TextViewStyle::default().table(table))
                    .selectable(true),
            )
    }
}

fn open_table_window(table: TableData, cx: &mut App) {
    let title = match table.headers.first() {
        Some(h) => format!("Table: {h} …"),
        None => "Table".to_owned(),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(560.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    if let Err(err) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| TableWindow { table })) {
        eprintln!("could not open table window: {err:#}");
    }
}

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/samples/roadmap.md")));

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1400.), px(900.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("mscribe".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| MainWindow::new(path, window, cx))
        })
        .expect("failed to open window");
        cx.activate(true);
    });
}
