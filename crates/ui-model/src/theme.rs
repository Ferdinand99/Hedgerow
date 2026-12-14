//! Design tokens: colours for the light and the dark theme, radii, spacing and durations.
//!
//! The values come from `assets/design/_tokens.css` (the token block shared by the Hedgerow
//! apps). The test `palette_matches_tokens_css` keeps this file and the CSS equal.

/// A colour as `0xRRGGBBAA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u32);

impl Rgba {
    pub const fn r(self) -> u8 {
        (self.0 >> 24) as u8
    }
    pub const fn g(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn b(self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn a(self) -> u8 {
        self.0 as u8
    }
}

/// The colours of one theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub line: Rgba,
    pub brand: Rgba,
    pub on_brand: Rgba,
    /// Links and the text on the soft brand colour.
    pub link: Rgba,
    pub link_hover: Rgba,
    /// The brand colour at low strength: the selected entry of the side menu, a focus ring.
    pub brand_soft: Rgba,
    /// The side menu and the cards, which sit one step off the window background.
    pub sidebar: Rgba,
    pub card: Rgba,
    /// Small labels that are not the main text (the heading of a list in the side menu).
    pub text_muted: Rgba,
    pub ok: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
    pub info: Rgba,
}

pub const LIGHT: Palette = Palette {
    bg: Rgba(0xf5f5f7ff),
    surface: Rgba(0xffffffff),
    surface_raised: Rgba(0xffffffff),
    text: Rgba(0x1d1d1fff),
    text_secondary: Rgba(0x6e6e73ff),
    line: Rgba(0x00000014),
    brand: Rgba(0x3f7d45ff),
    on_brand: Rgba(0xffffffff),
    link: Rgba(0x2f5f35ff),
    link_hover: Rgba(0x1f4a25ff),
    brand_soft: Rgba(0x3f7d451f),
    sidebar: Rgba(0xececf0ff),
    card: Rgba(0xffffffff),
    text_muted: Rgba(0x636366ff),
    ok: Rgba(0x34c759ff),
    warn: Rgba(0xffcc00ff),
    bad: Rgba(0xff3b30ff),
    info: Rgba(0x007affff),
};

pub const DARK: Palette = Palette {
    bg: Rgba(0x0b0b0dff),
    surface: Rgba(0x161618ff),
    surface_raised: Rgba(0x1c1c1fff),
    text: Rgba(0xf5f5f7ff),
    text_secondary: Rgba(0xa1a1a6ff),
    line: Rgba(0xffffff14),
    brand: Rgba(0x8cc084ff),
    on_brand: Rgba(0x0b0b0dff),
    link: Rgba(0xa9d3a2ff),
    link_hover: Rgba(0xc6e3c0ff),
    brand_soft: Rgba(0x8cc08421),
    sidebar: Rgba(0x111113ff),
    card: Rgba(0x141416ff),
    text_muted: Rgba(0x8e8e93ff),
    ok: Rgba(0x30d158ff),
    warn: Rgba(0xffd60aff),
    bad: Rgba(0xff453aff),
    info: Rgba(0x0a84ffff),
};

/// Sizes in logical pixels and durations in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    /// `--sp-1` to `--sp-6`.
    pub space: [f32; 6],
    pub press_ms: u64,
    pub ui_ms: u64,
    pub sheet_ms: u64,
}

pub const METRICS: Metrics = Metrics {
    radius_sm: 10.0,
    radius_md: 14.0,
    radius_lg: 18.0,
    space: [4.0, 8.0, 12.0, 16.0, 20.0, 24.0],
    press_ms: 120,
    ui_ms: 200,
    sheet_ms: 340,
};

/// WCAG contrast ratio of two colours (alpha is ignored), from 1 to 21.
pub fn contrast(a: Rgba, b: Rgba) -> f64 {
    fn luminance(c: Rgba) -> f64 {
        let channel = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// The colour of the keyboard focus ring. On a control that is filled with the brand colour the
/// ring is the colour of the text on it, so that it shows against the fill; elsewhere it is the
/// brand colour. Both are at least 3:1 against what they sit on (a test keeps it so).
pub fn focus_ring(p: &Palette, on_brand_fill: bool) -> Rgba {
    if on_brand_fill {
        p.on_brand
    } else {
        p.brand
    }
}

/// The colours of the "paper" that the drawings of the news are shown on, the same in both
/// themes: the drawings have dark strokes, which only read on a light ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paper {
    pub background: Rgba,
    pub border: Rgba,
    pub title: Rgba,
    /// The line above the title, and the link.
    pub accent: Rgba,
    pub body: Rgba,
}

pub const PAPER: Paper = Paper {
    background: Rgba(0xe4ebdeff),
    border: Rgba(0x8cc08459),
    title: Rgba(0x14241aff),
    accent: Rgba(0x2f5f35ff),
    body: Rgba(0x3d4a40ff),
};
