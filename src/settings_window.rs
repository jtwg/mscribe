//! The Settings window (⌘,), per Apple's Human Interface Guidelines: panes in a
//! toolbar, the title naming the current pane, reopening on the last pane,
//! changes applying immediately, no minimize or zoom.

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{ImportTheme, MainWindow};
use crate::fonts;
use crate::settings::{Settings, SettingsPane, ThemeChoice};
use gpui_kit::component::tooltip::Tooltip;

/// The info tooltip beside Import Terminal Theme….
const IMPORT_THEME_HELP: &str = "Change mscribe's colors to those of a macOS Terminal theme (a .terminal file). \
     You can find these themes online, or export one from Terminal: Settings › Profiles, \
     select a profile, then ⋯ › Export…";

/// Beside Reset mscribe….
const RESET_HINT: &str =
    "Return every setting to its default and forget the sidebar\u{2019}s folders. Imported themes are kept.";

/// The Reset mscribe… confirmation.
const RESET_DETAIL: &str = "Every setting goes back to its default, every window closes, and the sidebar\u{2019}s \
     folders and Vim history are forgotten. Imported themes are kept, and your files aren\u{2019}t changed.";

/// A font in a picker, drawn in its own typeface.
#[derive(Clone)]
struct FontItem {
    label: SharedString,
    family: SharedString,
    /// Saved in settings; empty = the default.
    value: String,
}

impl SearchableListItem for FontItem {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().font_family(self.family.clone()).child(self.label.clone())
    }
}

type FontSelect = SelectState<Vec<FontItem>>;

/// A theme in the Theme pop-up: built in, or imported.
#[derive(Clone)]
struct ThemeItem {
    label: SharedString,
    value: ThemeChoice,
}

