//! The app's assets: GPUI Kit's bundled icons plus the few extra Lucide
//! icons mscribe uses (Lucide is ISC-licensed; GPUI Kit ships the full set
//! and embeds only what's asked for).

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Columns2,
        Files,
        FoldHorizontal,
        MoveHorizontal,
        Regex,
        SquarePen,
        SquareSplitHorizontal,
        UnfoldHorizontal,
        WholeWord,
        X
    ]
);

/// The folder tab that brings back a collapsed sidebar: its shape, and its
/// outline.
pub const FOLDER_TAB: &str = "mscribe/folder-tab.svg";
pub const FOLDER_TAB_OUTLINE: &str = "mscribe/folder-tab-outline.svg";

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == FOLDER_TAB {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/ui/folder-tab.svg"))));
        }
        if path == FOLDER_TAB_OUTLINE {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/ui/folder-tab-outline.svg"))));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::AppAssets;
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    /// Every icon mscribe draws must load, or it shows as a blank space.
    #[test]
    fn icons_load() {
        for icon in [
            IconName::Files,
            IconName::Columns2,
            IconName::SquarePen,
            IconName::BookOpen,
            IconName::FoldHorizontal,
            IconName::UnfoldHorizontal,
            IconName::MoveHorizontal,
            IconName::SquareSplitHorizontal,
            IconName::ChevronRight,
            IconName::Regex,
            IconName::WholeWord,
            IconName::X,
            IconName::CaseSensitive,
            IconName::Search,
            IconName::ChevronUp,
            IconName::ChevronDown,
            IconName::Plus,
            IconName::Minus,
            IconName::PanelLeft,
            IconName::FolderOpen,
            IconName::FolderClosed,
            IconName::Info,
        ] {
            let path = icon.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path} isn't bundled");
        }
        assert!(AppAssets.load(super::FOLDER_TAB).unwrap().is_some(), "the folder tab isn't bundled");
        assert!(AppAssets.load(super::FOLDER_TAB_OUTLINE).unwrap().is_some(), "its outline isn't bundled");
    }
}
