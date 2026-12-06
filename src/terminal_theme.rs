//! Import macOS Terminal `.terminal` profiles as mscribe color themes.
//!
//! A `.terminal` file is an XML property list. Each color is an `NSColor`
//! archived with `NSKeyedArchiver`, stored as binary-plist bytes. The color
//! itself sits in the archive's `$objects` array as a dictionary holding
//! `NSRGB` ("r g b" as ASCII floats) or `NSWhite` (one gray value).
//!
//! Terminal themes only define a background, text, cursor, selection and the
//! 16 ANSI colors. They say nothing about headings or links, so
//! [`MarkdownPalette`] picks those roles from the ANSI colors, skipping any
//! too close to the background to read.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow};

/// An RGB color, 0-255 per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    /// WCAG relative luminance.
    fn luminance(self) -> f64 {
        let lin = |c: u8| {
            let c = c as f64 / 255.0;
            if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }

    /// WCAG contrast ratio between two colors, 1.0 to 21.0.
    pub fn contrast(self, other: Rgb) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Blend toward `other` by `t` (0 = self, 1 = other).
    pub fn mix(self, other: Rgb, t: f64) -> Rgb {
        let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round().clamp(0.0, 255.0) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < 0.18
    }
}

/// The raw colors found in a `.terminal` file, keyed by their plist name
/// without the `Color` suffix, e.g. `Background`, `ANSIBrightBlue`.
#[derive(Clone, Debug)]
pub struct TerminalTheme {
    pub name: String,
    pub colors: HashMap<String, Rgb>,
}

impl TerminalTheme {
    pub fn load(path: &Path) -> Result<Self> {
        let value = plist::Value::from_file(path).with_context(|| format!("reading {}", path.display()))?;
        let dict = value.as_dictionary().ok_or_else(|| anyhow!("not a plist dictionary"))?;
        let name = dict
            .get("name")
            .and_then(|v| v.as_string())
            .map(str::to_owned)
            .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "Untitled".into());

        let mut colors = HashMap::new();
        for (key, value) in dict {
            let Some(role) = key.strip_suffix("Color") else { continue };
            let Some(bytes) = value.as_data() else { continue };
            if let Some(rgb) = decode_archived_color(bytes) {
                colors.insert(role.to_owned(), rgb);
            }
        }
        if !colors.contains_key("Background") {
            return Err(anyhow!("{} has no background color", path.display()));
        }
        Ok(Self { name, colors })
    }

    /// Every `.terminal` file in `dir` that loads, sorted by name.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load_dir(dir: &Path) -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut themes: Vec<Self> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "terminal"))
            .filter_map(|p| match Self::load(&p) {
                Ok(t) => Some(t),
                Err(err) => {
                    eprintln!("skipping theme: {err:#}");
                    None
                }
            })
            .collect();
        themes.sort_by_key(|t| t.name.to_lowercase());
        themes
    }

    fn get(&self, role: &str) -> Option<Rgb> {
        self.colors.get(role).copied()
    }
}

/// Decode one `NSKeyedArchiver`-archived `NSColor`.
fn decode_archived_color(bytes: &[u8]) -> Option<Rgb> {
    let archive = plist::Value::from_reader(Cursor::new(bytes)).ok()?;
    let objects = archive.as_dictionary()?.get("$objects")?.as_array()?;
    let color = objects
        .iter()
        .filter_map(|o| o.as_dictionary())
        .find(|d| d.contains_key("NSRGB") || d.contains_key("NSWhite"))?;
    let parse = |v: &plist::Value| -> Option<Vec<f64>> {
        let raw = v.as_data()?;
        let text = std::str::from_utf8(raw).ok()?.trim_end_matches('\0');
        text.split_whitespace().map(|n| n.parse().ok()).collect()
    };
    let to_u8 = |f: f64| (f.clamp(0.0, 1.0) * 255.0).round() as u8;
    if let Some(rgb) = color.get("NSRGB").and_then(parse) {
        if rgb.len() >= 3 {
            return Some(Rgb(to_u8(rgb[0]), to_u8(rgb[1]), to_u8(rgb[2])));
        }
    }
    let white = color.get("NSWhite").and_then(parse)?;
    let w = to_u8(*white.first()?);
    Some(Rgb(w, w, w))
}

