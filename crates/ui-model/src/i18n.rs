//! Texts. Two languages, Norwegian (`nb`) and English (`en`); the system language picks one and
//! everything that is not Norwegian gets English.
//!
//! The texts are JSON files with flat keys (`locales/en.json`, `locales/nb.json`). A test keeps
//! the two files equal in keys and `{placeholders}`, so a text can not exist in one language only.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The English texts, as written in `locales/en.json`.
pub const EN_JSON: &str = include_str!("../locales/en.json");
/// The Norwegian (Bokmål) texts, as written in `locales/nb.json`.
pub const NB_JSON: &str = include_str!("../locales/nb.json");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    En,
    Nb,
}

/// Picks the language for a system locale tag such as `nb-NO`, `nn_NO`, `no` or `de-DE.UTF-8`.
/// Norwegian Bokmål, Nynorsk and the generic `no` all give Norwegian (Bokmål); every other tag,
/// and an empty one, gives English.
pub fn match_locale(tag: &str) -> Locale {
    let language = tag
        .trim()
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match language.as_str() {
        "nb" | "nn" | "no" => Locale::Nb,
        _ => Locale::En,
    }
}

type Catalog = HashMap<&'static str, &'static str>;

fn parse(json: &'static str) -> Catalog {
    let values: HashMap<String, String> =
        serde_json::from_str(json).expect("a locale file is a flat JSON object of strings");
    // The catalogs live as long as the program, so the strings are leaked once and handed out
    // as `&'static str` without copying.
    values
        .into_iter()
        .map(|(key, value)| {
            let key: &'static str = Box::leak(key.into_boxed_str());
            let value: &'static str = Box::leak(value.into_boxed_str());
            (key, value)
        })
        .collect()
}

fn catalog(locale: Locale) -> &'static Catalog {
    static EN: OnceLock<Catalog> = OnceLock::new();
    static NB: OnceLock<Catalog> = OnceLock::new();
    match locale {
        Locale::En => EN.get_or_init(|| parse(EN_JSON)),
        Locale::Nb => NB.get_or_init(|| parse(NB_JSON)),
    }
}

/// The text for `key`. A key that does not exist gives the key itself, which makes a typo
/// visible on screen and lets a test catch it.
///
/// Only call this with keys written in the source code, never with a key that is built from data
/// (a catalog, a file, the network, user input): every distinct unknown key is leaked once to be
/// returned as `&'static str`, so a data-derived key leaks memory without a bound.
pub fn t(locale: Locale, key: &str) -> &'static str {
    match catalog(locale).get(key).copied() {
        Some(value) => value,
        // The key must be 'static to be returned: leak the few unknown keys once each. This only
        // happens for a bug, and a test fails on it.
        None => {
            static UNKNOWN: OnceLock<std::sync::Mutex<HashMap<String, &'static str>>> =
                OnceLock::new();
            let mut unknown = UNKNOWN
                .get_or_init(Default::default)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            unknown
                .entry(key.to_string())
                .or_insert_with(|| Box::leak(key.to_string().into_boxed_str()))
        }
    }
}

/// Like [`t`], with `{name}` placeholders replaced by the given values.
pub fn tf(locale: Locale, key: &str, vars: &[(&str, &str)]) -> String {
    let mut text = t(locale, key).to_string();
    for (name, value) in vars {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_key_gives_the_key() {
        assert_eq!(t(Locale::En, "no.such.key"), "no.such.key");
        assert_eq!(t(Locale::Nb, "no.such.key"), "no.such.key");
    }

    #[test]
    fn placeholders_are_replaced() {
        assert_eq!(
            tf(Locale::En, "about.version", &[("version", "1.2.3")]),
            "Version 1.2.3"
        );
        assert_eq!(
            tf(Locale::Nb, "about.version", &[("version", "1.2.3")]),
            "Versjon 1.2.3"
        );
    }
}
