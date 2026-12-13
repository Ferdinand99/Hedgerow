//! The colours of the window as gpui colours, picked from the system's light or dark appearance.

use gpui::{rgba, Rgba, WindowAppearance};
use hedgerow_ui_model::{self as model, Palette, DARK, LIGHT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// [`Palette`] as gpui colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub mode: Mode,
    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub line: Rgba,
    pub brand: Rgba,
    pub on_brand: Rgba,
    pub ok: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
    pub info: Rgba,
}

fn color(c: model::Rgba) -> Rgba {
    rgba(c.0)
}

impl Theme {
    pub fn new(mode: Mode) -> Theme {
        let p: &Palette = match mode {
            Mode::Light => &LIGHT,
            Mode::Dark => &DARK,
        };
        Theme {
            mode,
            bg: color(p.bg),
            surface: color(p.surface),
            surface_raised: color(p.surface_raised),
            text: color(p.text),
            text_secondary: color(p.text_secondary),
            line: color(p.line),
            brand: color(p.brand),
            on_brand: color(p.on_brand),
            ok: color(p.ok),
            warn: color(p.warn),
            bad: color(p.bad),
            info: color(p.info),
        }
    }

    /// The theme for a window's appearance. With the `smoke` feature, HEDGEROW_SMOKE_THEME
    /// (`light` or `dark`) overrides it, so CI can photograph both.
    pub fn resolve(appearance: WindowAppearance) -> Theme {
        Theme::new(forced_mode().unwrap_or_else(|| mode_of(appearance)))
    }
}

pub fn mode_of(appearance: WindowAppearance) -> Mode {
    match appearance {
        WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
    }
}

#[cfg(feature = "smoke")]
fn forced_mode() -> Option<Mode> {
    match std::env::var("HEDGEROW_SMOKE_THEME").ok()?.as_str() {
        "light" => Some(Mode::Light),
        "dark" => Some(Mode::Dark),
        _ => None,
    }
}

#[cfg(not(feature = "smoke"))]
fn forced_mode() -> Option<Mode> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearances_map_to_modes() {
        assert_eq!(mode_of(WindowAppearance::Light), Mode::Light);
        assert_eq!(mode_of(WindowAppearance::VibrantLight), Mode::Light);
        assert_eq!(mode_of(WindowAppearance::Dark), Mode::Dark);
        assert_eq!(mode_of(WindowAppearance::VibrantDark), Mode::Dark);
    }

    #[test]
    fn theme_colours_come_from_the_palettes() {
        assert_eq!(Theme::new(Mode::Light).bg, rgba(LIGHT.bg.0));
        assert_eq!(Theme::new(Mode::Dark).bg, rgba(DARK.bg.0));
        assert_eq!(Theme::new(Mode::Dark).brand, rgba(DARK.brand.0));
        assert_ne!(Theme::new(Mode::Light).text, Theme::new(Mode::Dark).text);
    }

    #[test]
    fn colours_are_opaque_except_the_line() {
        let t = Theme::new(Mode::Light);
        assert_eq!(t.bg.a, 1.0);
        assert_eq!(t.text.a, 1.0);
        assert!(t.line.a < 0.2);
    }
}
