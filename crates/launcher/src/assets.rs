//! Icons and fonts built into the program.
//!
//! The icons are single SVG files in `assets/icons/`, drawn on a 24 px grid with a 1.5 to 1.75 px stroke
//! (the author's own work, under the licence of this repository, in the same drawing set as the
//! other Hedgerow apps). The font is Inter
//! (SIL Open Font License 1.1, `assets/fonts/Inter-LICENSE.txt`). gpui asks for them by path,
//! for example `svg().path("icons/refresh.svg")`.

use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

/// The font family of all text. The files below carry this family name.
pub const FONT_FAMILY: &str = "Inter";

macro_rules! asset {
    ($path:literal) => {
        (
            $path,
            include_bytes!(concat!("../../../assets/", $path)).as_slice(),
        )
    };
}

const FONTS: &[(&str, &[u8])] = &[
    asset!("fonts/Inter-Regular.ttf"),
    asset!("fonts/Inter-Medium.ttf"),
    asset!("fonts/Inter-SemiBold.ttf"),
    asset!("fonts/Inter-Bold.ttf"),
];

const ICONS: &[(&str, &[u8])] = &[
    asset!("icons/alert.svg"),
    asset!("icons/apps.svg"),
    asset!("icons/arrow-right.svg"),
    asset!("icons/check.svg"),
    asset!("icons/chevron-left.svg"),
    asset!("icons/chevron-right.svg"),
    asset!("icons/clock.svg"),
    asset!("icons/download.svg"),
    asset!("icons/external.svg"),
    asset!("icons/folder.svg"),
    asset!("icons/gear.svg"),
    asset!("icons/home.svg"),
    asset!("icons/info.svg"),
    asset!("icons/link.svg"),
    asset!("icons/list.svg"),
    asset!("icons/mark.svg"),
    asset!("icons/more.svg"),
    asset!("icons/plus.svg"),
    asset!("icons/refresh.svg"),
    asset!("icons/search.svg"),
    asset!("icons/shield-alert.svg"),
    asset!("icons/shield-check.svg"),
    asset!("icons/trash.svg"),
    asset!("icons/x.svg"),
];

/// The files built into the program, served to gpui by path.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(FONTS
            .iter()
            .chain(ICONS)
            .find(|(name, _)| *name == path)
            .map(|(_, data)| Cow::Borrowed(*data)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FONTS
            .iter()
            .chain(ICONS)
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

/// Registers the built-in fonts with gpui's text system. A failure is logged and the system
/// font is used instead, so the launcher still starts.
pub fn load_fonts(cx: &App) {
    let fonts = FONTS
        .iter()
        .map(|(_, data)| Cow::Borrowed(*data))
        .collect::<Vec<_>>();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("hedgerow: cannot load the built-in fonts: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_loads_and_is_not_empty() {
        for (name, _) in FONTS.iter().chain(ICONS) {
            let data = Assets.load(name).unwrap().unwrap();
            assert!(!data.is_empty(), "{name}");
        }
    }

    #[test]
    fn unknown_asset_is_none() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }

    #[test]
    fn icons_are_svg_and_fonts_are_truetype() {
        for (name, data) in ICONS {
            assert!(data.starts_with(b"<svg"), "{name}");
        }
        for (name, data) in FONTS {
            assert_eq!(&data[..4], &[0, 1, 0, 0], "{name} is not a TrueType file");
        }
    }

    #[test]
    fn list_gives_the_icons() {
        let icons = Assets.list("icons/").unwrap();
        assert_eq!(icons.len(), ICONS.len());
    }
}
