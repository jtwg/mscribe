//! The menu bar and app-wide commands, laid out per Apple's Human Interface
//! Guidelines: mscribe, File, Edit, Format, View, Window, Help.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

use super::files_panel::FindInFiles;
use super::find::{Find, FindAndReplace, FindNext, FindPrevious, UseSelectionForFind};
use super::review::CompareWithSaved;
use super::tabs::{
    CloseTab, FocusLeftSide, FocusRightSide, GoBack, GoForward, MoveTabToNewWindow, NewTab, ShowNextTab, ShowPreviousTab,
    SplitRight,
};
use super::windows::NewWindow;
use super::*;
use crate::settings::{Layout, ReadingWidth, Settings};

actions!(
    mscribe,
    [
        About,
        LeaveTip,
        ShowSettings,
        HideApp,
        HideOthers,
        ShowAllApps,
        CloseWindow,
        Minimize,
        Zoom,
        BringAllToFront,
        ToggleFullScreen,
        Bigger,
        Smaller,
        ActualSize,
        ShowHelp,
        ContactSupport,
        ReportIssue,
        DuplicateDocument,
        RenameDocument,
        MoveDocument,
        ShowDocumentInFinder,
    ]
);

/// Key bindings. Standard macOS shortcuts keep their standard meanings.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", ShowSettings, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-o", OpenFile, None),
        KeyBinding::new("cmd-shift-o", AddFolder, None),
        KeyBinding::new("cmd-s", Save, None),
        // With tabs, ⌘W closes the tab (the window with its last tab) and
        // ⇧⌘W the window, as in Safari and Finder.
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-w", CloseWindow, None),
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-\\", SplitRight, None),
        // Between the sides of a split window.
        KeyBinding::new("alt-cmd-left", FocusLeftSide, None),
        KeyBinding::new("alt-cmd-right", FocusRightSide, None),
        // Back and Forward, as in Xcode; ⌘[ and ⌘] too, as in Safari, except
        // in the editor, where they outdent and indent.
        KeyBinding::new("ctrl-cmd-left", GoBack, None),
        KeyBinding::new("ctrl-cmd-right", GoForward, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-shift-]", ShowNextTab, None),
        KeyBinding::new("cmd-shift-[", ShowPreviousTab, None),
        KeyBinding::new("ctrl-tab", ShowNextTab, None),
        KeyBinding::new("ctrl-shift-tab", ShowPreviousTab, None),
        KeyBinding::new("cmd-=", Bigger, None),
        KeyBinding::new("cmd-+", Bigger, None),
        KeyBinding::new("cmd--", Smaller, None),
        KeyBinding::new("cmd-0", ActualSize, None),
        KeyBinding::new("cmd-1", ShowEdit, None),
        KeyBinding::new("cmd-2", ShowSplit, None),
        KeyBinding::new("cmd-3", ShowRead, None),
        // The same, for Macs that switch Spaces with ⌘-number.
        KeyBinding::new("alt-cmd-1", ShowEdit, None),
        KeyBinding::new("alt-cmd-2", ShowSplit, None),
        KeyBinding::new("alt-cmd-3", ShowRead, None),
        KeyBinding::new("ctrl-cmd-s", ToggleSidebar, None),
        KeyBinding::new("shift-cmd-.", ToggleHiddenFiles, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-f", Find, None),
        // Inside the editor too, instead of GPUI Kit's own search bar.
        KeyBinding::new("cmd-f", Find, Some("Input")),
        KeyBinding::new("cmd-shift-f", FindInFiles, None),
        // Instead of GPUI Kit's replace bar (Find and Replace is ⌥⌘F).
        KeyBinding::new("cmd-shift-f", FindInFiles, Some("Input")),
        KeyBinding::new("alt-cmd-f", FindAndReplace, None),
        KeyBinding::new("cmd-g", FindNext, None),
        KeyBinding::new("cmd-shift-g", FindPrevious, None),
        KeyBinding::new("cmd-e", UseSelectionForFind, None),
    ]
}