/// The theme's selection colour: its text colour at 30% over its page.
/// Selections in mscribe are drawn inverted (see `selection_fill` in the
/// patched gpui-base), so this shows only where a selection isn't, such as
/// a password field.
pub fn selection_tint(page: Rgb, text: Rgb) -> Rgb {
    page.mix(text, 0.30)
}

/// Colors for each Markdown role, derived from a Terminal theme.
#[derive(Clone, Debug)]
pub struct MarkdownPalette {
    pub name: String,
    pub background: Rgb,
    pub text: Rgb,
    /// The theme's own text contrast, before any brightening.
    pub original_text_contrast: f64,
    pub text_brightened: bool,
    pub heading: Rgb,
    pub link: Rgb,
    pub code: Rgb,
    pub emphasis: Rgb,
    pub marker: Rgb,
    pub list_marker: Rgb,
    /// Types and classes in code.
    pub code_type: Rgb,
    pub muted: Rgb,
    pub selection: Rgb,
    pub cursor: Rgb,
}

impl MarkdownPalette {
    /// Derive a palette. With `raise_contrast`, text below 4.5:1 against the
    /// background is blended toward white (or black) until it reaches 7:1.
    pub fn from_terminal(t: &TerminalTheme, raise_contrast: bool) -> Self {
        let bg = t.get("Background").expect("checked on load");
        let fallback_text = if bg.is_dark() { Rgb(0xE0, 0xE0, 0xE0) } else { Rgb(0x20, 0x20, 0x20) };
        let mut text =
            t.get("Text").or_else(|| t.get("ANSIWhite")).or_else(|| t.get("ANSIBrightWhite")).unwrap_or(fallback_text);
        let original_text_contrast = text.contrast(bg);
        let mut text_brightened = false;
        if raise_contrast && original_text_contrast < 4.5 {
            let target = if bg.is_dark() { Rgb(255, 255, 255) } else { Rgb(0, 0, 0) };
            let mut k = 0.0;
            while k < 1.0 && text.mix(target, k).contrast(bg) < 7.0 {
                k += 0.05;
            }
            text = text.mix(target, k.min(1.0));
            text_brightened = true;
        }

        // First candidate that is readable against the background.
        let pick = |roles: &[&str]| -> Rgb {
            roles.iter().filter_map(|r| t.get(r)).find(|c| c.contrast(bg) >= 3.0).unwrap_or(text)
        };

        let muted = t.get("ANSIBrightBlack").filter(|c| c.contrast(bg) >= 3.5).unwrap_or_else(|| text.mix(bg, 0.4));

        Self {
            name: t.name.clone(),
            background: bg,
            text,
            original_text_contrast,
            text_brightened,
            heading: pick(&["ANSIBrightBlue", "ANSIBlue", "ANSIBrightCyan", "ANSICyan"]),
            link: pick(&["ANSIBlue", "ANSIBrightBlue", "ANSICyan", "ANSIBrightCyan"]),
            code: pick(&["ANSIGreen", "ANSIBrightGreen", "ANSICyan"]),
            emphasis: pick(&["ANSIMagenta", "ANSIBrightMagenta", "ANSIRed"]),
            marker: pick(&["ANSIYellow", "ANSIBrightYellow"]),
            list_marker: pick(&["ANSIRed", "ANSIBrightRed", "ANSIMagenta"]),
            code_type: pick(&["ANSICyan", "ANSIBrightCyan", "ANSIBlue"]),
            muted,
            // Not the theme's own selection colour, which can be too faint to
            // see (SynthWave's is): every theme's is its text colour at 30%
            // over its page, always visible, with its text readable on it.
            selection: selection_tint(bg, text),
            cursor: t.get("Cursor").unwrap_or(text),
        }
    }

