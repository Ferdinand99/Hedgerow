//! The source file of the catalog (`apps.json` in the hub repository).
//!
//! It is the catalog without what the tool fills in: `schema`, `seq`, `generated_at`,
//! `expires_at` and, per app, `latest_version`. Everything else is written by hand. The source is
//! read strictly (a field that is not known is an error, so a typo does not silently drop a
//! setting), and what the tool makes of it is checked again by the rules of the catalog format
//! before it is written.

use hedgerow_catalog::{
    AppEntry, AppId, Feature, Illustration, License, Localized, NewsItem, Platforms, Screenshot,
    MAX_CATALOG_BYTES,
};
use jiff::Timestamp;
use semver::Version;
use serde::Deserialize;
use url::Url;

/// The source file as a whole.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceFile {
    /// Keys that must not be trusted any more (only a catalog signed with the reserve key can
    /// revoke, see docs/catalog.md).
    #[serde(default)]
    pub revoked_key_ids: Vec<String>,
    pub apps: Vec<SourceApp>,
    /// News items for the launcher's carousel, copied into the catalog as they are.
    #[serde(default)]
    pub news: Vec<SourceNewsItem>,
}

/// An app of the source: an [`AppEntry`] without `latest_version`, which is read from the release.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceApp {
    pub id: AppId,
    pub name: String,
    pub summary: Localized,
    pub description: Localized,
    pub icon_url: Url,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    pub homepage: Url,
    pub latest_json_url: Url,
    pub update_pubkey: String,
    pub min_version: Version,
    pub min_launcher_version: Version,
    pub platforms: Platforms,
    pub license: License,
    #[serde(default)]
    pub features: Vec<Feature>,
    #[serde(default)]
    pub illustration: Option<SourceIllustration>,
}

impl SourceApp {
    /// The catalog entry for the version the release announces.
    pub fn into_entry(self, latest_version: Version) -> AppEntry {
        AppEntry {
            id: self.id,
            name: self.name,
            summary: self.summary,
            description: self.description,
            icon_url: self.icon_url,
            screenshots: self.screenshots,
            homepage: self.homepage,
            latest_json_url: self.latest_json_url,
            update_pubkey: self.update_pubkey,
            latest_version,
            min_version: self.min_version,
            min_launcher_version: self.min_launcher_version,
            platforms: self.platforms,
            license: self.license,
            features: self.features,
            illustration: self.illustration.map(Into::into),
        }
    }
}

/// [`Illustration`] as the source has it: a field that is not known is an error.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceIllustration {
    pub light: Url,
    pub dark: Url,
}

impl From<SourceIllustration> for Illustration {
    fn from(i: SourceIllustration) -> Illustration {
        Illustration {
            light: i.light,
            dark: i.dark,
        }
    }
}

/// [`Localized`] as the source has it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceLocalized {
    pub en: String,
    pub nb: String,
}

impl From<SourceLocalized> for Localized {
    fn from(l: SourceLocalized) -> Localized {
        Localized { en: l.en, nb: l.nb }
    }
}

/// [`NewsItem`] as the source has it: a field that is not known (a typo in `link`, say) is an
/// error, so an item cannot silently lose its link, app page or picture.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceNewsItem {
    pub id: String,
    pub app_name: String,
    #[serde(default)]
    pub app_id: Option<AppId>,
    pub title: SourceLocalized,
    pub text: SourceLocalized,
    pub published_at: Timestamp,
    #[serde(default)]
    pub illustration: Option<SourceIllustration>,
    #[serde(default)]
    pub link: Option<Url>,
}

impl From<SourceNewsItem> for NewsItem {
    fn from(n: SourceNewsItem) -> NewsItem {
        NewsItem {
            id: n.id,
            app_name: n.app_name,
            app_id: n.app_id,
            title: n.title.into(),
            text: n.text.into(),
            published_at: n.published_at,
            illustration: n.illustration.map(Into::into),
            link: n.link,
        }
    }
}

/// Reads a source file.
pub fn parse_source(bytes: &[u8]) -> Result<SourceFile, String> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err("the source file is too large".into());
    }
    // The version of an app comes from its release and from nowhere else. Said plainly, because
    // the generic message of an unknown field would not explain why.
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("the source is not JSON: {e}"))?;
    if let Some(apps) = value.get("apps").and_then(|a| a.as_array()) {
        for app in apps {
            if app.get("latest_version").is_some() {
                let id = app.get("id").and_then(|i| i.as_str()).unwrap_or("?");
                return Err(format!(
                    "app {id}: the source must not set latest_version (it is read from the release)"
                ));
            }
        }
    }
    serde_json::from_slice(bytes).map_err(|e| format!("the source is not valid: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_with_only_revoked_keys_and_no_apps_is_readable() {
        let source = parse_source(br#"{"apps": []}"#).unwrap();
        assert!(source.apps.is_empty() && source.revoked_key_ids.is_empty());
    }

    #[test]
    fn latest_version_in_the_source_is_refused_by_name() {
        let err =
            parse_source(br#"{"apps": [{"id": "x", "latest_version": "1.0.0"}]}"#).unwrap_err();
        assert!(err.contains("latest_version") && err.contains('x'), "{err}");
    }

    #[test]
    fn an_unknown_top_level_field_is_refused() {
        let err = parse_source(br#"{"apps": [], "seq": 5}"#).unwrap_err();
        assert!(err.contains("seq"), "{err}");
    }
}
