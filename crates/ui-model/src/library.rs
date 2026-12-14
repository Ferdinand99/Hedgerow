//! Which apps the home page, the update page and the search show, and the bar of downloads.

use std::collections::HashSet;
use std::time::Duration;

use hedgerow_backend::{AppCard, LauncherState, OpErrorKind, OpEvent, UpdateCheckStatus};
use hedgerow_catalog::{AppId, Freshness};
use hedgerow_core::AppStatus;
use jiff::{tz::TimeZone, Timestamp, ZonedDateTime};

use crate::cards::pick;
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
    pub last_success: Option<Timestamp>,
}

impl UpdatesModel<'_> {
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
        card: &AppCard,
        event: &OpEvent,
        eta: Option<Duration>,
        locale: Locale,
    ) -> DownloadBarModel {
        let title = match &card.view.latest {
            Some(version) => format!("{} {version}", card.entry.name),
            None => card.entry.name.clone(),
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
            id: card.entry.id.clone(),
            title,
            detail,
            fraction,
            can_cancel,
        }
    }
}
