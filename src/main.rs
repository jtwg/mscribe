//! mscribe: a Markdown reader and editor for macOS.

#![recursion_limit = "512"]

mod app;
mod library;
mod settings;
mod table_window;
mod terminal_theme;
mod theme_store;

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

use app::{
    AddFolder, ImportTheme, MainWindow, Narrower, OpenFile, Quit, Save, ShowEdit, ShowRead, ShowSplit,
    ToggleEditRead, ToggleSidebar, Wider,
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

        cx.set_menus([
            Menu::new("mscribe").items([MenuItem::action("Quit mscribe", Quit)]),
            Menu::new("File").items([
                MenuItem::action("Open…", OpenFile),
                MenuItem::action("Add Folder…", AddFolder),
                MenuItem::separator(),
                MenuItem::action("Save", Save),
                MenuItem::separator(),
                MenuItem::action("Import Terminal Theme…", ImportTheme),
            ]),
            Menu::new("Edit").items([
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", Cut),
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::action("Select All", SelectAll),
            ]),
            Menu::new("View").items([
                MenuItem::action("Edit", ShowEdit),
                MenuItem::action("Split", ShowSplit),
                MenuItem::action("Read", ShowRead),
                MenuItem::action("Toggle Edit / Read", ToggleEditRead),
                MenuItem::separator(),
                MenuItem::action("Wider Reading Width", Wider),
                MenuItem::action("Narrower Reading Width", Narrower),
                MenuItem::separator(),
                MenuItem::action("Show / Hide Folders", ToggleSidebar),
            ]),
        ]);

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