/// The menu bar, reflecting the current settings.
pub fn build_menus(settings: &Settings) -> Vec<Menu> {
    let check = |name: &str, action: Box<dyn Action>, on: bool| MenuItem::Action {
        name: name.to_string().into(),
        action,
        os_action: None,
        checked: on,
        disabled: false,
    };
    let layout = settings.layout;
    let width_item = |name: &str, action: Box<dyn Action>, on: bool| MenuItem::Action {
        name: name.to_string().into(),
        action,
        os_action: None,
        checked: on,
        disabled: layout == Layout::Edit,
    };
    let width = settings.width;
    // Only where tips can be taken: the Mac App Store version.
    let tip = crate::tips::ENABLED.then(|| MenuItem::action("Leave a Tip\u{2026}", LeaveTip));
    vec![
        Menu::new("mscribe").items([MenuItem::action("About mscribe", About)].into_iter().chain(tip).chain([
            MenuItem::separator(),
            MenuItem::action("Settings…", ShowSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide mscribe", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit mscribe", Quit),
        ])),
        Menu::new("File").items([
            MenuItem::action("New Tab", NewTab),
            MenuItem::action("New Window", NewWindow),
            MenuItem::action("Open…", OpenFile),
            MenuItem::action("Open Folder…", AddFolder),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Close Window", CloseWindow),
            MenuItem::action("Save", Save),
            MenuItem::action("Duplicate", DuplicateDocument),
            MenuItem::action("Rename…", RenameDocument),
            MenuItem::action("Move To…", MoveDocument),
            MenuItem::action("Compare with Saved…", CompareWithSaved),
            MenuItem::separator(),
            MenuItem::action("Show in Finder", ShowDocumentInFinder),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Find").items([
                MenuItem::action("Find…", Find),
                MenuItem::action("Find and Replace…", FindAndReplace),
                MenuItem::action("Find Next", FindNext),
                MenuItem::action("Find Previous", FindPrevious),
                MenuItem::separator(),
                MenuItem::action("Find in Files…", FindInFiles),
                MenuItem::separator(),
                MenuItem::action("Use Selection for Find", UseSelectionForFind),
            ])),
        ]),
        Menu::new("Format").items([MenuItem::submenu(Menu::new("Font").items([
            MenuItem::action("Bigger", Bigger),
            MenuItem::action("Smaller", Smaller),
            MenuItem::separator(),
            MenuItem::action("Actual Size", ActualSize),
        ]))]),
        Menu::new("View").items([
            check("Edit", Box::new(ShowEdit), layout == Layout::Edit),
            check("Split", Box::new(ShowSplit), layout == Layout::Split),
            check("Read", Box::new(ShowRead), layout == Layout::Read),
            MenuItem::separator(),
            check("Sync Scrolling", Box::new(ToggleSyncScrolling), settings.sync_scrolling),
            MenuItem::separator(),
            // Two documents side by side, or back to one.
            MenuItem::action("Split Right / Join", SplitRight),
            MenuItem::separator(),
            // Reading width applies where the preview shows; in Edit the
            // items stay listed but disabled, per the HIG.
            MenuItem::submenu(Menu::new("Reading Width").items([
                width_item("Readable", Box::new(WidthReadable), width == ReadingWidth::Readable),
                width_item("Wide", Box::new(WidthWide), width == ReadingWidth::Wide),
                width_item("Full", Box::new(WidthFull), width == ReadingWidth::Full),
            ])),
            MenuItem::separator(),
            // Show/hide items name what they will do, per the HIG.
            MenuItem::action(if settings.sidebar_visible { "Hide Sidebar" } else { "Show Sidebar" }, ToggleSidebar),
            MenuItem::action(
                if settings.show_hidden_files { "Hide Hidden Files" } else { "Show Hidden Files" },
                ToggleHiddenFiles,
            ),
            MenuItem::separator(),
            MenuItem::action("Toggle Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Go").items([MenuItem::action("Back", GoBack), MenuItem::action("Forward", GoForward)]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Show Previous Tab", ShowPreviousTab),
            MenuItem::action("Show Next Tab", ShowNextTab),
            MenuItem::action("Move Tab to New Window", MoveTabToNewWindow),
            MenuItem::separator(),
            MenuItem::action("Focus Left Side", FocusLeftSide),
            MenuItem::action("Focus Right Side", FocusRightSide),
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
        Menu::new("Help").items([
            MenuItem::action("mscribe Help", ShowHelp),
            MenuItem::separator(),
            MenuItem::action("Contact Support…", ContactSupport),
            MenuItem::action("Report an Issue on GitHub…", ReportIssue),
        ]),
    ]
}

const REPO: &str = "https://github.com/jtwg/mscribe";
const SUPPORT: &str = "https://mscribe.dev/support.html";

/// Help → mscribe Help: the first help page, in a new tab of the window in
/// front (or a new window), in Read view. Without the help pages (a build
/// that left them out), the README online.
fn show_help(cx: &mut App) {
    let Some(index) = crate::help::index() else {
        cx.open_url(&format!("{REPO}#readme"));
        return;
    };
    let (handle, view) = match super::windows::front(cx) {
        Some(front) => front,
        None => match super::windows::open_window(None, false, cx) {
            Some(new) => new,
            None => return,
        },
    };
    // Once the window isn't busy (the menu or key that asked may still be
    // being handled in it).
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.open_in_new_tab(index, window, cx);
                this.doc().clone().update(cx, |d, cx| d.set_layout(Layout::Read, cx));
            })
        });
    });
}

