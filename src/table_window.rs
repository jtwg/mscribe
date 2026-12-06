//! A table popped out of the preview into its own window.
//!
//! Its links and images follow the same rules as the preview's: the window
//! is given the document's link handling, and can't be opened without it
//! (security review #24). A click is followed by the document it came from,
//! in that document's window, with the same checks and prompts.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::{TableData, TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

use crate::links;

/// Where an image may load from: its source, or a path that shows nothing.
pub type ImageRule = Arc<dyn Fn(&SharedUri) -> ImageSource + Send + Sync>;
/// Follow a link as the document does.
pub type LinkRule = Arc<dyn Fn(&str, &mut App) + Send + Sync>;

/// How the document handles links and images, lent to its table windows.
#[derive(Clone)]
pub struct TableLinks {
    /// Follow a link as the document does.
    pub follow: LinkRule,
    /// A link's tooltip text.
    pub describe: Arc<dyn Fn(&str) -> String + Send + Sync>,
    /// Where an image may load from (only the document's and sidebar folders).
    pub image: ImageRule,
}

struct TableWindow {
    table: TableData,
    links: TableLinks,
}

impl Render for TableWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let (follow, describe, image) =
            (self.links.follow.clone(), self.links.describe.clone(), self.links.image.clone());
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
                    .selectable(true)
                    .on_link_click(move |href, _, _, cx| follow(href, cx))
                    .link_tooltip(move |href, window, cx| Tooltip::new(describe(href)).build(window, cx))
                    .image_source(move |uri| image(uri)),
            )
    }
}

/// The window title: the first column's heading, made safe to display.
fn title(table: &TableData) -> String {
    match table.headers.first() {
        Some(h) if !h.trim().is_empty() => format!("Table: {} …", links::display_safe(h)),
        _ => "Table".to_owned(),
    }
}

pub fn open(table: TableData, links: TableLinks, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1100.), px(560.)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(title(&table).into()), ..Default::default() }),
        ..Default::default()
    };
    if let Err(err) = gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| TableWindow { table, links })) {
        eprintln!("could not open table window: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::title;
    use gpui_kit::component::text::TableData;

    fn table(headers: &[&str]) -> TableData {
        TableData { headers: headers.iter().map(|h| h.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn the_title_names_the_first_column_safely() {
        assert_eq!(title(&table(&["Crop", "Jan"])), "Table: Crop …");
        assert_eq!(title(&table(&["Pay\u{202E}moc.evil"])), "Table: Pay<U+202E>moc.evil …");
        assert_eq!(title(&table(&["  "])), "Table");
        assert_eq!(title(&table(&[])), "Table");
    }
}
