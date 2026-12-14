//! Which apps the home page, the update page and the search show, and the bar of downloads.

use std::collections::HashSet;
use std::time::Duration;

use hedgerow_backend::{AppCard, LauncherState, OpEvent};
use hedgerow_catalog::AppId;
use hedgerow_core::AppStatus;

use crate::cards::pick;
use crate::format;
use crate::i18n::{t, Locale};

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
