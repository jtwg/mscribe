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

/// The file named on the command line, if any: `mscribe notes.md`.
fn file_argument() -> Result<Option<std::path::PathBuf>, String> {
    let mut args = std::env::args_os().skip(1);
    let Some(arg) = args.next() else { return Ok(None) };
    if arg == "--help" || arg == "-h" {
        return Err("usage: mscribe [FILE.md]".into());
    }
    if arg == "--version" || arg == "-V" {
        return Err(format!("mscribe {}", env!("CARGO_PKG_VERSION")));
    }
    let path = std::path::PathBuf::from(&arg);
    if !path.is_file() {
        return Err(format!("mscribe: {} is not a file", path.display()));
    }
    Ok(Some(std::fs::canonicalize(&path).unwrap_or(path)))
}

fn main() {
    let open = match file_argument() {
        Ok(open) => open,
        Err(message) => {
            println!("{message}");
            std::process::exit(if message.starts_with("mscribe:") { 1 } else { 0 });
        }
    };
    gpui_kit::application().run(move |cx| {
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
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MainWindow::new(open, window, cx)))
            .expect("failed to open window");
        cx.activate(true);
    });
}
