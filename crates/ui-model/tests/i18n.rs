use std::collections::{BTreeMap, BTreeSet};

use hedgerow_ui_model::{match_locale, t, Locale, EN_JSON, NB_JSON};

fn texts(json: &str) -> BTreeMap<String, String> {
    serde_json::from_str(json).expect("a locale file is a flat JSON object of strings")
}

fn keys(json: &str) -> BTreeSet<String> {
    texts(json).into_keys().collect()
}

fn values(json: &str) -> Vec<String> {
    texts(json).into_values().collect()
}

/// The `{name}` placeholders of a text, sorted.
fn placeholders(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                found.insert(after[..end].to_string());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    found
}

#[test]
fn norwegian_variants_map_to_nb() {
    for tag in ["nb", "nb-NO", "no", "nn-NO", "nb_NO.UTF-8"] {
        assert_eq!(match_locale(tag), Locale::Nb, "{tag}");
    }
}

#[test]
fn everything_else_falls_back_to_en() {
    for tag in ["de-DE", "sv", "", "zz", "en-US", "nl-NL"] {
        assert_eq!(match_locale(tag), Locale::En, "{tag}");
    }
}

#[test]
fn en_and_nb_have_the_same_keys() {
    assert_eq!(keys(EN_JSON), keys(NB_JSON));
}

#[test]
fn no_empty_translations() {
    assert!(values(EN_JSON)
        .iter()
        .chain(values(NB_JSON).iter())
        .all(|v| !v.trim().is_empty()));
}

#[test]
fn placeholders_match_between_languages() {
    let (en, nb) = (texts(EN_JSON), texts(NB_JSON));
    for (key, en_text) in &en {
        let nb_text = &nb[key];
        assert_eq!(
            placeholders(en_text),
            placeholders(nb_text),
            "the placeholders of {key} differ between en and nb"
        );
    }
}

#[test]
fn every_key_resolves_in_both_languages() {
    for key in keys(EN_JSON) {
        assert_ne!(t(Locale::En, &key), key, "{key} is missing in en");
        assert_ne!(t(Locale::Nb, &key), key, "{key} is missing in nb");
    }
}