/// App-wide commands, which work even with no mscribe window open, and the
/// window commands for whichever window is in front (pop-out tables
/// included). The main window handles Close itself, to ask about unsaved
/// changes.
pub fn register_app_actions(cx: &mut App) {
    cx.on_action(|_: &HideApp, cx| cx.hide());
    // ⌘Z that nothing in the window took (nothing has the focus, as after
    // the sidebar's right-click menu): put back what Move to Trash moved in
    // the document window in front.
    cx.on_action(|_: &Undo, cx| {
        let Some((handle, view)) = super::windows::front(cx) else { return };
        // Not from another window in front (Settings, a pop-out table).
        if cx.active_window().is_some_and(|active| active != handle) {
            return;
        }
        let _ = view.update(cx, |this, cx| this.undo_trash(cx));
    });
    cx.on_action(|_: &NewWindow, cx| {
        super::windows::open_window(None, false, cx);
    });
    // With no document window to handle it (all closed), Quit still works.
    cx.on_action(|_: &Quit, cx| super::windows::quit_all(cx));
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.on_action(|_: &BringAllToFront, cx| cx.activate(true));
    cx.on_action(|_: &ShowHelp, cx| show_help(cx));
    cx.on_action(|_: &ContactSupport, cx| cx.open_url(SUPPORT));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(&format!("{REPO}/issues")));
    cx.on_action(|_: &About, cx| {
        crate::about_window::AboutWindow::open(cx);
    });
    cx.on_action(|_: &LeaveTip, cx| crate::tip_window::TipWindow::open(cx));
    cx.on_action(|_: &Minimize, cx| with_front_window(cx, |window, _| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_front_window(cx, |window, _| window.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| with_front_window(cx, |window, _| window.toggle_fullscreen()));
    cx.on_action(|_: &CloseWindow, cx| with_front_window(cx, |window, _| window.remove_window()));
    // Settings and pop-out tables have no tabs: ⌘W closes them.
    cx.on_action(|_: &CloseTab, cx| with_front_window(cx, |window, _| window.remove_window()));
}

/// Run `f` on the frontmost mscribe window, if there is one.
fn with_front_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    let Some(handle) = cx.active_window().or_else(|| cx.windows().into_iter().next()) else { return };
    let _ = handle.update(cx, |_, window, cx| f(window, cx));
}
