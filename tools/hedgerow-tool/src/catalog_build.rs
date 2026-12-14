//! `catalog build`: the catalog from the source file and the releases of the apps.
//!
//! For every app of the source the tool fetches `latest.json`, takes the version from it and (unless
//! told not to) downloads the installers for the platforms the app declares and checks them against
//! the app's own key, with the same code as the launcher. Then it sets `seq`, `generated_at` and
//! `expires_at`, and runs the rules of the catalog format on exactly the bytes it is about to write.
//! One app that fails stops the whole run: nothing is written, and the file that was there stays.
//!
//! The sequence number is `max(now as unix seconds, previous seq + 1)`. It follows the clock, so
//! it rises with every build and stays below the ceiling that the format sets (generation time
//! plus seven days); a previous catalog with a number above that ceiling makes the build fail
//! instead of passing the number on.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use hedgerow_catalog::{
    parse_and_validate, AppEntry, Catalog, NewsItem, MAX_LIFETIME, SCHEMA_VERSION,
};
use hedgerow_core::{
    parse_latest, select_asset_for_arch, ArtifactKind, NetError, PlatformAsset, Target,
};
use jiff::Timestamp;
use semver::Version;
use serde::Deserialize;
use url::Url;

use crate::fetch::Fetcher;
use crate::news;
use crate::source::{parse_source, SourceApp};

pub struct BuildOptions {
    pub source: PathBuf,
    pub out: PathBuf,
    pub now: Option<String>,
    pub previous: Option<String>,
    pub artifacts: bool,
}

/// What is read of the previous catalog: the sequence number and the news items (which are not
/// trusted any further than being checked again before they are used).
#[derive(Deserialize)]
struct Previous {
    seq: u64,
    #[serde(default)]
    news: Vec<serde_json::Value>,
}

pub async fn build(options: BuildOptions) -> Result<(), String> {
    let now = match &options.now {
        Some(text) => Timestamp::from_str(text)
            .map_err(|e| format!("--now {text:?} is not an RFC 3339 time: {e}"))?,
        None => Timestamp::now(),
    };
    // Whole seconds: `generated_at` then reads like `seq`, which is in seconds.
    let now = Timestamp::from_second(now.as_second()).map_err(|e| format!("--now: {e}"))?;
    let now_unix =
        u64::try_from(now.as_second()).map_err(|_| "--now is before 1970".to_string())?;
    let expires_at = now
        .checked_add(MAX_LIFETIME)
        .map_err(|e| format!("--now is too far ahead: {e}"))?;

    let source_bytes = std::fs::read(&options.source)
        .map_err(|e| format!("the source {}: {e}", options.source.display()))?;
    let source = parse_source(&source_bytes)?;

    let fetcher = Fetcher::new()?;
    let previous = match &options.previous {
        Some(location) => read_previous(&fetcher, location).await?,
        None => None,
    };
    let seq = previous
        .as_ref()
        .map_or(now_unix, |p| now_unix.max(p.seq.saturating_add(1)));
    // The news items of the previous catalog that can be read; the others are not used.
    let previous_news: Vec<NewsItem> = previous
        .map(|p| {
            p.news
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect()
        })
        .unwrap_or_default();

    let mut apps = Vec::new();
    for app in source.apps {
        let id = app.id.to_string();
        let entry = build_app(&fetcher, app, options.artifacts)
            .await
            .map_err(|e| format!("app {id}: {e}"))?;
        eprintln!("app {id}: version {}", entry.latest_version);
        apps.push(entry);
    }

    // The news: what is written by hand and what the news sources make of the releases.
    let app_ids: std::collections::HashSet<&str> = apps.iter().map(|a| a.id.as_str()).collect();
    let manual_news = source.news.into_iter().map(Into::into).collect();
    let news = news::build_news(
        &fetcher,
        &source.news_sources,
        &source.news_overrides,
        manual_news,
        &previous_news,
        now,
        &app_ids,
    )
    .await?;

    let catalog = Catalog {
        schema: SCHEMA_VERSION,
        seq,
        generated_at: now,
        expires_at,
        revoked_key_ids: source.revoked_key_ids,
        apps,
        news,
    };
    let mut bytes = serde_json::to_vec_pretty(&catalog).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    // The rules of the format, on the bytes that are written.
    parse_and_validate(&bytes).map_err(|e| e.to_string())?;
    write_atomically(&options.out, &bytes)?;
    println!(
        "wrote {} (seq {}, {} app(s), expires {})",
        options.out.display(),
        catalog.seq,
        catalog.apps.len(),
        catalog.expires_at
    );
    Ok(())
}

