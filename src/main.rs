//! mscribe: a Markdown reader and editor for macOS.

#![recursion_limit = "512"]

mod app;
mod library;
mod links;
mod settings;
mod table_window;
mod terminal_theme;
mod theme_store;
mod vim;

use gpui_kit::*;

use app::{
    AddFolder, MainWindow, Narrower, OpenFile, Quit, Save, ShowEdit, ShowRead, ShowSplit, ToggleEditRead,
    ToggleSidebar, Wider,
};

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-shift-o", AddFolder, None),
            KeyBinding::new("cmd-o", OpenFile, None),
            KeyBinding::new("cmd-s", Save, None),
            KeyBinding::new("cmd-1", ShowEdit, None),
            KeyBinding::new("cmd-2", ShowSplit, None),
            KeyBinding::new("cmd-3", ShowRead, None),
            KeyBinding::new("cmd-e", ToggleEditRead, None),
            KeyBinding::new("ctrl-cmd-s", ToggleSidebar, None),
            KeyBinding::new("cmd-=", Wider, None),
            KeyBinding::new("cmd--", Narrower, None),
        ]);

        // Menus are built by the main window, from its settings.

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1400.), px(900.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("mscribe".into()), ..Default::default() }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MainWindow::new(window, cx)))
            .expect("failed to open window");
        cx.activate(true);
    });
}