    /// mscribe's own Light ("paper") or Dark theme. Calm colors for long
    /// reading: no pure white or black, body text around 11 to 13:1 rather
    /// than the 20:1 of black on white, and quiet accents that all stay
    /// above 4.5:1.
    pub fn builtin(dark: bool) -> Self {
        let rgb = |hex: u32| Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
        let (name, background, text, heading, link, code, emphasis, marker, list_marker, code_type, muted) = if dark {
            (
                "mscribe Dark",
                0x221F1C, // a warm charcoal gray, not black
                0xDAD3C7,
                0xEEE8DD,
                0x7FA7CF, // soft blue
                0xD0A070, // amber
                0xB9A3D6, // lavender
                0xC9B26B,
                0xD08A8A,
                0x8FBFA8,
                0x938B7F,
            )
        } else {
            (
                "mscribe Light",
                0xF4EEE2, // warm paper, not white
                0x2D2924,
                0x211D18,
                0x2F5F8A, // muted blue
                0x7A4B2A, // brown
                0x5A4A7A, // dusty violet
                0x80621A,
                0x8A4A4A,
                0x3F6B5A,
                0x6E675C,
            )
        };
        let (background, text) = (rgb(background), rgb(text));
        Self {
            name: name.into(),
            background,
            text,
            original_text_contrast: text.contrast(background),
            text_brightened: false,
            heading: rgb(heading),
            link: rgb(link),
            code: rgb(code),
            emphasis: rgb(emphasis),
            marker: rgb(marker),
            list_marker: rgb(list_marker),
            code_type: rgb(code_type),
            muted: rgb(muted),
            selection: selection_tint(background, text),
            cursor: text,
        }
    }

