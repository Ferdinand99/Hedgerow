//! Builders of apps and states for the tests of the view models.
#![allow(dead_code)]

use std::path::PathBuf;

use hedgerow_backend::{AppCard, CatalogInfo, CatalogSource, LauncherState};
use hedgerow_catalog::{AppEntry, Freshness, NewsItem};
use hedgerow_core::{app_view, ArtifactError, InstallKind, Installation, Managed, Offer, Target};
use semver::Version;
use serde_json::json;

pub fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

/// An app in the catalog, with a build for the systems asked for.
pub fn entry(id: &str, name: &str, windows: bool, mac: bool) -> AppEntry {
    let mut platforms = serde_json::Map::new();
    if windows {
        platforms.insert(
            "windows_x86_64".into(),
            json!({"display_name": name, "exe_name": format!("{id}.exe")}),
        );
    }
    if mac {
        platforms.insert(
            "darwin_universal".into(),
            json!({"bundle_id": format!("net.example.{id}"), "app_name": format!("{name}.app")}),
        );
    }
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "summary": {"en": format!("The {name} summary"), "nb": format!("Kort om {name}")},
        "description": {"en": format!("The {name} description"), "nb": format!("Beskrivelse av {name}")},
        "icon_url": format!("https://hedgerow.tools/catalog/v1/icons/{id}.png"),
        "screenshots": [
            {"url": format!("https://hedgerow.tools/catalog/v1/shots/{id}-light.png"),
             "alt": {"en": "Light window", "nb": "Lyst vindu"}, "theme": "light"},
            {"url": format!("https://hedgerow.tools/catalog/v1/shots/{id}-dark.png"),
             "alt": {"en": "Dark window", "nb": "Mørkt vindu"}, "theme": "dark"}
        ],
        "homepage": format!("https://hedgerow.tools/{id}/"),
        "latest_json_url": format!("https://github.com/Ferdinand99/{name}/releases/latest/download/latest.json"),
        "update_pubkey": "key",
        "latest_version": "1.0.0",
        "min_version": "0.1.0",
        "min_launcher_version": "0.1.0",
        "platforms": platforms,
        "license": "free"
    }))
    .unwrap()
}

pub fn installation(version: Option<&str>, managed: Managed) -> Installation {
    Installation {
        kind: InstallKind::NsisUser,
        managed,
        version: version.map(ver),
        location: PathBuf::from("C:/Apps/x"),
    }
}

/// The card of an app, made by the same rules as the backend (`app_view`).
pub fn card_with(
    entry: AppEntry,
    target: Option<Target>,
    inst: Option<Installation>,
    offer: Option<Result<Offer, ArtifactError>>,
    freshness: Freshness,
) -> AppCard {
    let view = app_view(
        &entry,
        target,
        inst.as_ref(),
        offer.as_ref(),
        freshness,
        &ver("1.0.0"),
    );
    AppCard {
        entry,
        view,
        icon: None,
        install_location: inst.map(|x| x.location),
    }
}

pub const WIN: Option<Target> = Some(Target::WindowsX64);

pub fn not_installed(id: &str, name: &str) -> AppCard {
    card_with(
        entry(id, name, true, true),
        WIN,
        None,
        Some(Ok(Offer::Available(ver("1.0.0")))),
        Freshness::Fresh,
    )
}

pub fn installed(id: &str, name: &str, version: &str) -> AppCard {
    card_with(
        entry(id, name, true, true),
        WIN,
        Some(installation(Some(version), Managed::ByLauncher)),
        Some(Ok(Offer::UpToDate)),
        Freshness::Fresh,
    )
}

pub fn updatable(id: &str, name: &str) -> AppCard {
    card_with(
        entry(id, name, true, true),
        WIN,
        Some(installation(Some("0.5.0"), Managed::ByLauncher)),
        Some(Ok(Offer::Available(ver("0.6.0")))),
        Freshness::Fresh,
    )
}

pub fn catalog_info(freshness: Freshness, source: CatalogSource) -> CatalogInfo {
    CatalogInfo {
        seq: 5,
        generated_at: "2026-12-13T00:00:00Z".parse().unwrap(),
        expires_at: "2027-01-12T00:00:00Z".parse().unwrap(),
        freshness,
        source,
        last_error: None,
    }
}

pub fn state(apps: Vec<AppCard>, news: Vec<NewsItem>) -> LauncherState {
    LauncherState {
        catalog: Some(catalog_info(Freshness::Fresh, CatalogSource::Network)),
        update_check: hedgerow_backend::UpdateCheck {
            generation: 1,
            status: hedgerow_backend::UpdateCheckStatus::Complete,
            checked: apps
                .iter()
                .filter(|app| {
                    matches!(
                        app.view.status,
                        hedgerow_core::AppStatus::Installed {
                            managed: Managed::ByLauncher,
                            version: Some(_),
                        } | hedgerow_core::AppStatus::UpdateAvailable { .. }
                    )
                })
                .map(|app| app.entry.id.clone())
                .collect(),
            last_success: None,
        },
        apps,
        target: WIN,
        launcher_version: ver("1.0.0"),
        news,
    }
}

pub fn news_item(id: &str, app_name: &str, app_id: Option<&str>, published: &str) -> NewsItem {
    serde_json::from_value(json!({
        "id": id,
        "app_name": app_name,
        "app_id": app_id,
        "title": {"en": format!("{app_name} news"), "nb": format!("{app_name} nytt")},
        "text": {"en": "English text", "nb": "Norsk tekst"},
        "published_at": published,
    }))
    .unwrap()
}
