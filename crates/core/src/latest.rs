//! `latest.json`, the file with which the Hedgerow apps announce their newest release.
//!
//! The apps are Tauri apps and publish the file in the format of the Tauri updater (tauri-action
//! writes it): a version, notes, a date, and one entry per system with the address of the file
//! and its signature. This module reads that format, picks the entry for this system and decides
//! whether the offer may be taken. Nothing here is trusted: the file is plain JSON from GitHub,
//! and what it points to is only used after [`crate::verify_artifact`] has checked it against the
//! key of the app.

use std::collections::{BTreeMap, BTreeSet};

use semver::Version;
use serde::Deserialize;
use url::Url;

use crate::artifact::ArtifactError;

/// The largest `latest.json` that is read.
pub const MAX_LATEST_BYTES: usize = 1 << 20;
/// The longest signature (base64) that is accepted in an entry.
const MAX_SIGNATURE_CHARS: usize = 4096;

/// A system the launcher can install for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    WindowsX64,
    MacUniversal,
}

/// The system the program runs on, if the launcher supports it.
pub fn current_target() -> Option<Target> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(Target::WindowsX64)
    } else if cfg!(target_os = "macos") {
        Some(Target::MacUniversal)
    } else {
        None
    }
}

/// What `latest.json` says.
#[derive(Debug, Clone, PartialEq)]
pub struct LatestManifest {
    pub version: Version,
    pub notes: String,
    pub pub_date: Option<String>,
    /// The entries that can be used, by the key that Tauri gives them (`windows-x86_64-nsis`,
    /// `darwin-universal`, ...). An entry with an address that is not `https`, an address that is
    /// not an address, or a signature that is too long is left out.
    pub platforms: BTreeMap<String, PlatformAsset>,
    /// Entries with a usable URL but a missing, empty or oversized signature.
    pub invalid_signatures: BTreeSet<String>,
}

/// One file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformAsset {
    /// The signature file, base64 as Tauri writes it into `latest.json`.
    pub signature: String,
    pub url: Url,
}

#[derive(Deserialize)]
struct Raw {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    platforms: BTreeMap<String, serde_json::Value>,
}

/// Reads a `latest.json`. Fields that are not known are ignored. An entry for a system that
/// cannot be used is dropped and does not spoil the others.
pub fn parse_latest(bytes: &[u8]) -> Result<LatestManifest, ArtifactError> {
    if bytes.len() > MAX_LATEST_BYTES {
        return Err(ArtifactError::BadManifest(
            "latest.json is too large".into(),
        ));
    }
    let raw: Raw =
        serde_json::from_slice(bytes).map_err(|e| ArtifactError::BadManifest(e.to_string()))?;
    let version_text = raw.version.strip_prefix('v').unwrap_or(&raw.version);
    let version: Version = version_text
        .parse()
        .map_err(|e| ArtifactError::BadManifest(format!("version: {e}")))?;
    let mut platforms = BTreeMap::new();
    let mut invalid_signatures = BTreeSet::new();
    for (key, value) in raw.platforms {
        let Some(url) = value
            .get("url")
            .and_then(|value| value.as_str())
            .and_then(|url| Url::parse(url).ok())
            .filter(|url| url.scheme() == "https")
        else {
            continue;
        };
        match value.get("signature").and_then(|value| value.as_str()) {
            Some(signature) if !signature.is_empty() && signature.len() <= MAX_SIGNATURE_CHARS => {
                platforms.insert(
                    key,
                    PlatformAsset {
                        signature: signature.to_owned(),
                        url,
                    },
                );
            }
            _ => {
                invalid_signatures.insert(key);
            }
        }
    }
    Ok(LatestManifest {
        version,
        notes: raw.notes.unwrap_or_default(),
        pub_date: raw.pub_date,
        platforms,
        invalid_signatures,
    })
}

/// The entry for this system. Only the installers are looked at: on Windows the NSIS setup, on
/// macOS the `.app.tar.gz`. Which kind of file an entry really points to is not decided here
/// but by the signed file name ([`crate::verify_artifact`]).
pub fn select_asset(m: &LatestManifest, t: Target) -> Result<&PlatformAsset, ArtifactError> {
    select_asset_for_arch(m, t, std::env::consts::ARCH)
}

/// [`select_asset`] for a given processor architecture (`aarch64` or `x86_64`), which only
/// matters on macOS when an app has no universal build.
pub fn select_asset_for_arch<'a>(
    m: &'a LatestManifest,
    t: Target,
    arch: &str,
) -> Result<&'a PlatformAsset, ArtifactError> {
    select_asset_entry_for_arch(m, t, arch).map(|(_, asset)| asset)
}

/// Selects the installer and retains the manifest key that identified it.
pub fn select_asset_entry_for_arch<'a>(
    m: &'a LatestManifest,
    t: Target,
    arch: &str,
) -> Result<(&'static str, &'a PlatformAsset), ArtifactError> {
    let keys = match t {
        Target::WindowsX64 => vec!["windows-x86_64-nsis", "windows-x86_64"],
        Target::MacUniversal => {
            let mut keys = vec!["darwin-universal"];
            match arch {
                "aarch64" => keys.push("darwin-aarch64"),
                "x86_64" => keys.push("darwin-x86_64"),
                _ => {}
            }
            keys
        }
    };
    for key in keys {
        if m.invalid_signatures.contains(key) {
            return Err(ArtifactError::BadSignatureEncoding);
        }
        if let Some(asset) = m.platforms.get(key) {
            return Ok((key, asset));
        }
    }
    Err(ArtifactError::NoAssetForPlatform)
}

/// What an acceptable offer means for the installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// The installed version is the offered one.
    UpToDate,
    /// The offered version is newer than the installed one, or nothing is installed.
    Available(Version),
}

/// Decides whether the offer of `latest.json` may be taken.
///
/// An offer below `min_version` (the oldest version the catalog accepts) is refused. An offer
/// older than the installed version is a downgrade and is refused, which also keeps an old copy
/// of `latest.json` from taking the launcher back to an older release. Versions are compared by
/// precedence, so build metadata (`+build`) makes no version newer.
pub fn check_offer(
    m: &LatestManifest,
    min_version: &Version,
    installed: Option<&Version>,
) -> Result<Offer, ArtifactError> {
    use std::cmp::Ordering;
    let offered = &m.version;
    if offered.cmp_precedence(min_version) == Ordering::Less {
        return Err(ArtifactError::BelowMinVersion {
            offered: offered.clone(),
            min: min_version.clone(),
        });
    }
    match installed {
        None => Ok(Offer::Available(offered.clone())),
        Some(installed) => match offered.cmp_precedence(installed) {
            Ordering::Less => Err(ArtifactError::Downgrade {
                offered: offered.clone(),
                installed: installed.clone(),
            }),
            Ordering::Equal => Ok(Offer::UpToDate),
            Ordering::Greater => Ok(Offer::Available(offered.clone())),
        },
    }
}
