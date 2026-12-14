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
    /// Apps whose latest GitHub release becomes a news item (see `news.rs`).
    #[serde(default)]
    pub news_sources: Vec<SourceNewsSource>,
    /// Hand-written text that replaces the automatic text of one version of a source.
    #[serde(default)]
    pub news_overrides: Vec<SourceNewsOverride>,
}

/// The longest id of a news source: the id of an item is the source id, a dash and the version
/// with dashes (`1-2-3` to `999-999-999`), and must fit in 40 characters, so that two sources never
/// make the same item id by being cut.
pub const NEWS_SOURCE_ID_MAX: usize = 28;

/// The only GitHub account that a news source may read releases from.
pub const NEWS_SOURCE_OWNER: &str = "Ferdinand99";

/// An app whose latest release becomes a news item. The item is made by the tool when the catalog
/// is built, from the releases of `repo`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceNewsSource {
    /// `a-z`, `0-9` and `-`; names the source and starts the id of its items.
    pub id: AppId,
    /// The display name, as `app_name` of a news item.
    pub app_name: String,
    /// `Ferdinand99/<repository>`.
    pub repo: String,
    /// Only a tag that is this text followed by `major.minor.patch` counts as a release of the
    /// app (`v`, so that `vole-kit-v0.8.1` is not one). May be empty.
    pub tag_prefix: String,
    #[serde(default)]
    pub app_id: Option<AppId>,
    #[serde(default)]
    pub illustration: Option<SourceIllustration>,
    #[serde(default)]
    pub link: Option<Url>,
}

/// A hand-written title and text for one version of a news source.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceNewsOverride {
    pub source: AppId,
    pub version: Version,
    pub title: SourceLocalized,
    pub text: SourceLocalized,
}