impl SearchableListItem for ThemeItem {
    type Value = ThemeChoice;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

type ThemeSelect = SelectState<Vec<ThemeItem>>;

/// The Theme pop-up's items: the built-in choices, then the imported themes
/// (id, name) by name. A pop-up holds any number of them, where a list of
/// radio buttons ran off the bottom of the window.
fn theme_items(imported: &[(String, String)]) -> Vec<ThemeItem> {
    let builtin = [("Match System", ThemeChoice::System), ("Light", ThemeChoice::Light), ("Dark", ThemeChoice::Dark)];
    builtin
        .into_iter()
        .map(|(label, value)| ThemeItem { label: label.into(), value })
        .chain(
            imported
                .iter()
                // Names come from imported files: shown safely, as titles are (review #23).
                .map(|(id, name)| ThemeItem {
                    label: crate::links::display_safe(name).into(),
                    value: ThemeChoice::Imported(id.clone()),
                }),
        )
        .collect()
}

/// The open Settings window, so ⌘, brings it forward instead of opening another.
#[derive(Default)]
struct SettingsWindowHandle(Option<AnyWindowHandle>);
impl Global for SettingsWindowHandle {}

pub struct SettingsWindow {
    reading: Entity<FontSelect>,
    mono: Entity<FontSelect>,
    theme: Entity<ThemeSelect>,
    /// The Appearance pane's sample source, read-only.
    theme_source: Entity<EditorState>,
    /// The imported themes (id, name) the Theme pop-up was last filled with.
    imported: Vec<(String, String)>,
    show_all_mono: bool,
    installed: Vec<String>,
    fixed_width: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

const SAMPLE: &str = "# Release notes\n\nmscribe opens any folder on your Mac and shows the Markdown inside it.\n\n## What's new\n\n- Bigger and Smaller in the Format menu\n- Inline `code` uses the fixed-width font\n";
/// The Appearance pane's sample, rendered and as source: the parts of a
/// document a theme colors (headings, emphasis, links, code, quotes).
const THEME_SAMPLE: &str = "## Field notes\n\nRead **slowly**, keep *notes*, follow [links](https://example.com), and quote `code`.\n\n- [x] Lists and tasks\n\n> A quote, set apart.\n\n```rust\nfn main() {\n    let tide = 0.3; // metres\n    println!(\"Low tide: {tide} m\");\n}\n```\n";

const EDITOR_SAMPLE: &[&str] = &[
    "# Release notes",
    "",
    "mscribe opens any folder on",
    "your Mac and shows the",
    "Markdown inside it.",
    "",
    "## What's new",
];

impl SettingsWindow {
    /// Open Settings, or bring it to the front if it's already open.
    pub fn open(cx: &mut App) {
        if let Some(handle) = cx.try_global::<SettingsWindowHandle>().and_then(|h| h.0)
            && cx.windows().contains(&handle)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        // Settings are the same in every window; read them from the front one.
        let Some(view) = crate::app::front_window(cx).and_then(|(_, v)| v.upgrade()) else { return };
        let settings = view.read(cx).settings().clone();
        let installed: Vec<String> = view.read(cx).installed_fonts().iter().cloned().collect();
        let fixed_width: Vec<String> = fonts::fixed_width_families(cx).into_iter().collect();
        let imported = view.read(cx).imported_themes();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(720.), px(620.)), cx))),
            titlebar: Some(TitlebarOptions {
                title: Some(pane_title(settings.settings_pane).into()),
                ..Default::default()
            }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Self::new(settings, installed, fixed_width, imported, window, cx))
        });
        match opened {
            Ok((handle, _)) => cx.set_global(SettingsWindowHandle(Some(handle))),
            Err(err) => eprintln!("mscribe: could not open Settings: {err:#}"),
        }
    }

    /// Reset mscribe…: confirm, then every setting back to its default.
    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = window.prompt(PromptLevel::Warning, "Reset mscribe?", Some(RESET_DETAIL), &["Reset", "Cancel"], cx);
        cx.spawn(async move |_, cx| {
            if rx.await == Ok(0) {
                cx.update(|cx| cx.defer(crate::app::reset_all));
            }
        })
        .detach();
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_6()
            .py_3()
            .gap_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("reset")
                    .label("Reset mscribe\u{2026}")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_reset(window, cx))),
            )
            .child(hint(RESET_HINT, cx.theme().muted_foreground))
    }

    fn new(
        settings: Settings,
        installed: Vec<String>,
        fixed_width: Vec<String>,
        imported: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reading_items = font_items("System Font", fonts::SYSTEM_FONT, &installed);
        let reading_ix = selected_index(&reading_items, settings.reading_font.as_deref());
        let reading = cx.new(|cx| SelectState::new(reading_items, Some(reading_ix), window, cx).searchable(true));

        // A saved fixed-width font outside the list (chosen with "Show all
        // fonts") keeps the full list showing.
        let show_all_mono = settings.mono_font.as_ref().is_some_and(|f| !fixed_width.contains(f));
        let mono_items =
            font_items("Menlo (default)", fonts::DEFAULT_MONO, if show_all_mono { &installed } else { &fixed_width });
        let mono_ix = selected_index(&mono_items, settings.mono_font.as_deref());
        let mono = cx.new(|cx| SelectState::new(mono_items, Some(mono_ix), window, cx).searchable(true));

        let items = theme_items(&imported);
        let theme_ix = items.iter().position(|i| i.value == settings.theme).unwrap_or(0);
        let theme =
            cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(theme_ix)), window, cx).searchable(true));

        let theme_source = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .line_number(false)
                .default_value(THEME_SAMPLE);
            editor.set_readonly(true, cx);
            editor
        });

        let subs = vec![
            cx.subscribe_in(&reading, window, |this, _, event: &SelectEvent<Vec<FontItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    let font = (!value.is_empty()).then(|| value.clone());
                    this.change(cx, move |s| s.reading_font = font);
                }
            }),
            cx.subscribe_in(&mono, window, |this, _, event: &SelectEvent<Vec<FontItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    let font = (!value.is_empty()).then(|| value.clone());
                    this.change(cx, move |s| s.mono_font = font);
                }
            }),
            cx.subscribe_in(&theme, window, |this, _, event: &SelectEvent<Vec<ThemeItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(pick)) = event {
                    let pick = pick.clone();
                    this.with_main(cx, move |main, window, cx| main.set_theme(pick, window, cx));
                }
            }),
        ];
        Self {
            reading,
            mono,
            theme,
            theme_source,
            imported,
            show_all_mono,
            installed,
            fixed_width,
            _subscriptions: subs,
        }
    }

    /// The front document window, which applies changes and passes them to
    /// the other windows.
    fn main(&self, cx: &App) -> Option<(AnyWindowHandle, WeakEntity<MainWindow>)> {
        crate::app::front_window(cx)
    }

    /// The current settings.
    fn settings(&self, cx: &App) -> Option<Settings> {
        self.main(cx).and_then(|(_, v)| v.upgrade()).map(|m| m.read(cx).settings().clone())
    }

    /// Change settings in the main window, which saves and applies them.
    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings) + 'static) {
        let Some((handle, view)) = self.main(cx) else { return };
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |main, cx| main.update_settings(change, window, cx)).ok();
        });
        cx.notify();
    }

    /// Run something on the main window that needs its window.
    fn with_main(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut MainWindow, &mut Window, &mut Context<MainWindow>) + 'static,
    ) {
        let Some((handle, view)) = self.main(cx) else { return };
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |main, cx| f(main, window, cx)).ok();
        });
        cx.notify();
    }

    fn set_pane(&mut self, pane: SettingsPane, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(pane_title(pane));
        self.change(cx, move |s| s.settings_pane = pane);
    }

    fn set_show_all_mono(&mut self, show_all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_all_mono = show_all;
        let list = if show_all { &self.installed } else { &self.fixed_width };
        let items = font_items("Menlo (default)", fonts::DEFAULT_MONO, list);
        let current = self.settings(cx).and_then(|s| s.mono_font);
        let ix = selected_index(&items, current.as_deref());
        self.mono.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            state.set_selected_index(Some(ix), window, cx);
        });
        cx.notify();
    }

    /// Refill the Theme pop-up when themes were imported or removed, and
    /// select the theme in use (an import selects the new theme).
    fn sync_themes(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) {
        let imported =
            self.main(cx).and_then(|(_, v)| v.upgrade()).map(|m| m.read(cx).imported_themes()).unwrap_or_default();
        if imported != self.imported {
            let items = theme_items(&imported);
            self.theme.update(cx, |state, cx| state.set_items(items, window, cx));
            self.imported = imported;
        }
        if self.theme.read(cx).selected_value() != Some(&s.theme) {
            let choice = s.theme.clone();
            self.theme.update(cx, |state, cx| state.set_selected_value(&choice, window, cx));
        }
    }

    // ---- Panes -------------------------------------------------------------

    fn render_toolbar(&self, pane: SettingsPane, cx: &mut Context<Self>) -> impl IntoElement {
        let item =
            |id: &'static str, label: &'static str, icon: IconName, this_pane: SettingsPane, cx: &mut Context<Self>| {
                let on = pane == this_pane;
                v_flex()
                    .id(id)
                    .items_center()
                    .gap_1()
                    .px_3()
                    .py_1()
                    .min_w(px(76.))
                    .rounded_md()
                    .cursor_pointer()
                    .when(on, |d| d.bg(cx.theme().secondary_active))
                    .hover(|s| s.bg(cx.theme().secondary_hover))
                    .child(Icon::new(icon).size_5().text_color(if on {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .child(div().text_xs().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| this.set_pane(this_pane, window, cx)))
            };
        h_flex()
            .justify_center()
            .gap_1()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .child(item("pane-text", "Text", IconName::ALargeSmall, SettingsPane::Text, cx))
            .child(item("pane-appearance", "Appearance", IconName::Palette, SettingsPane::Appearance, cx))
            .child(item("pane-editor", "Editor", IconName::SquareTerminal, SettingsPane::Editor, cx))
    }

    fn render_text(&self, s: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let stepper = |id: &'static str,
                       value: String,
                       down: Box<dyn Fn(&mut Settings)>,
                       up: Box<dyn Fn(&mut Settings)>,
                       cx: &mut Context<Self>| {
            let down = std::rc::Rc::new(down);
            let up = std::rc::Rc::new(up);
            h_flex()
                .gap_1()
                .child(Button::new((id, 0usize)).icon(IconName::Minus).small().outline().on_click(cx.listener({
                    let down = down.clone();
                    move |this, _, _, cx| {
                        let down = down.clone();
                        this.change(cx, move |s| down(s));
                    }
                })))
                .child(div().min_w(px(64.)).text_center().text_sm().child(value))
                .child(Button::new((id, 1usize)).icon(IconName::Plus).small().outline().on_click(cx.listener({
                    let up = up.clone();
                    move |this, _, _, cx| {
                        let up = up.clone();
                        this.change(cx, move |s| up(s));
                    }
                })))
        };
        let clamp = |x: f32| (x.clamp(1.0, 2.4) * 10.).round() / 10.;
        let size = s.base_text_size;
        let reading_family =
            fonts::resolve(s.reading_font.as_deref(), fonts::SYSTEM_FONT, &self.installed.iter().cloned().collect());
        let mono_family =
            fonts::resolve(s.mono_font.as_deref(), fonts::DEFAULT_MONO, &self.installed.iter().cloned().collect());
        let show_all = self.show_all_mono;

        v_flex()
            .gap_3()
            .child(row(
                "Reading font:",
                h_flex()
                    .gap_2()
                    .child(Select::new(&self.reading).w(px(260.)).small())
                    .child(hint("Rendered Markdown", muted)),
            ))
            .child(row(
                "Fixed-width font:",
                h_flex().gap_2().child(Select::new(&self.mono).w(px(260.)).small()).child(
                    Checkbox::new("all-fonts").label("Show all fonts").checked(show_all).on_click(cx.listener(
                        move |this, checked: &bool, window, cx| this.set_show_all_mono(*checked, window, cx),
                    )),
                ),
            ))
            .child(row(
                "Text size:",
                h_flex()
                    .gap_2()
                    .child(stepper(
                        "size",
                        format!("{size} pt"),
                        Box::new(|s| {
                            s.base_text_size = fonts::step_size(s.base_text_size, false);
                            s.text_size = s.base_text_size;
                        }),
                        Box::new(|s| {
                            s.base_text_size = fonts::step_size(s.base_text_size, true);
                            s.text_size = s.base_text_size;
                        }),
                        cx,
                    ))
                    .child(hint("Format › Font › Actual Size (⌘0) returns here", muted)),
            ))
            .child(row(
                "Reading line height:",
                stepper(
                    "read-lh",
                    format!("{:.1}", s.reading_line_height),
                    Box::new(move |s| s.reading_line_height = clamp(s.reading_line_height - 0.1)),
                    Box::new(move |s| s.reading_line_height = clamp(s.reading_line_height + 0.1)),
                    cx,
                ),
            ))
            .child(row(
                "Editor line height:",
                stepper(
                    "edit-lh",
                    format!("{:.1}", s.editor_line_height),
                    Box::new(move |s| s.editor_line_height = clamp(s.editor_line_height - 0.1)),
                    Box::new(move |s| s.editor_line_height = clamp(s.editor_line_height + 0.1)),
                    cx,
                ),
            ))
            .child(
                h_flex()
                    .gap_3()
                    .mt_2()
                    .h(px(250.))
                    .child(sample_box(
                        "Reading",
                        div()
                            .font_family(reading_family)
                            .text_size(px(size))
                            .line_height(relative(s.reading_line_height))
                            .child(
                                TextView::markdown("settings-sample", SAMPLE).style(
                                    TextViewStyle::default()
                                        .heading_font_size(move |level, _| px(size * fonts::heading_scale(level))),
                                ),
                            ),
                        cx,
                    ))
                    .child(sample_box(
                        "Editor",
                        v_flex()
                            .font_family(mono_family)
                            .text_size(px(size * 0.875))
                            .line_height(relative(s.editor_line_height))
                            .children(
                                EDITOR_SAMPLE.iter().map(|line| div().child(if line.is_empty() { " " } else { *line })),
                            ),
                        cx,
                    )),
            )
    }

    fn render_appearance(&self, s: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        let installed = self.installed.iter().cloned().collect();
        let reading_family = fonts::resolve(s.reading_font.as_deref(), fonts::SYSTEM_FONT, &installed);
        let mono_family = fonts::resolve(s.mono_font.as_deref(), fonts::DEFAULT_MONO, &installed);
        let removable = match &s.theme {
            ThemeChoice::Imported(id) => Some(id.clone()),
            _ => None,
        };
        let theme =
            h_flex().gap_2().child(Select::new(&self.theme).w(px(260.)).small()).when_some(removable, |row, id| {
                row.child(Button::new("remove-theme").label("Remove").small().ghost().on_click(cx.listener(
                    move |this, _, _, cx| {
                        let id = id.clone();
                        this.with_main(cx, move |main, window, cx| main.remove_theme(&id, window, cx));
                    },
                )))
            });
        let raise = s.raise_contrast;
        v_flex()
            .gap_4()
            .child(row("Theme:", theme))
            .child(row(
                "",
                h_flex()
                    .gap_2()
                    .child(Button::new("import-theme").label("Import Terminal Theme…").small().outline().on_click(
                        cx.listener(|this, _, _, cx| {
                            this.with_main(cx, |main, window, cx| main.import_theme(&ImportTheme, window, cx))
                        }),
                    ))
                    .child(
                        div()
                            .id("import-theme-info")
                            .child(Icon::new(IconName::Info).size_4().text_color(cx.theme().muted_foreground))
                            .tooltip(|window, cx| Tooltip::new(IMPORT_THEME_HELP).max_w(px(260.)).build(window, cx)),
                    ),
            ))
            .child(row(
                "",
                Checkbox::new("brighten").label("Brighten dim theme text").checked(raise).on_click(cx.listener(
                    move |this, checked: &bool, _, cx| {
                        let on = *checked;
                        this.change(cx, move |s| s.raise_contrast = on);
                    },
                )),
            ))
            .child(
                h_flex()
                    .gap_3()
                    .mt_2()
                    .h(px(270.))
                    .child(sample_box(
                        "Reading",
                        div().font_family(reading_family).text_size(px(14.)).line_height(relative(1.45)).child(
                            TextView::markdown("theme-sample", THEME_SAMPLE)
                                .style(
                                    TextViewStyle::default()
                                        .heading_font_size(|level, _| px(14. * fonts::heading_scale(level))),
                                )
                                // The sample's link goes nowhere (review #22).
                                .on_link_click(|_, _, _, _| {}),
                        ),
                        cx,
                    ))
                    .child(sample_box(
                        "Editor",
                        div().size_full().font_family(mono_family).child(
                            Editor::new(&self.theme_source)
                                .h_full()
                                .bordered(false)
                                .text_size(px(12.5))
                                .line_height(relative(1.4)),
                        ),
                        cx,
                    )),
            )
    }

    fn render_editor(&self, s: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        let check =
            |id: &'static str, label: &'static str, on: bool, set: fn(&mut Settings, bool), cx: &mut Context<Self>| {
                Checkbox::new(id).label(label).checked(on).on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    let value = *checked;
                    this.change(cx, move |s| set(s, value));
                }))
            };
        let vim = s.vim_enabled;
        // Looked for each time, so a Neovim installed meanwhile is found.
        let has_neovim = crate::nvim::rpc::locate().is_some();
        let history = s.remember_vim_history;
        v_flex()
            .gap_4()
            .child(row(
                "Vim:",
                v_flex()
                    .gap_2()
                    .child(
                        Checkbox::new("vim")
                            .label("Use Vim keys in the editor")
                            .checked(vim && has_neovim)
                            .disabled(!has_neovim)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let on = *checked;
                                this.with_main(cx, move |main, window, cx| main.set_vim_enabled(on, window, cx));
                            })),
                    )
                    .when(!has_neovim, |this| this.child(hint(NO_NEOVIM_HINT, cx.theme().muted_foreground)))
                    .child(
                        Checkbox::new("vim-history")
                            .label("Remember : and / history between launches")
                            .checked(history)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let on = *checked;
                                this.with_main(cx, move |main, window, cx| {
                                    main.set_remember_vim_history(on, window, cx)
                                });
                            })),
                    )
                    .child(check(
                        "vim-clipboard",
                        "Yank, delete and put use the clipboard",
                        s.vim_clipboard,
                        |s, v| s.vim_clipboard = v,
                        cx,
                    )),
            ))
            .child(row(
                "Editor:",
                v_flex()
                    .gap_2()
                    .child(check(
                        "line-numbers",
                        "Show line numbers",
                        s.show_line_numbers,
                        |s, v| s.show_line_numbers = v,
                        cx,
                    ))
                    .child(check("wrap", "Wrap long lines", s.wrap_lines, |s, v| s.wrap_lines = v, cx)),
            ))
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.settings(cx) else {
            return div().p_6().child("The main mscribe window is closed.").into_any_element();
        };
        self.sync_themes(&s, window, cx);
        let pane = s.settings_pane;
        let body: AnyElement = match pane {
            SettingsPane::Text => self.render_text(&s, cx).into_any_element(),
            SettingsPane::Appearance => self.render_appearance(&s, cx).into_any_element(),
            SettingsPane::Editor => self.render_editor(&s, cx).into_any_element(),
        };
        // The window in the chrome color, as the sidebar and toolbars, so it
        // stands apart from the documents behind it; samples show documents.
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(self.render_toolbar(pane, cx))
            .child(div().flex_1().p_6().child(body))
            .child(self.render_footer(cx))
            .into_any_element()
    }
}

