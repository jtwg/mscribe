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

pub struct TipWindow {
    offer: Offer,
    /// A tip is going through: Apple's payment sheet is up.
    paying: bool,
    /// How the last one went.
    message: Option<SharedString>,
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
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(360.), px(330.)), cx))),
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
        let mut this = Self { offer: Offer::Loading, paying: false, message: None };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.offer = Offer::Loading;
        self.message = None;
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

    /// Leave the tip `id`. One at a time.
    fn leave(&mut self, id: String, cx: &mut Context<Self>) {
        if self.paying {
            return;
        }
        self.paying = true;
        self.message = None;
        cx.spawn(async move |this, cx| {
            let outcome = tips::buy(id).await;
            this.update(cx, |this, cx| {
                this.paying = false;
                this.message = match outcome {
                    Outcome::Thanks => Some("Thank you! Your tip helps keep mscribe going.".into()),
                    Outcome::Cancelled => None,
                    Outcome::Pending => Some("Thank you! Your tip is waiting for approval.".into()),
                    Outcome::Failed(why) => Some(format!("Your tip didn\u{2019}t go through: {why}.").into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for TipWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let offer = match &self.offer {
            Offer::Loading => div().text_sm().text_color(muted).child("Asking the App Store\u{2026}").into_any_element(),
            Offer::Unavailable => v_flex()
                .gap_3()
                .items_center()
                .child(div().text_sm().text_center().child("The App Store can\u{2019}t be reached right now."))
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
                        .disabled(self.paying)
                        .on_click(cx.listener(move |this, _, _, cx| this.leave(id.clone(), cx)))
                }))
                .into_any_element(),
        };
        v_flex()
            .size_full()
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
            .when_some(self.message.clone(), |d, m| d.child(div().text_sm().text_center().child(m)))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{Offer, TipWindow};

    /// With the sample tips: three sizes; each way a tip can go is shown,
    /// and a second click while one goes through does nothing.
    #[cfg(not(feature = "tip-jar"))]
    #[gpui_kit::test]
    fn leaving_a_tip(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, cx| TipWindow::new(cx));
        cx.run_until_parked();
        let ids = view.read_with(cx, |this, _| match &this.offer {
            Offer::Tips(tips) => tips.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            _ => panic!("no tips"),
        });
        assert_eq!(ids.len(), 3);
        for (id, said) in [(&ids[0], Some("Thank you! Your tip helps")), (&ids[1], None), (&ids[2], Some("waiting"))] {
            view.update(cx, |this, cx| {
                this.leave(id.clone(), cx);
                assert!(this.paying);
                this.leave("another".into(), cx);
            });
            cx.run_until_parked();
            view.read_with(cx, |this, _| {
                assert!(!this.paying);
                match said {
                    Some(said) => assert!(this.message.as_ref().unwrap().contains(said), "{:?}", this.message),
                    None => assert_eq!(this.message, None, "cancelling says nothing"),
                }
            });
        }
    }
}
