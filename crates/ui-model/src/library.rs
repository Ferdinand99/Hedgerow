//! Which apps the home page, the update page and the search show, and the bar of downloads.

use std::collections::HashSet;
use std::time::Duration;

use hedgerow_backend::{
    AppCard, AppUpdate, InstallSelection, LauncherState, OpErrorKind, OpEvent, UpdateCheckStatus,
};
use hedgerow_catalog::{AppId, Freshness, NewsItem};
use hedgerow_core::{AppStatus, Managed, Target};
use jiff::{tz::TimeZone, Timestamp, ZonedDateTime};

use crate::cards::{catalog_download_bytes, download_size_label, news_for_release, pick, WhatsNew};
use crate::format;
use crate::i18n::{t, tf, Locale};

/// The apps in the library of the user: those that are installed (also those that something else
/// looks after) and those that are being installed right now (`active`).
pub fn library<'a>(state: &'a LauncherState, active: &HashSet<AppId>) -> Vec<&'a AppCard> {
    state
        .apps
        .iter()
        .filter(|card| {
            card.view.actions.open
                || matches!(
                    card.view.status,
                    AppStatus::Installed { .. } | AppStatus::UpdateAvailable { .. }
                )
                || active.contains(&card.entry.id)
        })
        .collect()
}

/// The apps that have an update.
pub fn updates(state: &LauncherState) -> Vec<&AppCard> {
    state
        .apps
        .iter()
        .filter(|card| matches!(card.view.status, AppStatus::UpdateAvailable { .. }))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesStatus {
    Pending,
    Checking,
    Offline,
    Expired,
    ClockSuspect,
    CatalogRejected,
    Failed,
    Incomplete,
    NoInstalledApps,
    NoneManaged,
    UpToDate,
    Available,
}

impl UpdatesStatus {
    pub fn text(self, locale: Locale) -> &'static str {
        t(
            locale,
            match self {
                Self::Pending => "updates.pending",
                Self::Checking => "updates.checking",
                Self::Offline => "updates.offline",
                Self::Expired => "updates.expired",
                Self::ClockSuspect => "updates.clock",
                Self::CatalogRejected => "updates.rejected",
                Self::Failed => "updates.failed",
                Self::Incomplete => "updates.incomplete",
                Self::NoInstalledApps => "updates.no_installed",
                Self::NoneManaged => "updates.none_managed",
                Self::UpToDate => "updates.none",
                Self::Available => "updates.available",
            },
        )
    }
}

pub struct UpdatesModel<'a> {
    pub status: UpdatesStatus,
    pub apps: Vec<&'a AppCard>,
    pub managed_elsewhere: Vec<&'a AppCard>,
    pub last_success: Option<Timestamp>,
}