    /// A GPUI Kit theme config (the same JSON shape as its theme files).
    pub fn to_theme_json(&self) -> serde_json::Value {
        let bg = self.background;
        let fg = self.text;
        let chrome = bg.mix(fg, 0.06);
        let raised = bg.mix(fg, 0.10);
        let border = bg.mix(fg, 0.18);
        let h = |c: Rgb| c.hex();
        let mode = if bg.is_dark() { "dark" } else { "light" };
        serde_json::json!({
            "name": self.name,
            "mode": mode,
            "colors": {
                "background": h(bg),
                "foreground": h(fg),
                "border": h(border),
                "input.border": h(border),
                "ring": h(self.link),
                "caret": h(self.cursor),
                "selection.background": h(self.selection),
                "link": h(self.link),
                "link.hover": h(self.link.mix(fg, 0.3)),
                "link.active": h(self.link),
                "muted.background": h(raised),
                "muted.foreground": h(self.muted),
                "accent.background": h(raised),
                "accent.foreground": h(fg),
                "primary.background": h(self.link),
                "primary.hover.background": h(self.link.mix(fg, 0.15)),
                "primary.active.background": h(self.link.mix(bg, 0.15)),
                "primary.foreground": h(bg),
                "secondary.background": h(raised),
                "secondary.hover.background": h(bg.mix(fg, 0.14)),
                "secondary.active.background": h(bg.mix(fg, 0.18)),
                "secondary.foreground": h(fg),
                "popover.background": h(chrome),
                "popover.foreground": h(fg),
                "list.background": h(bg),
                "table.background": h(bg),
                "table.head.foreground": h(fg),
                "table.row.border": h(border),
                "title_bar.background": h(chrome),
                "title_bar.border": h(border),
                "status_bar.background": h(chrome),
                "status_bar.border": h(border),
                "tab_bar.background": h(chrome),
                "sidebar.background": h(chrome),
                "sidebar.foreground": h(fg),
                "sidebar.border": h(border),
                "scrollbar.thumb.background": h(bg.mix(fg, 0.3)),
                "scrollbar.thumb.hover.background": h(bg.mix(fg, 0.45)),
                "window.border": h(border)
            },
            "highlight": {
                "editor.background": h(bg),
                "editor.foreground": h(fg),
                "editor.active_line.background": h(bg.mix(fg, 0.05)),
                "editor.line_number": h(self.muted),
                "editor.active_line_number": h(fg),
                "syntax": {
                    "title": { "color": h(self.heading), "font_weight": 700 },
                    "punctuation.special": { "color": h(self.marker) },
                    "punctuation.list_marker": { "color": h(self.list_marker) },
                    "punctuation.delimiter": { "color": h(self.muted) },
                    "emphasis": { "color": h(self.emphasis), "font_style": "italic" },
                    "emphasis.strong": { "color": h(fg), "font_weight": 700 },
                    "link_text": { "color": h(self.link) },
                    "link_uri": { "color": h(self.muted) },
                    "text.uri": { "color": h(self.link) },
                    "text.reference": { "color": h(self.link) },
                    "text.code.span": { "color": h(self.code) },
                    "text.literal": { "color": h(self.code) },
                    "string.escape": { "color": h(self.marker) },
                    // Code, in the editor and in preview code blocks.
                    "comment": { "color": h(self.muted), "font_style": "italic" },
                    "comment.doc": { "color": h(self.muted), "font_style": "italic" },
                    "keyword": { "color": h(self.emphasis) },
                    "string": { "color": h(self.code) },
                    "string.regex": { "color": h(self.marker) },
                    "string.special": { "color": h(self.marker) },
                    "string.special.symbol": { "color": h(self.marker) },
                    "number": { "color": h(self.marker) },
                    "boolean": { "color": h(self.marker) },
                    "constant": { "color": h(self.marker) },
                    "function": { "color": h(self.link) },
                    "constructor": { "color": h(self.code_type) },
                    "type": { "color": h(self.code_type) },
                    // Assembly labels (and labels in other grammars).
                    "label": { "color": h(self.code_type) },
                    "property": { "color": h(self.heading) },
                    "attribute": { "color": h(self.heading) },
                    "tag": { "color": h(self.list_marker) },
                    "variable.special": { "color": h(self.list_marker) },
                    "embedded": { "color": h(fg) }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::ThemeConfig;

    #[test]
    fn contrast_matches_wcag_examples() {
        let white = Rgb(255, 255, 255);
        let black = Rgb(0, 0, 0);
        assert!((white.contrast(black) - 21.0).abs() < 0.01);
        assert!((white.contrast(white) - 1.0).abs() < 0.01);
    }

    /// Loads every theme in ~/Documents/Terminal Themes, when that folder
    /// exists, and checks each converts into a GPUI Kit theme config.
    #[test]
    fn users_terminal_themes_convert() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let dir = std::path::PathBuf::from(home).join("Documents/Terminal Themes");
        if !dir.exists() {
            return;
        }
        let files = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "terminal"))
            .count();
        let themes = TerminalTheme::load_dir(&dir);
        assert_eq!(themes.len(), files, "every .terminal file should load");

        let mut dim = Vec::new();
        for t in &themes {
            let p = MarkdownPalette::from_terminal(t, true);
            assert!(p.text.contrast(p.background) >= 4.5, "{}: text still too dim", t.name);
            if p.text_brightened {
                dim.push(format!("{} ({:.1}:1)", t.name, p.original_text_contrast));
            }
            serde_json::from_value::<ThemeConfig>(p.to_theme_json()).unwrap_or_else(|e| panic!("{}: {e}", t.name));
        }
        eprintln!("{} themes converted; brightened: {}", themes.len(), dim.join(", "));
    }

    #[test]
    fn the_built_in_themes_are_calm_and_readable() {
        for dark in [false, true] {
            let p = MarkdownPalette::builtin(dark);
            serde_json::from_value::<ThemeConfig>(p.to_theme_json()).unwrap_or_else(|e| panic!("{}: {e}", p.name));
            assert_eq!(p.background.is_dark(), dark, "{}", p.name);
            let text = p.text.contrast(p.background);
            assert!((10.0..=15.0).contains(&text), "{}: body text {text:.1}:1", p.name);
            for (role, c) in [
                ("heading", p.heading),
                ("link", p.link),
                ("code", p.code),
                ("emphasis", p.emphasis),
                ("marker", p.marker),
                ("list marker", p.list_marker),
                ("code type", p.code_type),
                ("muted", p.muted),
            ] {
                let ratio = c.contrast(p.background);
                assert!(ratio >= 4.5, "{} {role}: {ratio:.1}:1", p.name);
            }
        }
    }
}
