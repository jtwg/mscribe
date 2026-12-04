//! Installed fonts: which families exist, which are fixed-width, and safe
//! fallbacks.
//!
//! GPUI crashes on the first line it lays out in a family it can't find, so a
//! font name from settings is always checked against the installed families
//! before use; a font that has since been removed falls back to the default.

use std::collections::BTreeSet;

use gpui_kit::{App, SharedString, font, px};

/// GPUI's name for the system font (SF Pro on macOS).
pub const SYSTEM_FONT: &str = ".SystemUIFont";
/// The fixed-width default: GPUI Kit's own, installed on every Mac.
pub const DEFAULT_MONO: &str = "Menlo";

/// The installed font families, from GPUI (which is what can actually load).
pub fn installed_families(cx: &App) -> BTreeSet<String> {
    cx.text_system()
        .all_font_names()
        .into_iter()
        .filter(|n| !n.starts_with('.'))
        .collect()
}

/// Families macOS marks as fixed-width (the monospace trait, as in Font
/// Book's "Fixed Width" collection) whose Latin letters also measure evenly.
/// The measurement weeds out fonts that are fixed-width only for CJK text.
pub fn fixed_width_families(cx: &App) -> BTreeSet<String> {
    use core_text::font_descriptor::{SymbolicTraitAccessors as _, TraitAccessors as _};

    let installed = installed_families(cx);
    let mut flagged = BTreeSet::new();
    if let Some(descriptors) = core_text::font_collection::create_for_all_families().get_descriptors() {
        for d in descriptors.iter() {
            if d.traits().symbolic_traits().is_monospace() {
                flagged.insert(d.family_name());
            }
        }
    }
    flagged
        .into_iter()
        .filter(|name| installed.contains(name) && measures_fixed(name, cx))
        .collect()
}

/// True if "i", "W", "m", "." and "1" all have the same advance width.
fn measures_fixed(family: &str, cx: &App) -> bool {
    let text_system = cx.text_system();
    let id = text_system.resolve_font(&font(SharedString::from(family.to_owned())));
    let widths: Vec<f32> = "iWm.1"
        .chars()
        .filter_map(|c| text_system.advance(id, px(12.), c).ok().map(|s| f32::from(s.width)))
        .collect();
    widths.len() == 5 && widths[0] > 0. && widths.iter().all(|w| (w - widths[0]).abs() < 0.01)
}

/// The family to use for a saved choice: the choice if it's installed,
/// otherwise `fallback`. `None` means "the default".
pub fn resolve(choice: Option<&str>, fallback: &str, installed: &BTreeSet<String>) -> SharedString {
    match choice {
        Some(name) if installed.contains(name) => SharedString::from(name.to_owned()),
        _ => SharedString::from(fallback.to_owned()),
    }
}

/// Heading sizes as multiples of the body text size, by level (1-6).
pub fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 2.0,
        2 => 1.5,
        3 => 1.25,
        4 => 1.0,
        5 => 0.875,
        _ => 0.85,
    }
}

/// The text sizes Bigger and Smaller step through, in points.
const SIZES: &[f32] = &[9., 10., 11., 12., 13., 14., 15., 16., 17., 18., 20., 22., 24., 28., 32., 36., 42., 48.];

/// The next size up (`bigger`) or down from `current`.
pub fn step_size(current: f32, bigger: bool) -> f32 {
    if bigger {
        SIZES.iter().copied().find(|s| *s > current + 0.01).unwrap_or(*SIZES.last().unwrap())
    } else {
        SIZES.iter().rev().copied().find(|s| *s < current - 0.01).unwrap_or(SIZES[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fonts_fall_back() {
        let installed: BTreeSet<String> = ["Menlo", "Georgia"].into_iter().map(String::from).collect();
        assert_eq!(resolve(Some("Georgia"), SYSTEM_FONT, &installed).as_ref(), "Georgia");
        assert_eq!(resolve(Some("Uninstalled Font"), SYSTEM_FONT, &installed).as_ref(), SYSTEM_FONT);
        assert_eq!(resolve(None, DEFAULT_MONO, &installed).as_ref(), DEFAULT_MONO);
    }

    #[test]
    fn size_steps() {
        assert_eq!(step_size(16., true), 17.);
        assert_eq!(step_size(16., false), 15.);
        assert_eq!(step_size(18., true), 20.);
        assert_eq!(step_size(48., true), 48.);
        assert_eq!(step_size(9., false), 9.);
        assert_eq!(step_size(16.5, true), 17., "an odd size steps to the next listed one");
        assert_eq!(step_size(16.5, false), 16.);
    }

    #[test]
    fn heading_ratios() {
        assert_eq!(heading_scale(1), 2.0);
        assert_eq!(heading_scale(4), 1.0);
        assert!(heading_scale(6) < 1.0);
    }
}
