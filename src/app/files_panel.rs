//! Find in Files (⇧⌘F): the sidebar's Search mode.
//!
//! Searches every text file in the sidebar's folders in the background, in
//! batches, so results appear as they're found and a new query cancels the
//! old one. Clicking a result opens the file with the find bar showing the
//! same search, at that match.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::{Selectable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::MainWindow;
use crate::files_search::{self, FileResult, MAX_MATCHES};
use crate::library;
use crate::links;
use crate::search::{Matcher, Options};

actions!(mscribe, [FindInFiles]);

/// Files searched per background batch.
const BATCH: usize = 32;
/// Pause after typing before searching.
const TYPING_DELAY_MS: u64 = 250;
/// Height of every row in the results, so only visible rows are drawn.
const ROW_HEIGHT: f32 = 24.;

#[derive(Default)]
pub(super) struct FilesSearch {
    /// The sidebar is showing Search rather than the folder tree.
    pub(super) active: bool,
    input: Option<(Entity<InputState>, Subscription)>,
    query: String,
    options: Options,
    results: Vec<FileResult>,
    collapsed: HashSet<PathBuf>,
    error: Option<String>,
    searching: bool,
    /// Stopped at the match limit.
    truncated: bool,
    matches: usize,
    /// Bumped by every new search; a batch from an older one is dropped.
    generation: u64,
    /// Set to stop the running search's walk through the folders.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The result last opened: (file, line index).
    selected: Option<(PathBuf, usize)>,
}

/// One row of the results list.
enum Row {
    File(usize),
    Line(usize, usize),
}

impl FilesSearch {
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (f, file) in self.results.iter().enumerate() {
            rows.push(Row::File(f));
            if !self.collapsed.contains(&file.path) {
                rows.extend((0..file.lines.len()).map(|l| Row::Line(f, l)));
            }
        }
        rows
    }
}

