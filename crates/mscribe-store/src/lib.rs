//! Tips for mscribe, through Apple's In-App Purchase (StoreKit).
//!
//! - [`load`] asks the App Store for the tips on offer, with prices in the
//!   user's currency.
//! - [`buy`] shows Apple's payment sheet for one. Apple handles payment;
//!   mscribe learns only how it went.
//! - [`finish_transactions`] completes tips that went through later: ones
//!   that needed a parent's approval, or that mscribe quit in the middle of.
//!
//! macOS talks to the App Store, not mscribe, so its sandbox still has no
//! network access. StoreKit's API is Swift only: swift/Store.swift calls it,
//! and this crate calls that. That takes `unsafe`, kept here so the app
//! keeps `#![forbid(unsafe_code)]`.

#![cfg(target_os = "macos")]
#![deny(unsafe_op_in_unsafe_fn, missing_docs)]

use std::ffi::{CStr, CString, c_char, c_void};

use futures::channel::oneshot;
use serde::Deserialize;

/// A tip on offer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tip {
    /// Its product ID in App Store Connect.
    pub id: String,
    /// Its name there, in the user's language.
    pub name: String,
    /// Its price, in the user's currency: "$4.99".
    pub price: String,
}

/// How leaving a tip went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Paid.
    Thanks,
    /// The user closed Apple's payment sheet.
    Cancelled,
    /// Waiting for someone's approval (Ask to Buy) or the bank's.
    Pending,
    /// The App Store took it, but this Mac couldn't check its receipt: it
    /// may well be paid, so don't suggest trying again.
    Unconfirmed,
    /// It didn't go through, and why.
    Failed(String),
}

#[derive(Deserialize)]
struct Answer {
    outcome: String,
    #[serde(default)]
    tips: Vec<Tip>,
    error: Option<String>,
}

type Reply = extern "C" fn(*mut c_void, *const c_char);

unsafe extern "C" {
    fn mscribe_store_load(ids: *const c_char, context: *mut c_void, reply: Reply);
    fn mscribe_store_buy(id: *const c_char, context: *mut c_void, reply: Reply);
    safe fn mscribe_store_finish_transactions();
}

/// Swift's reply: `context` is the sender `ask` made for this call.
extern "C" fn reply(context: *mut c_void, json: *const c_char) {
    // SAFETY: `context` came from `Box::into_raw` in `ask`, and Swift calls
    // back exactly once per call, so this takes the box back exactly once.
    let sender = unsafe { Box::from_raw(context.cast::<oneshot::Sender<Vec<u8>>>()) };
    // SAFETY: Swift passes a valid, NUL-terminated string that lives until
    // this returns; it's copied here.
    let json = unsafe { CStr::from_ptr(json) }.to_bytes().to_vec();
    // Nobody waiting any more (the window closed) is fine.
    let _ = sender.send(json);
}

async fn ask(argument: String, call: unsafe extern "C" fn(*const c_char, *mut c_void, Reply)) -> Result<Answer, String> {
    let argument = CString::new(argument).map_err(|e| e.to_string())?;
    let (sender, receiver) = oneshot::channel::<Vec<u8>>();
    let context = Box::into_raw(Box::new(sender)).cast::<c_void>();
    // SAFETY: `argument` is a valid C string for the whole call, and Swift
    // copies it before returning. `context` is a live box that `reply` alone
    // takes back; an `oneshot::Sender<Vec<u8>>` may be used on any thread.
    unsafe { call(argument.as_ptr(), context, reply) };
    drop(argument);
    let json = receiver.await.map_err(|_| "the App Store didn't answer".to_string())?;
    parse(&json)
}

fn parse(json: &[u8]) -> Result<Answer, String> {
    serde_json::from_slice(json).map_err(|e| format!("an answer mscribe doesn't understand ({e})"))
}

/// The tips on offer among `ids`, in that order. Ones the App Store doesn't
/// know (not approved yet, say) are left out.
pub async fn load(ids: &[&str]) -> Result<Vec<Tip>, String> {
    in_order(ask(ids.join("\n"), mscribe_store_load).await?, ids)
}

fn in_order(answer: Answer, ids: &[&str]) -> Result<Vec<Tip>, String> {
    if answer.outcome != "loaded" {
        return Err(answer.error.unwrap_or_else(|| "the App Store couldn't be reached".into()));
    }
    let mut tips = answer.tips;
    tips.retain(|t| ids.contains(&t.id.as_str()));
    tips.sort_by_key(|t| ids.iter().position(|id| *id == t.id));
    Ok(tips)
}

/// Leave the tip `id`: Apple's payment sheet asks the user to confirm.
pub async fn buy(id: &str) -> Outcome {
    match ask(id.to_string(), mscribe_store_buy).await {
        Ok(answer) => outcome(answer),
        Err(why) => Outcome::Failed(why),
    }
}

fn outcome(answer: Answer) -> Outcome {
    match answer.outcome.as_str() {
        "thanks" => Outcome::Thanks,
        "cancelled" => Outcome::Cancelled,
        "pending" => Outcome::Pending,
        "unconfirmed" => Outcome::Unconfirmed,
        _ => Outcome::Failed(answer.error.unwrap_or_else(|| "the App Store couldn't complete it".into())),
    }
}

/// From now until mscribe quits, complete tips that go through outside
/// [`buy`]. Call once, at launch.
pub fn finish_transactions() {
    mscribe_store_finish_transactions();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let loaded = r#"{"outcome":"loaded","tips":[{"id":"b","name":"B","price":"$2"},{"id":"a","name":"A","price":"$1"},{"id":"x","name":"X","price":"$9"}]}"#;
        let tips = in_order(parse(loaded.as_bytes()).unwrap(), &["a", "b", "c"]).unwrap();
        assert_eq!(tips.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b"], "ours, in our order");
        let failed = || parse(br#"{"outcome":"failed","tips":[],"error":"offline"}"#).unwrap();
        assert_eq!(in_order(failed(), &["a"]), Err("offline".into()));
        assert_eq!(outcome(failed()), Outcome::Failed("offline".into()));
        for (name, expected) in [
            ("thanks", Outcome::Thanks),
            ("cancelled", Outcome::Cancelled),
            ("pending", Outcome::Pending),
            ("unconfirmed", Outcome::Unconfirmed),
        ] {
            assert_eq!(outcome(parse(format!(r#"{{"outcome":"{name}"}}"#).as_bytes()).unwrap()), expected);
        }
        assert!(parse(b"nonsense").is_err());
    }

    /// Through Swift and back: the App Store knows no such product here, so
    /// it's an empty list or an error, but always an answer.
    #[test]
    #[ignore = "asks the App Store"]
    fn swift_answers() {
        let answer = futures::executor::block_on(load(&["dev.mscribe.mscribe.no-such-tip"]));
        eprintln!("{answer:?}");
        assert!(answer.is_err() || answer == Ok(Vec::new()));
    }
}
