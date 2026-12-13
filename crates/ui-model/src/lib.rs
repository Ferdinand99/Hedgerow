//! Everything the Hedgerow launcher shows that can be tested without a window: the texts in
//! English and Norwegian, the design tokens and, in later versions, the view models.
//!
//! This crate has no UI framework in it on purpose, so its tests run anywhere.

pub mod i18n;
pub mod theme;

pub use i18n::{match_locale, t, tf, Locale, EN_JSON, NB_JSON};
pub use theme::{contrast, Metrics, Palette, Rgba, DARK, LIGHT, METRICS};
