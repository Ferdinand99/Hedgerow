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
    pub link: Rgba,
    pub link_hover: Rgba,
    pub brand_soft: Rgba,
    pub sidebar: Rgba,
    pub card: Rgba,
    pub text_muted: Rgba,
    pub ok: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
    pub info: Rgba,
}

fn color(c: model::Rgba) -> Rgba {
    rgba(c.0)
}

/// The paper that the news is drawn on, the same in both themes.
pub struct PaperColors {
    pub background: Rgba,
    pub border: Rgba,
    pub title: Rgba,
    pub accent: Rgba,
    pub body: Rgba,
}

pub fn paper() -> PaperColors {
    let p = model::PAPER;
    PaperColors {
        background: color(p.background),
        border: color(p.border),
        title: color(p.title),
        accent: color(p.accent),
        body: color(p.body),
    }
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
            link: color(p.link),
            link_hover: color(p.link_hover),
            brand_soft: color(p.brand_soft),
            sidebar: color(p.sidebar),
            card: color(p.card),
            text_muted: color(p.text_muted),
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

/// The colour with another opacity.
pub fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba { a, ..c }
}

impl Theme {
    /// The colour of the keyboard focus ring: on a control filled with the brand colour it is the
    /// colour of the text on it (so that it shows against the fill), elsewhere the brand colour.
    pub fn focus_ring(&self, on_brand_fill: bool) -> Rgba {
        let p = match self.mode {
            Mode::Light => &LIGHT,
            Mode::Dark => &DARK,
        };
        color(model::focus_ring(p, on_brand_fill))
    }

    /// Warning text on the Updates page and its queue card.
    pub fn updates_warning_text(&self) -> Rgba {
        match self.mode {
            Mode::Light => rgba(0x805400ff),
            Mode::Dark => self.warn,
        }
    }

    /// The small update-check status below the sidebar's Updates button.
    pub fn sidebar_updates_status_text(&self) -> Rgba {
        match self.mode {
            Mode::Light => self.text_muted,
            Mode::Dark => self.text_secondary,
        }
    }

    /// The outline of a button: a little stronger than the lines between things.
    pub fn line_strong(&self) -> Rgba {
        match self.mode {
            Mode::Dark => rgba(0xffffff24),
            Mode::Light => rgba(0x00000029),
        }
    }

    /// The track of a progress line.
    pub fn progress_track(&self) -> Rgba {
        match self.mode {
            Mode::Dark => rgba(0x2a2a2eff),
            Mode::Light => rgba(0xdcdce1ff),
        }
    }

    /// The tinted band at the top of the page of an app.
    pub fn hero(&self) -> Rgba {
        match self.mode {
            Mode::Dark => rgba(0x111712ff),
            Mode::Light => rgba(0xe9f0e7ff),
        }
    }

    /// What covers the window behind a sheet.
    pub fn scrim(&self) -> Rgba {
        match self.mode {
            Mode::Dark => rgba(0x000000b3),
            Mode::Light => rgba(0x00000066),
        }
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
    fn updates_status_text_meets_contrast_on_its_surfaces() {
        let packed = |color: Rgba| {
            model::Rgba(u32::from_be_bytes(
                [color.r, color.g, color.b, color.a].map(|channel| (channel * 255.0).round() as u8),
            ))
        };
        for mode in [Mode::Light, Mode::Dark] {
            let theme = Theme::new(mode);
            let foreground = packed(theme.updates_warning_text());
            assert_eq!(foreground.a(), 255);
            for (surface, background) in [("page", theme.bg), ("queue card", theme.card)] {
                let ratio = model::contrast(foreground, packed(background));
                assert!(ratio >= 4.5, "{mode:?} {surface}: contrast is {ratio:.2}:1");
            }
            let sidebar_text = packed(theme.sidebar_updates_status_text());
            assert_eq!(sidebar_text.a(), 255);
            let ratio = model::contrast(sidebar_text, packed(theme.sidebar));
            assert!(ratio >= 4.5, "{mode:?} sidebar: contrast is {ratio:.2}:1");
        }
        let dark = Theme::new(Mode::Dark);
        assert_eq!(dark.updates_warning_text(), dark.warn);
        assert_eq!(dark.sidebar_updates_status_text(), dark.text_secondary);
    }

    #[test]
    fn colours_are_opaque_except_the_line() {
        let t = Theme::new(Mode::Light);
        assert_eq!(t.bg.a, 1.0);
        assert_eq!(t.text.a, 1.0);
        assert!(t.line.a < 0.2);
    }
}