impl<'a> UpdatesModel<'a> {
    /// In-progress rows remain visible, but their disabled actions do not count toward the total.
    pub fn actionable_apps<'s>(
        &'s self,
        busy: &'s HashSet<AppId>,
    ) -> impl Iterator<Item = &'a AppCard> + 's {
        self.apps
            .iter()
            .copied()
            .filter(|app| !busy.contains(&app.entry.id))
    }

    pub fn summary(&self, busy: &HashSet<AppId>, target: Option<Target>) -> UpdateSummary {
        let mut count = 0;
        let mut bytes = Some(0u64);
        for app in self.actionable_apps(busy) {
            count += 1;
            bytes = bytes.and_then(|sum| sum.checked_add(update_download_bytes(app, target)?));
        }
        UpdateSummary {
            count,
            total_bytes: bytes.filter(|_| count != 0),
        }
    }

    pub fn approved_updates(&self, busy: &HashSet<AppId>) -> Vec<AppUpdate> {
        self.actionable_apps(busy)
            .filter_map(|app| match &app.view.status {
                AppStatus::UpdateAvailable { latest, .. } => Some(AppUpdate {
                    id: app.entry.id.clone(),
                    version: latest.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    pub fn last_success_text(&self, locale: Locale) -> Option<String> {
        let checked = ZonedDateTime::new(self.last_success?, TimeZone::system());
        let pattern = match locale {
            Locale::En => "%Y-%m-%d %H:%M",
            Locale::Nb => "%d.%m.%Y %H.%M",
        };
        let time = checked.strftime(pattern).to_string();
        Some(tf(locale, "updates.last_success", &[("time", &time)]))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateSummary {
    pub count: usize,
    pub total_bytes: Option<u64>,
}

impl UpdateSummary {
    pub fn text(self, locale: Locale) -> String {
        let count = if self.count == 1 {
            t(locale, "updates.ready_one").to_string()
        } else {
            tf(
                locale,
                "updates.ready_many",
                &[("count", &self.count.to_string())],
            )
        };
        match self.total_bytes {
            Some(bytes) => format!("{count} · {}", download_size_label(Some(bytes), locale)),
            None => count,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateRow {
    pub versions: Option<UpdateVersions>,
    pub download_size: Option<String>,
    pub whats_new: Option<WhatsNew>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateVersions {
    pub label: String,
    pub description: String,
}

fn versions(
    installed: &semver::Version,
    offered: &semver::Version,
    locale: Locale,
) -> UpdateVersions {
    UpdateVersions {
        label: format!("{installed} → {offered}"),
        description: tf(
            locale,
            "updates.versions",
            &[
                ("installed", &installed.to_string()),
                ("offered", &offered.to_string()),
            ],
        ),
    }
}

fn update_download_bytes(card: &AppCard, target: Option<Target>) -> Option<u64> {
    match &card.view.status {
        AppStatus::UpdateAvailable { latest, .. } => {
            catalog_download_bytes(&card.entry, latest, target)
        }
        _ => None,
    }
}

pub fn update_row(
    card: &AppCard,
    target: Option<Target>,
    news: &[NewsItem],
    locale: Locale,
) -> Option<UpdateRow> {
    let AppStatus::UpdateAvailable { installed, latest } = &card.view.status else {
        return None;
    };
    Some(UpdateRow {
        versions: Some(versions(installed, latest, locale)),
        download_size: Some(download_size_label(
            update_download_bytes(card, target),
            locale,
        )),
        whats_new: news_for_release(&card.entry.id, latest, news, locale),
    })
}

pub fn active_update_row(
    id: &AppId,
    release: Option<&InstallSelection>,
    news: &[NewsItem],
    locale: Locale,
) -> UpdateRow {
    let Some(release) = release else {
        return UpdateRow::default();
    };
    UpdateRow {
        versions: release
            .installed
            .as_ref()
            .map(|installed| versions(installed, &release.version, locale)),
        download_size: release
            .download_bytes
            .map(|bytes| download_size_label(Some(bytes), locale)),
        whats_new: news_for_release(id, &release.version, news, locale),
    }
}

/// The page, the menu count and the per-app dots use only current answers from the same check.
pub fn updates_status(
    state: Option<&LauncherState>,
    refreshing: bool,
    startup_failed: bool,
    now: Timestamp,
) -> UpdatesModel<'_> {
    use UpdateCheckStatus as Check;
    use UpdatesStatus as Status;

    let mut model = UpdatesModel {
        status: Status::Pending,
        apps: Vec::new(),
        managed_elsewhere: state
            .into_iter()
            .flat_map(|s| &s.apps)
            .filter(|card| {
                card.view.actions.open
                    && matches!(
                        card.view.status,
                        AppStatus::Installed {
                            managed: Managed::ByApp | Managed::ByStore,
                            ..
                        }
                    )
            })
            .collect(),
        last_success: state.and_then(|s| s.update_check.last_success),
    };
    if startup_failed {
        model.status = Status::Failed;
        return model;
    }
    if refreshing || state.is_some_and(|s| s.update_check.status == Check::Checking) {
        model.status = Status::Checking;
        return model;
    }
    let Some(state) = state else { return model };
    let check = &state.update_check;
    model.status =
        if matches!(
            check.status,
            Check::Failed(OpErrorKind::SignatureInvalid | OpErrorKind::CatalogInvalid)
        ) {
            Status::CatalogRejected
        } else if state.catalog.as_ref().is_some_and(|catalog| {
            catalog.freshness == Freshness::Expired || now > catalog.expires_at
        }) {
            Status::Expired
        } else if state
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.freshness == Freshness::ClockSuspect)
        {
            Status::ClockSuspect
        } else {
            match check.status {
                Check::Failed(OpErrorKind::Offline) => Status::Offline,
                Check::Failed(_) => Status::Failed,
                Check::Pending | Check::Checking => Status::Pending,
                Check::Complete | Check::Incomplete if state.catalog.is_none() => Status::Pending,
                Check::Complete | Check::Incomplete => {
                    model.apps = updates(state)
                        .into_iter()
                        .filter(|card| {
                            card.view.actions.update && check.checked.contains(&card.entry.id)
                        })
                        .collect();
                    if check.status == Check::Incomplete {
                        Status::Incomplete
                    } else if !model.apps.is_empty() {
                        Status::Available
                    } else if !check.checked.is_empty() {
                        Status::UpToDate
                    } else if state.apps.iter().any(|card| card.view.actions.open) {
                        Status::NoneManaged
                    } else {
                        Status::NoInstalledApps
                    }
                }
            }
        };
    model
}

/// The apps whose name or short text has what the user typed in it (upper and lower case do
/// not matter; an empty search keeps everything).
pub fn filter_apps<'a>(cards: Vec<&'a AppCard>, query: &str, locale: Locale) -> Vec<&'a AppCard> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return cards;
    }
    cards
        .into_iter()
        .filter(|card| {
            card.entry.name.to_lowercase().contains(&query)
                || pick(&card.entry.summary, locale)
                    .to_lowercase()
                    .contains(&query)
        })
        .collect()
}

/// The bar at the bottom of the window while something is downloaded or installed.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadBarModel {
    pub id: AppId,
    /// `Patient Partridge 0.4.0`.
    pub title: String,
    /// `18 of 29 MB · 12 s left`, or what the backend is doing now.
    pub detail: String,
    pub fraction: Option<f32>,
    /// Only a download can be stopped; once the file is checked and installed it can not.
    pub can_cancel: bool,
}

impl DownloadBarModel {
    pub fn new(
        id: &AppId,
        name: &str,
        release: Option<&InstallSelection>,
        event: &OpEvent,
        eta: Option<Duration>,
        locale: Locale,
    ) -> DownloadBarModel {
        let title = match release {
            Some(release) => format!("{name} {}", release.version),
            None => name.to_string(),
        };
        let (detail, fraction, can_cancel) = match event {
            OpEvent::Downloading { received, total } => {
                let mut detail = format::progress_sizes(*received, *total, locale);
                if let Some(eta) = eta {
                    detail = format!("{detail} · {}", format::time_left_label(eta, locale));
                }
                (detail, format::fraction(*received, *total), true)
            }
            OpEvent::Verifying => (t(locale, "progress.verifying").to_string(), None, false),
            OpEvent::Installing => (t(locale, "progress.installing").to_string(), None, false),
        };
        DownloadBarModel {
            id: id.clone(),
            title,
            detail,
            fraction,
            can_cancel,
        }
    }
}