/// Whether the text is a repository of the account that publishes the apps: `Ferdinand99/<name>`,
/// the name made of letters, digits, `.`, `_` and `-`, and not `.` or `..`.
pub fn is_news_source_repo(repo: &str) -> bool {
    let Some(name) = repo
        .strip_prefix(NEWS_SOURCE_OWNER)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether the text can be the start of a tag: letters, digits, `.`, `_` and `-`, at most 40.
fn is_tag_prefix(prefix: &str) -> bool {
    prefix.len() <= 40
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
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
    pub license_id: Option<String>,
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
            license_id: self.license_id,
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
    let source: SourceFile =
        serde_json::from_slice(bytes).map_err(|e| format!("the source is not valid: {e}"))?;
    check_news_sources(&source)?;
    Ok(source)
}

/// The rules of the news sources and overrides that a type cannot say.
fn check_news_sources(source: &SourceFile) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    for s in &source.news_sources {
        if !ids.insert(s.id.as_str()) {
            return Err(format!("news_sources: {} is listed twice", s.id));
        }
        if s.id.as_str().len() > NEWS_SOURCE_ID_MAX {
            return Err(format!(
                "news_sources {}: the id is at most {NEWS_SOURCE_ID_MAX} characters, so that the ids of its items fit in 40",
                s.id
            ));
        }
        if !is_news_source_repo(&s.repo) {
            return Err(format!(
                "news_sources {}: repo must be {NEWS_SOURCE_OWNER}/<repository>, not {:?}",
                s.id, s.repo
            ));
        }
        if !is_tag_prefix(&s.tag_prefix) {
            return Err(format!(
                "news_sources {}: tag_prefix is at most 40 characters of letters, digits, . _ and -",
                s.id
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for o in &source.news_overrides {
        if !ids.contains(o.source.as_str()) {
            return Err(format!(
                "news_overrides: there is no news source {}",
                o.source
            ));
        }
        if !o.version.pre.is_empty() || !o.version.build.is_empty() {
            return Err(format!(
                "news_overrides: the version {} of {} must be plain (major.minor.patch)",
                o.version, o.source
            ));
        }
        if !seen.insert((o.source.as_str(), o.version.clone())) {
            return Err(format!(
                "news_overrides: {} {} is listed twice",
                o.source, o.version
            ));
        }
    }
    Ok(())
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

    const SOURCE: &str = r#"{"id": "vigilant-vole", "app_name": "Vigilant Vole", "repo": "Ferdinand99/Vigilant-Vole", "tag_prefix": "v", "app_id": null, "link": null}"#;

    fn with_source(source: &str) -> Vec<u8> {
        format!(r#"{{"apps": [], "news_sources": [{source}]}}"#).into_bytes()
    }

    #[test]
    fn a_news_source_is_readable() {
        let s = parse_source(&with_source(SOURCE)).unwrap();
        assert_eq!(s.news_sources.len(), 1);
        assert!(s.news_sources[0].app_id.is_none() && s.news_sources[0].link.is_none());
    }

    #[test]
    fn a_news_source_is_read_strictly() {
        let err =
            parse_source(&with_source(&SOURCE.replace("tag_prefix", "tagprefix"))).unwrap_err();
        assert!(err.contains("tagprefix"), "{err}");
        let err = parse_source(&with_source(
            &SOURCE.replace("\"v\"", "\"v\", \"branch\": \"x\""),
        ))
        .unwrap_err();
        assert!(err.contains("branch"), "{err}");
    }

    #[test]
    fn a_news_source_must_read_a_repository_of_the_account_of_the_apps() {
        for repo in [
            "Someone/Vigilant-Vole",
            "ferdinand99/Vigilant-Vole",
            "Ferdinand99",
            "Ferdinand99/",
            "Ferdinand99/..",
            "Ferdinand99/a/b",
            "Ferdinand99/a?b",
            "Ferdinand99/a b",
            "Ferdinand99x/a",
            "evil/Ferdinand99/a",
        ] {
            let err = parse_source(&with_source(
                &SOURCE.replace("Ferdinand99/Vigilant-Vole", repo),
            ))
            .unwrap_err();
            assert!(err.contains("repo must be"), "{repo}: {err}");
        }
        assert!(is_news_source_repo("Ferdinand99/Nimble-Newt"));
        assert!(is_news_source_repo("Ferdinand99/a.b_c-d"));
    }

    #[test]
    fn a_tag_prefix_is_plain_text() {
        for prefix in ["v/", "v ", "v\\d+", &"v".repeat(41)] {
            let err = parse_source(&with_source(
                &SOURCE.replace("\"v\"", &serde_json::to_string(prefix).unwrap()),
            ))
            .unwrap_err();
            assert!(err.contains("tag_prefix"), "{prefix}: {err}");
        }
        assert!(parse_source(&with_source(&SOURCE.replace("\"v\"", "\"\""))).is_ok());
    }

    #[test]
    fn news_sources_have_unique_ids_and_overrides_name_one() {
        let two = format!("{SOURCE}, {SOURCE}");
        let err = parse_source(&with_source(&two)).unwrap_err();
        assert!(err.contains("listed twice"), "{err}");
        let over = |source: &str, version: &str| {
            format!(
                r#"{{"apps": [], "news_sources": [{SOURCE}], "news_overrides": [{{"source": "{source}", "version": "{version}", "title": {{"en": "a", "nb": "b"}}, "text": {{"en": "a", "nb": "b"}}}}]}}"#
            )
            .into_bytes()
        };
        assert!(parse_source(&over("vigilant-vole", "0.19.0")).is_ok());
        let err = parse_source(&over("other", "0.19.0")).unwrap_err();
        assert!(err.contains("no news source other"), "{err}");
        assert!(parse_source(&over("vigilant-vole", "nope")).is_err());
    }

    #[test]
    fn a_news_source_id_leaves_room_for_the_version() {
        let id = |n: usize| SOURCE.replace("vigilant-vole", &"a".repeat(n));
        assert!(parse_source(&with_source(&id(NEWS_SOURCE_ID_MAX))).is_ok());
        let err = parse_source(&with_source(&id(NEWS_SOURCE_ID_MAX + 1))).unwrap_err();
        assert!(err.contains("the id is at most 28"), "{err}");
    }

    #[test]
    fn an_override_version_is_plain() {
        for version in ["0.19.0+x", "0.19.0-rc.1"] {
            let json = format!(
                r#"{{"apps": [], "news_sources": [{SOURCE}], "news_overrides": [{{"source": "vigilant-vole", "version": "{version}", "title": {{"en": "a", "nb": "b"}}, "text": {{"en": "a", "nb": "b"}}}}]}}"#
            );
            let err = parse_source(json.as_bytes()).unwrap_err();
            assert!(err.contains("must be plain"), "{version}: {err}");
        }
    }
}
