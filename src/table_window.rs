//! A table popped out of the preview into its own window.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::{TableData, TextView, TextViewStyle};
use gpui_kit::*;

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

pub fn open(table: TableData, cx: &mut App) {
    let title = match table.headers.first() {
        Some(h) if !h.is_empty() => format!("Table: {h} …"),
        _ => "Table".to_owned(),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1100.), px(560.)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
        ..Default::default()
    };
    if let Err(err) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| TableWindow { table })) {
        eprintln!("could not open table window: {err:#}");
    }
}
