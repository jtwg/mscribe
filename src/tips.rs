//! The tip jar's store: Apple's In-App Purchase in the Mac App Store
//! version (the `tip-jar` feature), sample tips in debug builds, so the
//! window can be seen and tested, and nothing in a build from source.

/// The tips in App Store Connect, smallest first. Never change one: Apple
/// doesn't let a product ID be edited or used again.
#[cfg(any(feature = "tip-jar", debug_assertions))]
const TIPS: [&str; 3] = ["mscribe_small", "mscribe_medium", "mscribe_large"];

/// Whether this build can take tips: Leave a Tip… is in the menu.
pub const ENABLED: bool = cfg!(any(feature = "tip-jar", debug_assertions));

#[cfg(feature = "tip-jar")]
pub use mscribe_store::{Outcome, Tip, finish_transactions};

#[cfg(feature = "tip-jar")]
pub async fn load() -> Result<Vec<Tip>, String> {
    mscribe_store::load(&TIPS).await
}

#[cfg(feature = "tip-jar")]
pub async fn buy(id: String) -> Outcome {
    mscribe_store::buy(&id).await
}

#[cfg(not(feature = "tip-jar"))]
pub use sample::*;

/// No App Store: the same functions, with made-up tips in debug builds.
#[cfg(not(feature = "tip-jar"))]
mod sample {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Tip {
        pub id: String,
        pub name: String,
        pub price: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub enum Outcome {
        Thanks,
        #[allow(dead_code)]
        Cancelled,
        Pending,
        Unconfirmed,
        Failed(String),
    }

    pub fn finish_transactions() {}

    #[cfg(not(debug_assertions))]
    pub async fn load() -> Result<Vec<Tip>, String> {
        Err("this version of mscribe has no tip jar".into())
    }

    #[cfg(debug_assertions)]
    pub async fn load() -> Result<Vec<Tip>, String> {
        let sample = [("Small Tip", "$1.99"), ("Medium Tip", "$4.99"), ("Large Tip", "$9.99")];
        let tips = super::TIPS.iter().zip(sample);
        Ok(tips.map(|(id, (name, price))| Tip { id: id.to_string(), name: name.into(), price: price.into() }).collect())
    }

    /// Each sample tip goes a different way; the middle one has the longest
    /// message.
    pub async fn buy(id: String) -> Outcome {
        match id.as_str() {
            "mscribe_small" => Outcome::Thanks,
            "mscribe_medium" => Outcome::Unconfirmed,
            "mscribe_large" => Outcome::Pending,
            _ => Outcome::Failed("there's no such tip".into()),
        }
    }
}