/// The sequence number and the news of the previous catalog: from a file, or from an address (the published
/// catalog). An address that answers "not found" means that nothing has been published yet.
async fn read_previous(fetcher: &Fetcher, location: &str) -> Result<Option<Previous>, String> {
    let bytes = if location.contains("://") {
        let url = Url::parse(location).map_err(|e| format!("--previous {location:?}: {e}"))?;
        match fetcher.published_catalog(&url).await {
            Ok(bytes) => bytes,
            Err(NetError::Status(404)) => {
                eprintln!("note: no catalog is published at {location} yet; the clock sets seq");
                return Ok(None);
            }
            Err(e) => return Err(format!("the previous catalog {location}: {e}")),
        }
    } else {
        std::fs::read(location).map_err(|e| format!("the previous catalog {location}: {e}"))?
    };
    let previous: Previous = serde_json::from_slice(&bytes)
        .map_err(|e| format!("the previous catalog {location} has no sequence number: {e}"))?;
    Ok(Some(previous))
}

async fn build_app(
    fetcher: &Fetcher,
    mut app: SourceApp,
    with_artifacts: bool,
) -> Result<AppEntry, String> {
    let bytes = fetcher
        .latest_json(&app.latest_json_url)
        .await
        .map_err(|e| {
            format!(
                "latest.json ({}): {}",
                app.latest_json_url,
                fetcher.explain(&app.latest_json_url, &e)
            )
        })?;
    let manifest = parse_latest(&bytes).map_err(|e| e.to_string())?;
    let version = manifest.version.clone();
    // Compared by precedence, like the launcher does, so build metadata makes no difference.
    if version.cmp_precedence(&app.min_version) == std::cmp::Ordering::Less {
        return Err(format!(
            "latest.json offers {version}, which is below min_version {}",
            app.min_version
        ));
    }
    // Every platform the app declares needs a file in the release, also when the installers are
    // not downloaded (the pull-request check of the hub repository).
    let mut platforms = Vec::new();
    if app.platforms.windows_x86_64.is_some() {
        platforms.push((Target::WindowsX64, ArtifactKind::NsisSetup, "Windows"));
    }
    if app.platforms.darwin_universal.is_some() {
        platforms.push((Target::MacUniversal, ArtifactKind::AppTarGz, "macOS"));
    }
    for (target, kind, label) in platforms {
        // The empty architecture: only a universal build counts for macOS, so the result does
        // not depend on the machine the catalog is built on.
        let asset = select_asset_for_arch(&manifest, target, "")
            .map_err(|e| format!("the release {version} has no file for {label}: {e}"))?;
        // Only report a size measured on the verified release, never a source hint.
        let bytes = if with_artifacts {
            Some(check_artifact(fetcher, &app, asset, &version, kind, label).await?)
        } else {
            None
        };
        match target {
            Target::WindowsX64 => {
                app.platforms
                    .windows_x86_64
                    .as_mut()
                    .unwrap()
                    .download_bytes = bytes
            }
            Target::MacUniversal => {
                app.platforms
                    .darwin_universal
                    .as_mut()
                    .unwrap()
                    .download_bytes = bytes
            }
        }
    }
    Ok(app.into_entry(version))
}

/// Downloads the installer for one platform and checks it against the key of the app, the signed
/// file name and the version that `latest.json` announces.
async fn check_artifact(
    fetcher: &Fetcher,
    app: &SourceApp,
    asset: &PlatformAsset,
    version: &Version,
    kind: ArtifactKind,
    label: &str,
) -> Result<u64, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("a temporary folder: {e}"))?;
    let file = dir.path().join("download");
    fetcher.download(&asset.url, &file).await.map_err(|e| {
        format!(
            "the {label} file {}: {}",
            asset.url,
            fetcher.explain(&asset.url, &e)
        )
    })?;
    let mut verified =
        hedgerow_core::verify_artifact(&file, &asset.signature, &app.update_pubkey, version, kind)
            .map_err(|e| format!("the {label} file {} is not accepted: {e}", asset.url))?;
    eprintln!(
        "app {}: {label} file {} is signed",
        app.id,
        verified.file_name()
    );
    // The file is closed before the folder is removed (Windows will not remove an open file).
    verified
        .reader()
        .and_then(|file| file.metadata())
        .map(|m| m.len())
        .map_err(|e| format!("the size of the {label} file: {e}"))
}

/// Writes through a temporary file in the same folder, so a failure leaves the old file as it was.
fn write_atomically(out: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let fail = |e: std::io::Error| format!("{}: {e}", out.display());
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(fail)?;
    file.write_all(bytes).map_err(fail)?;
    file.as_file().sync_all().map_err(fail)?;
    file.persist(out).map_err(|e| fail(e.error))?;
    Ok(())
}