fn pane_title(pane: SettingsPane) -> &'static str {
    match pane {
        SettingsPane::Text => "Text",
        SettingsPane::Appearance => "Appearance",
        SettingsPane::Editor => "Editor",
    }
}

/// A labelled settings row: right-aligned label, then the control.
/// Shown under the Vim checkbox when there's no Neovim to run.
const NO_NEOVIM_HINT: &str = "Vim keys need Neovim, which this copy of mscribe doesn't include. \
Install it with Homebrew (brew install neovim), or build it with scripts/build-neovim.sh \
and run scripts/install.sh again.";

fn row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    h_flex().gap_4().items_start().child(div().w(px(150.)).pt_1().text_right().child(label)).child(control)
}

fn hint(text: &'static str, color: Hsla) -> impl IntoElement {
    div().text_xs().text_color(color).child(text)
}

fn sample_box(title: &'static str, content: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_lg()
        .overflow_hidden()
        .bg(cx.theme().background)
        .child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(title.to_uppercase()),
        )
        .child(div().flex_1().p_3().overflow_hidden().child(content))
}

/// A font list: the default first, then the given families.
fn font_items(default_label: &str, default_family: &str, families: &[String]) -> Vec<FontItem> {
    std::iter::once(FontItem {
        label: default_label.to_string().into(),
        family: default_family.to_string().into(),
        value: String::new(),
    })
    .chain(families.iter().map(|f| FontItem { label: f.clone().into(), family: f.clone().into(), value: f.clone() }))
    .collect()
}