impl MainWindow {
    /// ⇧⌘F: show the sidebar's Search, starting from the selection.
    pub(super) fn find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.sidebar_visible {
            self.settings.sidebar_visible = true;
            self.save_settings(cx);
            self.refresh_menus(cx);
        }
        self.files_search.active = true;
        let doc = self.doc().read(cx);
        let selected = if doc.editor.read(cx).focus_handle(cx).contains_focused(window, cx) {
            doc.editor.read(cx).selected_text().to_string()
        } else {
            doc.preview.read(cx).selected_text()
        };
        let selected = selected.trim().to_string();
        let input = self.files_search_input(window, cx);
        if !selected.is_empty() && !selected.contains('\n') && selected.len() <= 200 {
            // The change event starts the search.
            input.update(cx, |i, cx| i.set_value(selected, window, cx));
        }
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            let len = i.value().len();
            i.set_selected_range(0..len, cx);
        });
        cx.notify();
    }

    fn files_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.files_search.input {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search in folders"));
        let sub = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                this.files_search.query = input.read(cx).value().to_string();
                this.search_files_soon(cx);
            }
            InputEvent::PressEnter { .. } => this.search_files(cx),
            _ => {}
        });
        self.files_search.input = Some((input.clone(), sub));
        input
    }

    pub(super) fn show_folder_tree(&mut self, cx: &mut Context<Self>) {
        self.files_search.active = false;
        cx.notify();
    }

    /// Search after a pause in typing, unless more typing follows.
    fn search_files_soon(&mut self, cx: &mut Context<Self>) {
        self.files_search.generation += 1;
        let generation = self.files_search.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(TYPING_DELAY_MS)).await;
            this.update(cx, |this, cx| {
                if this.files_search.generation == generation {
                    this.search_files(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Stop the running search's walk through the folders (a folder was
    /// removed, say). Its results so far stay.
    pub(super) fn stop_files_search(&mut self) {
        self.files_search.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Start a new search, cancelling any running one.
    fn search_files(&mut self, cx: &mut Context<Self>) {
        self.stop_files_search();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.files_search.cancel = cancel.clone();
        let s = &mut self.files_search;
        s.generation += 1;
        let generation = s.generation;
        s.results.clear();
        s.collapsed.clear();
        s.error = None;
        s.truncated = false;
        s.matches = 0;
        s.selected = None;
        s.searching = false;
        let matcher = match Matcher::new(&s.query, s.options) {
            None => {
                cx.notify();
                return;
            }
            Some(Err(e)) => {
                s.error = Some(e);
                cx.notify();
                return;
            }
            Some(Ok(m)) => std::sync::Arc::new(m),
        };
        // The folders are walked now, in the background (the sidebar reads
        // only the levels it shows), and the walk stops with the search.
        let roots: Vec<PathBuf> = self.folders.iter().filter(|f| !f.missing).map(|f| f.path.clone()).collect();
        let show_hidden = self.settings.show_hidden_files;
        self.files_search.searching = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let walk_cancel = cancel.clone();
            let files: Vec<PathBuf> = cx
                .background_executor()
                .spawn(async move {
                    roots.iter().flat_map(|r| library::text_files_below(r, show_hidden, &walk_cancel)).collect()
                })
                .await;
            for batch in files.chunks(BATCH) {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // Stop early if a newer search started or the limit is hit.
                let budget = match this.update(cx, |this, _| {
                    let s = &this.files_search;
                    (s.generation == generation && !s.truncated).then(|| MAX_MATCHES.saturating_sub(s.matches))
                }) {
                    Ok(Some(budget)) if budget > 0 => budget,
                    _ => break,
                };
                let batch = batch.to_vec();
                let m = matcher.clone();
                let found: Vec<FileResult> = cx
                    .background_executor()
                    .spawn(async move {
                        let mut left = budget;
                        let mut out = Vec::new();
                        for path in &batch {
                            if left == 0 {
                                break;
                            }
                            if let Some(r) = files_search::search_file(path, &m, left) {
                                left = left.saturating_sub(r.lines.iter().map(|l| l.highlights.len()).sum());
                                out.push(r);
                            }
                        }
                        out
                    })
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        let s = &mut this.files_search;
                        if s.generation != generation {
                            return false;
                        }
                        for r in found {
                            s.matches += r.lines.iter().map(|l| l.highlights.len()).sum::<usize>();
                            s.results.push(r);
                        }
                        if s.matches >= MAX_MATCHES {
                            s.truncated = true;
                        }
                        cx.notify();
                        !s.truncated
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                if this.files_search.generation == generation {
                    this.files_search.searching = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_files_option(&mut self, set: fn(&mut Options), cx: &mut Context<Self>) {
        set(&mut self.files_search.options);
        self.search_files(cx);
    }

    /// Open a result: the file, with the find bar on the same search, at
    /// this match.
    fn open_file_result(&mut self, f: usize, l: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files_search.results.get(f) else { return };
        let Some(line) = file.lines.get(l) else { return };
        let (path, source) = (file.path.clone(), line.source.clone());
        self.files_search.selected = Some((path.clone(), l));
        let (query, options) = (self.files_search.query.clone(), self.files_search.options);
        // Like a sidebar click: the tab already showing it, else this tab, or
        // a new tab if this one has unsaved changes.
        self.open_path(path.clone(), window, cx);
        let doc = self.doc().clone();
        if doc.read(cx).file.as_ref() == Some(&path) {
            doc.update(cx, |d, cx| d.find_at(query, options, source, window, cx));
        }
        cx.notify();
    }

    /// The Search mode of the sidebar.
    pub(super) fn render_files_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, active_bg, highlight) =
            (theme.muted_foreground, theme.secondary_hover, theme.sidebar_accent, theme.selection.opacity(0.6));
        let s = &self.files_search;
        let options = s.options;
        let toggle = |id: &'static str, icon: IconName, tip: &'static str, on: bool, set: fn(&mut Options)| {
            Button::new(id)
                .icon(icon)
                .xsmall()
                .ghost()
                .selected(on)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_files_option(set, cx)))
        };
        let files = s.results.len();
        let (summary, bad) = match (&s.error, s.searching) {
            (Some(e), _) => (e.clone(), true),
            (None, _) if s.query.is_empty() => (String::new(), false),
            (None, true) if files == 0 => ("Searching…".to_string(), false),
            (None, searching) => {
                let mut text = match (s.matches, files) {
                    (0, _) => "No results".to_string(),
                    (1, _) => "1 result in 1 file".to_string(),
                    (m, 1) => format!("{m} results in 1 file"),
                    (m, f) => format!("{m} results in {f} files"),
                };
                if s.truncated {
                    text.push_str(" (stopped at the limit)");
                } else if searching {
                    text.push('…');
                }
                (text, s.matches == 0 && !searching)
            }
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let roots: Vec<PathBuf> = self.folders.iter().map(|f| f.path.clone()).collect();
        let rows = s.rows().len();

        let list = uniform_list(
            "files-search-results",
            rows,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let s = &this.files_search;
                let all = s.rows();
                all[range.clone()]
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        let ix = range.start + i;
                        match *row {
                            Row::File(f) => {
                                let file = &s.results[f];
                                let collapsed = s.collapsed.contains(&file.path);
                                let name =
                                    file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                // Where it is: relative to its sidebar folder.
                                let dir = file.path.parent().map(|p| {
                                    let rel = roots
                                        .iter()
                                        .find_map(|r| p.strip_prefix(r.parent().unwrap_or(r)).ok())
                                        .map(|r| r.display().to_string())
                                        .or_else(|| {
                                            home.as_ref()
                                                .and_then(|h| p.strip_prefix(h).ok())
                                                .map(|r| format!("~/{}", r.display()))
                                        })
                                        .unwrap_or_else(|| p.display().to_string());
                                    links::display_safe(&rel)
                                });
                                let path = file.path.clone();
                                h_flex()
                                    .id(("fs-file", ix))
                                    .h(px(ROW_HEIGHT))
                                    .px_2()
                                    .gap_1()
                                    .rounded_md()
                                    .hover(move |st| st.bg(hover))
                                    .child(
                                        Icon::new(if collapsed {
                                            IconName::ChevronRight
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .size_3()
                                        .text_color(muted),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .flex_none()
                                            .child(links::display_safe(&name)),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().text_xs().text_color(muted).truncate().children(dir),
                                    )
                                    .child(div().text_xs().text_color(muted).child(file.total.to_string()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let c = &mut this.files_search.collapsed;
                                        if !c.remove(&path) {
                                            c.insert(path.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }
                            Row::Line(f, l) => {
                                let file = &s.results[f];
                                let line = &file.lines[l];
                                let selected = s.selected.as_ref().is_some_and(|(p, sl)| *p == file.path && *sl == l);
                                let highlights = line.highlights.iter().map(|r| {
                                    (
                                        r.clone(),
                                        HighlightStyle { background_color: Some(highlight), ..Default::default() },
                                    )
                                });
                                h_flex()
                                    .id(("fs-line", ix))
                                    .h(px(ROW_HEIGHT))
                                    .pl(px(22.))
                                    .pr_2()
                                    .gap_2()
                                    .rounded_md()
                                    .when(selected, |d| d.bg(active_bg))
                                    .hover(move |st| st.bg(hover))
                                    .child(
                                        div()
                                            .w(px(28.))
                                            .flex_none()
                                            .text_xs()
                                            .text_color(muted)
                                            .text_right()
                                            .child(line.line.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .child(StyledText::new(line.snippet.clone()).with_highlights(highlights)),
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| this.open_file_result(f, l, window, cx)),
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
        .px_2();

        let input = self.files_search.input.as_ref().map(|(i, _)| i.clone());
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                v_flex().px_3().pb_2().gap_1().children(input.map(|i| Input::new(&i).small())).child(
                    h_flex()
                        .gap_1()
                        .child(toggle("fs-case", IconName::CaseSensitive, "Match Case", options.match_case, |o| {
                            o.match_case = !o.match_case
                        }))
                        .child(toggle("fs-word", IconName::WholeWord, "Whole Word", options.whole_word, |o| {
                            o.whole_word = !o.whole_word
                        }))
                        .child(toggle("fs-regex", IconName::Regex, "Regular Expression", options.regex, |o| {
                            o.regex = !o.regex
                        }))
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_right()
                                .text_color(if bad { theme.danger } else { muted })
                                .truncate()
                                .child(summary),
                        ),
                ),
            )
            .when(self.folders.is_empty(), |d| {
                d.child(div().p_3().text_sm().text_color(muted).child("Add a folder to search its files."))
            })
            .child(list)
            .into_any_element()
    }
}
