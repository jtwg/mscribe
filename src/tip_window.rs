//! mscribe › Leave a Tip…: a few sizes of tip, paid through the App Store.
//! Tips are optional and unlock nothing. Opened only from the menu; mscribe
//! never asks.

use gpui_kit::base::{Disableable as _, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::tips::{self, Outcome, Tip};

/// The open window, so the menu brings it forward instead of opening
/// another.
struct TipWindowHandle(Option<AnyWindowHandle>);
impl Global for TipWindowHandle {}

/// What the App Store has on offer.
enum Offer {
    Loading,
    Tips(Vec<Tip>),
    Unavailable,
}

/// The tip under way. The app's, not the window's: closing the window and
/// opening it again doesn't offer a second one, or lose how it went.
#[derive(Default)]
struct Payment {
    /// Apple's payment sheet is up.
    paying: bool,
    /// How the last tip went.
    message: Option<SharedString>,
}
impl Global for Payment {}

/// What to say about how a tip went; nothing if it was cancelled.
fn message(outcome: Outcome) -> Option<SharedString> {
    match outcome {
        Outcome::Thanks => Some("Thank you! Your tip helps keep mscribe going.".into()),
        Outcome::Cancelled => None,
        Outcome::Pending => Some("Thank you! Your tip is waiting for approval.".into()),
        Outcome::Unconfirmed => Some(
            "The App Store took your tip, but mscribe couldn\u{2019}t confirm it. Check your purchase history before trying again."
                .into(),
        ),
        // Apple's own messages may end with a full stop.
        Outcome::Failed(why) => {
            Some(format!("Your tip didn\u{2019}t go through: {}.", why.trim_end().trim_end_matches('.')).into())
        }
    }
}

/// The window's size with just the tips in it; it grows to fit a message.
const WIDTH: f32 = 360.;
const HEIGHT: f32 = 290.;
/// The tallest it grows; past that, it scrolls.
const MAX_HEIGHT: f32 = 560.;

pub struct TipWindow {
    offer: Offer,
    scroll: ScrollHandle,
}

impl TipWindow {
    pub fn open(cx: &mut App) {
        if let Some(handle) = cx.try_global::<TipWindowHandle>().and_then(|h| h.0)
            && cx.windows().contains(&handle)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("Leave a Tip".into()), ..Default::default() }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        match gpui_kit::open_window(options, cx, |_, cx| cx.new(Self::new)) {
            Ok((handle, _)) => cx.set_global(TipWindowHandle(Some(handle))),
            Err(err) => eprintln!("mscribe: could not open Leave a Tip: {err:#}"),
        }
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.default_global::<Payment>();
        cx.observe_global::<Payment>(|_, cx| cx.notify()).detach();
        // How it went has been seen, unless it's still under way.
        cx.on_release(|_, cx| {
            let payment = cx.default_global::<Payment>();
            if !payment.paying {
                payment.message = None;
            }
        })
        .detach();
        let mut this = Self { offer: Offer::Loading, scroll: ScrollHandle::new() };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.offer = Offer::Loading;
        cx.spawn(async move |this, cx| {
            let loaded = tips::load().await;
            this.update(cx, |this, cx| {
                this.offer = match loaded {
                    Ok(tips) if !tips.is_empty() => Offer::Tips(tips),
                    Ok(_) => Offer::Unavailable,
                    Err(why) => {
                        eprintln!("mscribe: tips: {why}");
                        Offer::Unavailable
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Grow the window by whatever didn't fit when it was last drawn. It
    /// doesn't shrink again, so the buttons and window stay put.
    fn grow_to_fit(&mut self, window: &mut Window) {
        let hidden = self.scroll.max_offset().y;
        let size = window.viewport_size();
        let height = (size.height + hidden).min(px(MAX_HEIGHT));
        if hidden > px(0.5) && height > size.height {
            window.resize(gpui_kit::size(size.width, height));
        }
    }

    /// Leave the tip `id`. One at a time.
    fn leave(&mut self, id: String, cx: &mut Context<Self>) {
        let payment = cx.default_global::<Payment>();
        if payment.paying {
            return;
        }
        *payment = Payment { paying: true, message: None };
        // Runs on if the window closes.
        let app: &mut App = cx;
        app.spawn(async move |cx| {
            let message = message(tips::buy(id).await);
            cx.update(|cx| cx.set_global(Payment { paying: false, message }));
        })
        .detach();
    }
}

impl Render for TipWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Once this has been laid out.
        cx.on_next_frame(window, |this, window, _| this.grow_to_fit(window));
        let muted = cx.theme().muted_foreground;
        let Payment { paying, message } = cx.global::<Payment>();
        let (paying, message) = (*paying, message.clone());
        let offer = match &self.offer {
            Offer::Loading => div().text_sm().text_color(muted).child("Asking the App Store\u{2026}").into_any_element(),
            Offer::Unavailable => v_flex()
                .gap_3()
                .items_center()
                .child(div().text_sm().text_center().child("Tips aren\u{2019}t available right now."))
                .child(Button::new("tips-again").label("Try Again").on_click(cx.listener(|this, _, _, cx| this.load(cx))))
                .into_any_element(),
            Offer::Tips(tips) => v_flex()
                .w_full()
                .gap_2()
                .children(tips.iter().map(|tip| {
                    let id = tip.id.clone();
                    Button::new(SharedString::from(tip.id.clone()))
                        .label(tip.price.clone())
                        // The name is for VoiceOver.
                        .accessibility_label(format!("{}, {}", tip.name, tip.price))
                        .w_full()
                        .disabled(paying)
                        .on_click(cx.listener(move |this, _, _, cx| this.leave(id.clone(), cx)))
                }))
                .into_any_element(),
        };
        v_flex()
            .id("tips")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p_6()
            .gap_4()
            .items_center()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Enjoying mscribe?"))
            .child(div().text_sm().text_center().child(
                "mscribe is free. If you find it useful, a tip helps pay for its development. Tips are optional and don\u{2019}t unlock anything.",
            ))
            .child(offer)
            .when_some(message, |d, m| d.child(div().text_sm().text_center().child(m)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Outcome, message};

    #[test]
    fn messages() {
        let failed = |why: &str| message(Outcome::Failed(why.into())).unwrap().to_string();
        assert_eq!(failed("Unable to connect."), "Your tip didn\u{2019}t go through: Unable to connect.");
        assert_eq!(failed("offline"), "Your tip didn\u{2019}t go through: offline.");
        assert_eq!(message(Outcome::Cancelled), None, "cancelling says nothing");
        // It may be paid: never "didn't go through".
        let unconfirmed = message(Outcome::Unconfirmed).unwrap();
        assert!(unconfirmed.contains("took your tip") && unconfirmed.contains("before trying again"));
    }

    /// With the sample tips: three sizes; each way a tip can go is shown,
    /// and a second click while one goes through does nothing, even in a
    /// window opened again.
    #[cfg(not(feature = "tip-jar"))]
    #[gpui_kit::test]
    fn leaving_a_tip(cx: &mut gpui_kit::TestAppContext) {
        use super::{Offer, Payment, TipWindow};
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, cx| TipWindow::new(cx));
        cx.run_until_parked();
        let ids = view.read_with(cx, |this, _| match &this.offer {
            Offer::Tips(tips) => tips.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            _ => panic!("no tips"),
        });
        assert_eq!(ids.len(), 3);
        for (id, said) in [(&ids[0], "Thank you! Your tip helps"), (&ids[1], "took your tip"), (&ids[2], "waiting")] {
            view.update(cx, |this, cx| {
                this.leave(id.clone(), cx);
                assert!(cx.global::<Payment>().paying);
            });
            // Another window, as after closing this one: still under way.
            // ("another" would say it failed.)
            cx.update(|_, cx| {
                use gpui_kit::AppContext as _;
                let again = cx.new(TipWindow::new);
                again.update(cx, |this, cx| this.leave("another".into(), cx));
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let payment = cx.global::<Payment>();
                assert!(!payment.paying);
                assert!(payment.message.as_ref().unwrap().contains(said), "{:?}", payment.message);
            });
        }
    }

    /// The window grows for a message that doesn't fit, up to a limit.
    #[cfg(not(feature = "tip-jar"))]
    #[gpui_kit::test]
    fn the_window_grows_for_a_message(cx: &mut gpui_kit::TestAppContext) {
        use super::{HEIGHT, MAX_HEIGHT, Payment, TipWindow, WIDTH};
        use gpui_kit::{px, size};
        cx.update(gpui_kit::init);
        let (_view, cx) = cx.add_window_view(|_, cx| TipWindow::new(cx));
        cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
        cx.run_until_parked();
        let long = |words: usize| Some("word ".repeat(words).into());
        for (message, tallest) in [(long(60), false), (long(2000), true)] {
            cx.update(|_, cx| cx.set_global(Payment { paying: false, message }));
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
            let height = cx.update(|window, _| window.bounds().size.height);
            assert!(height > px(HEIGHT), "{height:?}");
            assert_eq!(height == px(MAX_HEIGHT), tallest, "{height:?}");
            cx.simulate_resize(size(px(WIDTH), height));
        }
    }
}
