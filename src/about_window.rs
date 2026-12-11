//! mscribe › About mscribe: the icon, the wordmark, the version and the
//! copyright, on the sunset gradient of mscribe.dev's header.

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::*;

const ICON: &[u8] = include_bytes!("../assets/icon/mscribe.png");
/// Young Serif, the wordmark's face on mscribe.dev and in the icon (SIL Open
/// Font License: assets/fonts/OFL.txt, also in the app bundle).
const WORDMARK_FONT: &[u8] = include_bytes!("../assets/fonts/YoungSerif-Regular.ttf");
const WORDMARK_FAMILY: &str = "Young Serif";

/// The site's colours: hot pink lower left to orange upper right, and the
/// icon's pale pink for text on it.
const PINK: u32 = 0xfa008c;
const ORANGE: u32 = 0xff9500;
const ON_BAND: u32 = 0xfce2ea;

/// The open About window, so the menu brings it forward instead of opening
/// another.
struct AboutWindowHandle(Option<AnyWindowHandle>);
impl Global for AboutWindowHandle {}

/// Whether the wordmark's font loaded. GPUI fails on a family it can't find,
/// so the wordmark falls back to the system font if it didn't.
struct WordmarkFont(bool);
impl Global for WordmarkFont {}

pub struct AboutWindow {
    icon: Arc<Image>,
    wordmark_family: SharedString,
}

impl AboutWindow {
    pub fn open(cx: &mut App) {
        if let Some(handle) = cx.try_global::<AboutWindowHandle>().and_then(|h| h.0)
            && cx.windows().contains(&handle)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        if !cx.has_global::<WordmarkFont>() {
            let loaded = cx.text_system().add_fonts(vec![Cow::Borrowed(WORDMARK_FONT)]).is_ok()
                && cx.text_system().all_font_names().iter().any(|n| n == WORDMARK_FAMILY);
            cx.set_global(WordmarkFont(loaded));
        }
        let wordmark_family: SharedString =
            if cx.global::<WordmarkFont>().0 { WORDMARK_FAMILY } else { crate::fonts::SYSTEM_FONT }.into();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(320.), px(360.)), cx))),
            // The gradient runs under the title bar, as in the site's header.
            titlebar: Some(TitlebarOptions {
                title: Some("About mscribe".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|_| Self { icon: Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec())), wordmark_family })
        });
        match opened {
            Ok((handle, _)) => cx.set_global(AboutWindowHandle(Some(handle))),
            Err(err) => eprintln!("mscribe: could not open About mscribe: {err:#}"),
        }
    }
}

impl Render for AboutWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            // CSS's 55deg: 0 is up, clockwise.
            .bg(linear_gradient(55., linear_color_stop(rgb(PINK), 0.), linear_color_stop(rgb(ORANGE), 1.)))
            .text_color(rgb(ON_BAND))
            .child(img(self.icon.clone()).size(px(128.)))
            .child(
                div()
                    .mt_3()
                    .font_family(self.wordmark_family.clone())
                    .text_size(px(44.))
                    .line_height(px(52.))
                    .child("mscribe_"),
            )
            .child(div().mt_2().text_sm().child(format!("Version {}", env!("CARGO_PKG_VERSION"))))
            .child(div().text_sm().child("Copyright 2026 Joshua Sibelman"))
    }
}
