//! What an app card and an app page say and which buttons are live, from the state of the app.
//!
//! The views read only these models, so the rules (what is greyed out, which button is the main
//! one, what the progress says) are tested here without a window.

use hedgerow_backend::{AppCard, InstallSelection, OpEvent};
use hedgerow_catalog::{release_news_id, AppEntry, AppId, License, Localized, NewsItem, Theme};
use hedgerow_core::{AppStatus, Managed, Target, UnavailableReason};
use url::Url;

use crate::format;
use crate::i18n::{t, tf, Locale};

/// The text of a catalog entry in the language of the user.
pub fn pick(l: &Localized, locale: Locale) -> &str {
    match locale {
        Locale::Nb => &l.nb,
        Locale::En => &l.en,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryAction {
    Install,
    Update,
    Open,
}

/// How an app stands, which the view turns into the dot before the status text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Installed,
    UpdateAvailable,
    NotInstalled,
    ManagedByApp,
    ManagedByStore,
    Unavailable,
    Checking,
    /// The system could not say whether the app is installed.
    DetectionFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonModel {
    pub label: String,
    pub action: PrimaryAction,
    pub approved_update: Option<semver::Version>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgressModel {
    /// From 0 to 1; `None` is a line that has no end (checking, installing).
    pub fraction: Option<f32>,
    pub label: String,
}

/// What an operation on an app is doing, for the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity<'a> {
    /// The install or update that the backend reports.
    Op(&'a OpEvent),
    /// The uninstall, which the backend does not report step by step.
    Uninstalling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    Details,
    Website,
    Uninstall,
}

/// An entry of the "..." menu of a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub action: MenuAction,
    pub label: String,
    /// Drawn in the colour of a risky action.
    pub danger: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardModel {
    pub id: AppId,
    pub title: String,
    pub summary: String,
    pub chip: Chip,
    /// The status text, for example `Up to date · 0.5.0`.
    pub chip_label: String,
    pub primary: Option<ButtonModel>,
    /// Drawn dimmed: the app can not be had on this system.
    pub greyed: bool,
    /// Why the app is greyed out or can not be installed.
    pub note: Option<String>,
    pub progress: Option<ProgressModel>,
    pub menu: Vec<MenuItem>,
}

fn chip_for(status: &AppStatus, target: Option<Target>, locale: Locale) -> (Chip, String) {
    let versioned = |key: &str, unknown: &str, version: Option<&semver::Version>| match version {
        Some(v) => tf(locale, key, &[("version", &v.to_string())]),
        None => t(locale, unknown).to_string(),
    };
    match status {
        AppStatus::Unavailable(_) => (Chip::Unavailable, t(locale, "chip.unavailable").into()),
        AppStatus::NotInstalled => (Chip::NotInstalled, t(locale, "chip.not_installed").into()),
        AppStatus::Installed { version, managed } => match managed {
            Managed::ByLauncher => (
                Chip::Installed,
                versioned("chip.installed", "chip.installed_unknown", version.as_ref()),
            ),
            Managed::ByApp => (
                Chip::ManagedByApp,
                versioned(
                    "chip.managed_app",
                    "chip.managed_app_unknown",
                    version.as_ref(),
                ),
            ),
            Managed::ByStore => (
                Chip::ManagedByStore,
                if target == Some(Target::MacUniversal) {
                    versioned(
                        "chip.managed_store_mac",
                        "chip.managed_store_mac_unknown",
                        version.as_ref(),
                    )
                } else {
                    versioned(
                        "chip.managed_store",
                        "chip.managed_store_unknown",
                        version.as_ref(),
                    )
                },
            ),
        },
        AppStatus::UpdateAvailable { latest, .. } => (
            Chip::UpdateAvailable,
            tf(locale, "chip.update", &[("version", &latest.to_string())]),
        ),
        AppStatus::Checking => (Chip::Checking, t(locale, "chip.checking").into()),
        AppStatus::DetectionFailed => (
            Chip::DetectionFailed,
            t(locale, "chip.detection_failed").into(),
        ),
    }
}

fn platform_note(target: Option<Target>, locale: Locale) -> String {
    let key = match target {
        Some(Target::WindowsX64) => "note.platform_windows",
        Some(Target::MacUniversal) => "note.platform_mac",
        None => "note.platform_other",
    };
    t(locale, key).to_string()
}

fn progress_for(activity: Activity<'_>, locale: Locale) -> ProgressModel {
    match activity {
        Activity::Op(OpEvent::Downloading { received, total }) => {
            let label = match format::percent(*received, *total) {
                Some(p) => tf(
                    locale,
                    "progress.downloading",
                    &[("percent", &p.to_string())],
                ),
                None => t(locale, "progress.downloading_plain").to_string(),
            };
            ProgressModel {
                fraction: format::fraction(*received, *total),
                label,
            }
        }
        Activity::Op(OpEvent::Verifying) => ProgressModel {
            fraction: None,
            label: t(locale, "progress.verifying").into(),
        },
        Activity::Op(OpEvent::Installing) => ProgressModel {
            fraction: None,
            label: t(locale, "progress.installing").into(),
        },
        Activity::Uninstalling => ProgressModel {
            fraction: None,
            label: t(locale, "progress.uninstalling").into(),
        },
    }
}

/// The card of an app. `progress` is what the backend last said about an install of it.
pub fn card_model(
    card: &AppCard,
    target: Option<Target>,
    locale: Locale,
    progress: Option<&OpEvent>,
) -> CardModel {
    card_model_for(card, target, locale, progress.map(Activity::Op))
}

/// The same, for any [`Activity`] (also an uninstall).
pub fn card_model_for(
    card: &AppCard,
    target: Option<Target>,
    locale: Locale,
    activity: Option<Activity<'_>>,
) -> CardModel {
    let view = &card.view;
    let actions = view.actions;
    let (chip, chip_label) = chip_for(&view.status, target, locale);
    let busy = activity.is_some();
    let uninstalling = matches!(activity, Some(Activity::Uninstalling));

    let mut note = None;
    let mut greyed = false;
    match &view.status {
        AppStatus::Unavailable(reason) => {
            note = Some(match reason {
                UnavailableReason::Platform => platform_note(target, locale),
                UnavailableReason::LauncherTooOld { .. } => {
                    t(locale, "note.launcher_too_old").to_string()
                }
                UnavailableReason::LicenseRequired => t(locale, "note.license").to_string(),
            });
            // An app that is installed can still be opened: it is not dimmed.
            greyed = !actions.open;
        }
        AppStatus::DetectionFailed => note = Some(t(locale, "note.detection_failed").to_string()),
        AppStatus::NotInstalled if !actions.install => {
            note = Some(t(locale, "note.cannot_install_now").to_string());
        }
        _ => {}
    }

    let button = |action: PrimaryAction, key: &str, enabled: bool| ButtonModel {
        label: t(locale, key).to_string(),
        action,
        approved_update: match (&view.status, action) {
            (AppStatus::UpdateAvailable { latest, .. }, PrimaryAction::Update) => {
                Some(latest.clone())
            }
            _ => None,
        },
        enabled: enabled && !uninstalling,
    };
    let primary = match &view.status {
        AppStatus::NotInstalled => Some(button(
            PrimaryAction::Install,
            "action.install",
            actions.install && !busy,
        )),
        AppStatus::UpdateAvailable { .. } if actions.update => {
            Some(button(PrimaryAction::Update, "action.update", !busy))
        }
        // An update that can not be taken (an expired catalog) leaves the app to be opened.
        AppStatus::UpdateAvailable { .. } | AppStatus::Installed { .. } if actions.open => {
            Some(button(PrimaryAction::Open, "action.open", true))
        }
        AppStatus::Checking if actions.open => {
            Some(button(PrimaryAction::Open, "action.open", true))
        }
        AppStatus::Checking => Some(button(PrimaryAction::Install, "action.install", false)),
        AppStatus::Unavailable(_) if actions.open => {
            Some(button(PrimaryAction::Open, "action.open", true))
        }
        _ => None,
    };

    let mut menu = Vec::new();
    if actions.open && primary.as_ref().map(|p| p.action) != Some(PrimaryAction::Open) {
        menu.push(MenuItem {
            action: MenuAction::Open,
            label: t(locale, "action.open").into(),
            danger: false,
        });
    }
    menu.push(MenuItem {
        action: MenuAction::Details,
        label: t(locale, "menu.details").into(),
        danger: false,
    });
    menu.push(MenuItem {
        action: MenuAction::Website,
        label: t(locale, "menu.website").into(),
        danger: false,
    });
    if actions.uninstall && !busy {
        menu.push(MenuItem {
            action: MenuAction::Uninstall,
            label: t(locale, "menu.uninstall").into(),
            danger: true,
        });
    }

    CardModel {
        id: card.entry.id.clone(),
        title: card.entry.name.clone(),
        summary: pick(&card.entry.summary, locale).to_string(),
        chip,
        chip_label,
        primary,
        greyed,
        note,
        progress: activity.map(|a| progress_for(a, locale)),
        menu,
    }
}

/// The page of an app.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailModel {
    pub card: CardModel,
    pub description: String,
    /// The installed version, when there is one and it can be read.
    pub installed: Option<String>,
    /// The newest version the release offers, when it is known.
    pub latest: Option<String>,
    /// The pictures for the theme in use (the other theme's when there are none for it), with
    /// the text that names them for a screen reader.
    pub screenshots: Vec<(Url, String)>,
    pub can_uninstall: bool,
    /// The small labels under the name: status, systems, licence.
    pub badges: Vec<String>,
    /// The rows of the panel about the app (label, value).
    pub info_rows: Vec<(String, String)>,
    /// The newest news item of the catalog that is about this app, for the "What's new" section.
    pub whats_new: Option<WhatsNew>,
}

/// The "What's new" section of the page of an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsNew {
    /// When the news item was published (`2026-12-12`).
    pub date: String,
    pub title: String,
    pub text: String,
}

pub(crate) fn news_for_release(
    id: &AppId,
    version: &semver::Version,
    news: &[NewsItem],
    locale: Locale,
) -> Option<WhatsNew> {
    // Generated news uses the app's source ID and a plain release version.
    if !version.pre.is_empty() || !version.build.is_empty() {
        return None;
    }
    let news_id = release_news_id(id.as_str(), version);
    news.iter()
        .find(|item| item.id == news_id && item.app_id.as_ref() == Some(id))
        .map(|item| WhatsNew::from_item(item, locale))
}

impl DetailModel {
    /// Replace offer details with facts about the active installer. Before selection,
    /// the active transfer has no confirmed release metadata to display.
    pub fn show_active_install(
        &mut self,
        release: Option<&InstallSelection>,
        news: &[NewsItem],
        locale: Locale,
    ) {
        let version_label = t(locale, "detail.version");
        let size_label = t(locale, "detail.download_size");
        self.info_rows
            .retain(|(label, _)| label != version_label && label != size_label);
        if self.badges.first() == Some(&self.card.chip_label) {
            self.badges.remove(0);
        }
        self.installed = release
            .and_then(|r| r.installed.as_ref())
            .map(ToString::to_string);
        self.latest = release.map(|r| r.version.to_string());
        self.whats_new =
            release.and_then(|r| news_for_release(&self.card.id, &r.version, news, locale));
        if let Some(latest) = &self.latest {
            let value = self.installed.as_ref().map_or_else(
                || latest.clone(),
                |installed| {
                    tf(
                        locale,
                        "updates.versions",
                        &[("installed", installed), ("offered", latest)],
                    )
                },
            );
            self.info_rows.insert(0, (version_label.into(), value));
            if let Some(bytes) = release.and_then(|r| r.download_bytes) {
                self.info_rows.insert(
                    1,
                    (size_label.into(), download_size_label(Some(bytes), locale)),
                );
            }
        }
    }
}

impl WhatsNew {
    pub(crate) fn from_item(item: &NewsItem, locale: Locale) -> Self {
        Self {
            date: format::date_label(item.published_at),
            title: pick(&item.title, locale).to_string(),
            text: pick(&item.text, locale).to_string(),
        }
    }
}

/// The catalog's measured size applies only to this exact version and installer target.
pub fn catalog_download_bytes(
    entry: &AppEntry,
    offered: &semver::Version,
    target: Option<Target>,
) -> Option<u64> {
    if offered != &entry.latest_version {
        return None;
    }
    match target? {
        Target::WindowsX64 => entry.platforms.windows_x86_64.as_ref()?.download_bytes,
        Target::MacUniversal => entry.platforms.darwin_universal.as_ref()?.download_bytes,
    }
}

pub(crate) fn download_size_label(bytes: Option<u64>, locale: Locale) -> String {
    match bytes {
        Some(n) if n < 1024 => format!("{n} B"),
        Some(n) => format::bytes_label(n, locale),
        None => t(locale, "detail.unknown").to_string(),
    }
}

pub fn detail_model(
    card: &AppCard,
    target: Option<Target>,
    locale: Locale,
    dark: bool,
    progress: Option<&OpEvent>,
) -> DetailModel {
    detail_model_for(card, target, locale, dark, progress.map(Activity::Op), &[])
}

pub fn detail_model_for(
    card: &AppCard,
    target: Option<Target>,
    locale: Locale,
    dark: bool,
    activity: Option<Activity<'_>>,
    news: &[NewsItem],
) -> DetailModel {
    let model = card_model_for(card, target, locale, activity);
    let entry = &card.entry;
    let view = &card.view;

    let installed = match &view.status {
        AppStatus::Installed { version, .. } => version.as_ref().map(|v| v.to_string()),
        AppStatus::UpdateAvailable { installed, .. } => Some(installed.to_string()),
        _ => None,
    };
    let latest = view.latest.as_ref().map(|v| v.to_string());

    let wanted = if dark { Theme::Dark } else { Theme::Light };
    let pick_shots = |theme: Theme| -> Vec<(Url, String)> {
        entry
            .screenshots
            .iter()
            .filter(|s| s.theme == theme)
            .map(|s| (s.url.clone(), pick(&s.alt, locale).to_string()))
            .collect()
    };
    let mut screenshots = pick_shots(wanted);
    if screenshots.is_empty() {
        screenshots = pick_shots(if dark { Theme::Light } else { Theme::Dark });
    }

    let managed = match &view.status {
        AppStatus::Installed { managed, .. } => Some(*managed),
        _ => None,
    };
    let mac_store = target == Some(Target::MacUniversal);
    let mut badges = Vec::new();
    if model.chip != Chip::NotInstalled {
        badges.push(model.chip_label.clone());
    }
    let platforms = match (
        entry.platforms.darwin_universal.is_some(),
        entry.platforms.windows_x86_64.is_some(),
    ) {
        (true, true) => Some("badge.platforms_both"),
        (false, true) => Some("badge.platforms_windows"),
        (true, false) => Some("badge.platforms_mac"),
        (false, false) => None,
    };
    if let Some(key) = platforms {
        badges.push(t(locale, key).to_string());
    }
    let license = t(
        locale,
        match entry.license {
            License::Free => "badge.free",
            License::Required => "badge.license_required",
        },
    );
    // Ignore blank or malformed display metadata without changing the licence policy.
    let identifier = entry.license_id.as_deref().map(str::trim).filter(|id| {
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
    });
    badges.push(match identifier {
        Some(id) => format!("{license} · {id}"),
        None => license.to_string(),
    });

    let mut info_rows = Vec::new();
    let version_value = match (&installed, &latest) {
        (Some(i), Some(l)) if i == l => {
            Some(tf(locale, "detail.version_latest", &[("version", i)]))
        }
        (Some(i), Some(l)) if matches!(view.status, AppStatus::UpdateAvailable { .. }) => Some(tf(
            locale,
            "detail.version_update",
            &[("installed", i), ("latest", l)],
        )),
        (Some(i), _) => Some(i.clone()),
        (None, Some(l)) => Some(l.clone()),
        (None, None) => None,
    };
    if let Some(value) = version_value {
        info_rows.push((t(locale, "detail.version").to_string(), value));
    }
    if let Some(path) = &card.install_location {
        let location = path.to_string_lossy();
        if !location.trim().is_empty() {
            info_rows.push((t(locale, "detail.location").into(), location.into_owned()));
        }
    }
    let bytes = match activity {
        Some(Activity::Op(OpEvent::Downloading { total: Some(n), .. })) => Some(*n),
        _ => view
            .latest
            .as_ref()
            .and_then(|offered| catalog_download_bytes(entry, offered, target)),
    };
    info_rows.push((
        t(locale, "detail.download_size").into(),
        download_size_label(bytes, locale),
    ));
    if let Some(managed) = managed.or(match &view.status {
        AppStatus::UpdateAvailable { .. } => Some(Managed::ByLauncher),
        _ => None,
    }) {
        let key = match managed {
            Managed::ByLauncher => "detail.updated_by_launcher",
            Managed::ByApp => "detail.updated_by_app",
            Managed::ByStore if mac_store => "detail.updated_by_store_mac",
            Managed::ByStore => "detail.updated_by_store",
        };
        info_rows.push((
            t(locale, "detail.updated_by").to_string(),
            t(locale, key).to_string(),
        ));
    }
    info_rows.push((
        t(locale, "detail.publisher").to_string(),
        t(locale, "detail.publisher_value").to_string(),
    ));

    // The date is the one of the news item itself: the item does not say which version it is
    // about, so no version is put next to it.
    let whats_new = news
        .iter()
        .filter(|item| item.app_id.as_ref() == Some(&card.entry.id))
        .max_by_key(|item| item.published_at)
        .map(|item| WhatsNew::from_item(item, locale));

    DetailModel {
        whats_new,
        can_uninstall: view.actions.uninstall && activity.is_none(),
        description: pick(&entry.description, locale).to_string(),
        card: model,
        installed,
        latest,
        screenshots,
        badges,
        info_rows,
    }
}
