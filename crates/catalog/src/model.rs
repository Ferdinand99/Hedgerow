//! The types of the catalog, as they are written in `catalog.json`.
//!
//! Types that have a format rule of their own (`AppId`, `Url`, `Version`, `Timestamp`) refuse a
//! wrong value when the JSON is read, so a value of the type is a valid one. The rules between
//! fields (hosts, ranges, uniqueness) are in `validate.rs`. Unknown JSON fields are ignored on
//! purpose: a field added later must not break launchers that are already installed.

use std::fmt;

use jiff::Timestamp;
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

/// The catalog. Only [`crate::parse_and_validate`] and [`crate::load_verified`] make one from
/// bytes that were checked; deserializing it directly skips the rules of the format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    /// Rises with every catalog that is built; a lower one than seen before is a rollback.
    pub seq: u64,
    pub generated_at: Timestamp,
    pub expires_at: Timestamp,
    /// Key ids (16 hex digits) that must not be trusted any more.
    #[serde(default)]
    pub revoked_key_ids: Vec<String>,
    pub apps: Vec<AppEntry>,
    /// News items for the launcher's carousel, shown newest first. They may be about any
    /// Hedgerow app, also one that the launcher does not install. At most [`MAX_NEWS_ITEMS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<NewsItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: AppId,
    pub name: String,
    pub summary: Localized,
    pub description: Localized,
    pub icon_url: Url,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    pub homepage: Url,
    /// The `latest.json` of the app's releases.
    pub latest_json_url: Url,
    /// The minisign public key (base64 of the key file, as in `tauri.conf.json`) that the app's
    /// release files must be signed with.
    pub update_pubkey: String,
    pub latest_version: Version,
    /// Versions below this are never offered.
    pub min_version: Version,
    pub min_launcher_version: Version,
    pub platforms: Platforms,
    pub license: License,
    /// Optional software licence identifier for display only, independent of access policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_id: Option<String>,
    #[serde(default)]
    pub features: Vec<Feature>,
    /// A drawing of the app for the launcher, one per theme. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub illustration: Option<Illustration>,
}

/// The illustration of an app in both themes. The names say which theme the file is for, not
/// the colour of the lines: `light` has dark strokes (for the light theme) and `dark` has light
/// strokes (for the dark theme).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Illustration {
    pub light: Url,
    pub dark: Url,
}

/// The most news items a catalog may carry.
pub const MAX_NEWS_ITEMS: usize = 12;

/// An item of the news carousel of the launcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewsItem {
    /// `a-z`, `0-9` and `-`, 1 to 40 characters; unique among the items.
    pub id: String,
    /// The display name of the app the news is about, 1 to 40 characters (such as "Vigilant
    /// Vole"). The app need not be one that the launcher installs.
    pub app_name: String,
    /// The catalog entry the item belongs to, when it has one; it must exist in `apps`. The
    /// launcher opens that app's page for the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<AppId>,
    /// 1 to 60 characters in each language.
    pub title: Localized,
    /// 1 to 160 characters in each language.
    pub text: Localized,
    /// When the news was published; not after `generated_at` of the catalog.
    pub published_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub illustration: Option<Illustration>,
    /// Where the launcher opens the item in the browser when it has no `app_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Url>,
}

/// The ID for generated news about a plain release version. The source part is shortened to
/// meet the catalog limit.
pub fn release_news_id(source: &str, version: &Version) -> String {
    let tail = format!("{}-{}-{}", version.major, version.minor, version.patch);
    let room = 40usize.saturating_sub(tail.len() + 1);
    let head: String = source.chars().take(room).collect();
    format!("{}-{tail}", head.trim_end_matches('-'))
}

/// The identifier of an app: lowercase letters, digits and dashes, 1 to 40 characters. It is
/// safe to use as a file name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AppId(String);

/// A string that is not an [`AppId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidAppId;

impl fmt::Display for InvalidAppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "an app id is 1 to 40 characters of a-z, 0-9 and -")
    }
}

impl std::error::Error for InvalidAppId {}

impl AppId {
    pub fn new(id: impl Into<String>) -> Result<AppId, InvalidAppId> {
        let id = id.into();
        let ok = (1..=40).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if ok {
            Ok(AppId(id))
        } else {
            Err(InvalidAppId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AppId {
    type Error = InvalidAppId;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        AppId::new(value)
    }
}

impl From<AppId> for String {
    fn from(id: AppId) -> String {
        id.0
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A text in both languages of the launcher. Both must be filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Localized {
    pub en: String,
    pub nb: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    pub url: Url,
    pub alt: Localized,
    pub theme: Theme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Platforms {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_x86_64: Option<WindowsTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub darwin_universal: Option<MacTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsTarget {
    /// Verified installer size for the catalog's latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_bytes: Option<u64>,
    pub display_name: String,
    /// The file name of the program inside its install folder.
    pub exe_name: String,
    /// The package family name, when the app is also offered as an MSIX package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msix_family: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacTarget {
    /// Verified installer size for the catalog's latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_bytes: Option<u64>,
    pub bundle_id: String,
    /// The name of the app bundle, such as `Nimble Newt.app`.
    pub app_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum License {
    Free,
    Required,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feature {
    pub id: String,
    pub license: License,
}

/// The id of a minisign key: eight bytes, written as 16 hex digits in the order minisign shows
/// them (`minisign public key E7620F1842B4E81F`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId([u8; 8]);

impl KeyId {
    /// From the eight bytes as they are stored in key and signature files.
    pub(crate) fn from_file_bytes(bytes: &[u8]) -> Option<KeyId> {
        let bytes: [u8; 8] = bytes.try_into().ok()?;
        Some(KeyId(bytes))
    }

    /// From 16 hex digits, in either case.
    pub fn from_hex(text: &str) -> Option<KeyId> {
        if text.len() != 16 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut bytes = [0u8; 8];
        for (i, chunk) in text.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(chunk).ok()?;
            // The file order is the reverse of the written order.
            bytes[7 - i] = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(KeyId(bytes))
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0.iter().rev() {
            write!(f, "{byte:02X}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({self})")
    }
}