/// The position of the saved font in a list (the default, if not found).
fn selected_index(items: &[FontItem], saved: Option<&str>) -> IndexPath {
    let ix = saved.and_then(|s| items.iter().position(|i| i.value == s)).unwrap_or(0);
    IndexPath::default().row(ix)
}

#[cfg(test)]
mod tests {
    use super::{ThemeChoice, theme_items};

    #[test]
    fn the_theme_pop_up_lists_built_in_themes_then_imported_ones() {
        let imported: Vec<(String, String)> = (0..40).map(|i| (format!("id-{i}"), format!("Theme {i:02}"))).collect();
        let items = theme_items(&imported);
        assert_eq!(items.len(), 43);
        let labels: Vec<&str> = items.iter().take(4).map(|i| i.label.as_ref()).collect();
        assert_eq!(labels, ["Match System", "Light", "Dark", "Theme 00"]);
        assert_eq!(items[0].value, ThemeChoice::System);
        assert_eq!(items[42].value, ThemeChoice::Imported("id-39".into()));
    }

    #[test]
    fn imported_theme_names_are_shown_safely() {
        // A right-to-left override would make "Dark\u{202E}txt.exe" read backwards.
        let items = theme_items(&[("x".into(), "Dark\u{202E}exe.txt".into())]);
        assert_eq!(items[3].label.as_ref(), "Dark<U+202E>exe.txt");
    }
}
