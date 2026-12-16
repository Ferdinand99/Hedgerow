//! Demo mode: a fake backend with scenarios, to look at the window (and photograph it in CI)
//! without a network, a catalog or installed apps. `HEDGEROW_DEMO=<scenario>` picks one:
//!
//! - `catalog`: a library with an app that has an update, news from the family, other apps
//! - `overview`: the Updates page with two offers, download sizes, and an externally managed app
//! - `queue`: two offers to queue, with the second app needing a retry the first time
//! - `queue-partial`: one app updated and one waiting for a retry, ready to photograph
//! - `repair-confirmed`, `repair-uncertain`: macOS recovery details with two verification outcomes
//! - `installing`: an update downloading at 62 %, with the bar at the bottom
//! - `carousel`: eight news slides
//! - `empty`: nothing installed and no news (the welcome banner)
//! - `expired`, `clock`, `offline`: the three banners about the catalog
//! - `running`: the sheet that asks the user to close an app that runs
//! - `uninstall`: the question before an app is removed
//! - `error`: a message after a failed install
//! - `startfail`: the backend could not be started (the banner with Try again)
//! - `update`: a new version of Hedgerow is on offer (the pill in the side menu); `update-notes`
//!   has the release notes open, `update-downloading` and `update-ready` are the next steps,
//!   `update-failed` a download that failed, `update-move` a program that can not replace itself
//!   where it is, and `update-uptodate` the answer to "Check for updates" (best on the settings
//!   page). In the demo the buttons walk through the steps, and "Restart" closes the window.
//!
//! `HEDGEROW_DEMO_PAGE` (`home`, `apps`, `updates`, `settings`, `app:<id>`) and
//! `HEDGEROW_DEMO_VIEW` (`grid`, `list`) choose what is shown. Debug builds only; the program
//! refuses to be built in release with this feature.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hedgerow_backend::{
    AppCard, AppUpdate, BackendHandle, CatalogInfo, CatalogSource, Command, Event,
    InstallSelection, LauncherState, OpError, OpErrorKind, OpEvent, QueueItem, QueueItemStatus,
    RepairDisposition, RepairNotice, SelfUpdateState, UpdateQueue, HEDGEROW_ILLUSTRATION_URL,
};
use hedgerow_catalog::{AppEntry, AppId, Freshness, NewsItem};
use hedgerow_core::{app_view, AppStatus, InstallKind, Installation, Managed, Offer, Target};
use hedgerow_ui_model::cards::catalog_download_bytes;
use jiff::Timestamp;
use semver::Version;
use serde_json::json;
use url::Url;

/// The release notes of the update that the demo offers (also what the sheet of `update-notes`
/// shows).
pub const SELF_NOTES: &str = "New in this version\n\n- The side menu shows when a new version of Hedgerow is out.\n- Updates are checked against the signature of the release before anything is replaced.\n- Release notes can be read before updating.\n\nFixed\n\n- The window no longer flickers when the catalog is fetched again.";

/// The version that the demo offers.
const SELF_VERSION: &str = "1.2.0";

/// What the demo asks of the window besides the backend.
pub struct DemoRequest {
    pub scenario: String,
    pub page: Option<String>,
    pub list_view: bool,
}

/// The scenario asked for in the environment, if the demo is on.
pub fn requested() -> Option<DemoRequest> {
    let scenario = std::env::var("HEDGEROW_DEMO")
        .ok()
        .filter(|s| !s.is_empty())?;
    let scenario = if scenario == "downloading" {
        "installing".to_string()
    } else {
        scenario
    };
    let page = std::env::var("HEDGEROW_DEMO_PAGE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| match scenario.as_str() {
            "overview" | "queue" | "queue-partial" => Some("updates".into()),
            "repair-confirmed" | "repair-uncertain" => Some("app:nimble-newt".into()),
            _ => None,
        });
    Some(DemoRequest {
        scenario,
        page,
        list_view: std::env::var("HEDGEROW_DEMO_VIEW").as_deref() == Ok("list"),
    })
}

fn version(text: &str) -> Version {
    text.parse().expect("a version in the demo")
}

// ---- the pictures ----------------------------------------------------------------------------

fn icon_svg(from: &str, to: &str, glyph: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{from}"/><stop offset="1" stop-color="{to}"/></linearGradient></defs><rect width="96" height="96" rx="22" fill="url(#g)"/><path d="{glyph}" stroke="#ffffff" stroke-width="7" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    )
}

fn screenshot_svg(dark: bool, accent: &str) -> String {
    let (bg, bar, side, line, text) = if dark {
        ("#1b1b1f", "#26262b", "#202025", "#34343b", "#8e8e96")
    } else {
        ("#ffffff", "#ececf0", "#f4f4f7", "#dcdce2", "#9a9aa3")
    };
    let mut lines = String::new();
    for i in 0..12 {
        let width = 380 + (i * 97) % 420;
        lines.push_str(&format!(
            r#"<rect x="330" y="{}" width="{width}" height="12" rx="6" fill="{text}" opacity="0.55"/>"#,
            150 + i * 38
        ));
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 800"><rect width="1280" height="800" fill="{bg}"/><rect width="1280" height="56" fill="{bar}"/><circle cx="28" cy="28" r="7" fill="#ff5f57"/><circle cx="52" cy="28" r="7" fill="#febc2e"/><circle cx="76" cy="28" r="7" fill="#28c840"/><rect x="0" y="56" width="280" height="744" fill="{side}"/><rect x="0" y="56" width="280" height="1" fill="{line}"/><rect x="24" y="92" width="150" height="14" rx="7" fill="{accent}"/><rect x="24" y="132" width="200" height="12" rx="6" fill="{text}" opacity="0.5"/><rect x="24" y="168" width="170" height="12" rx="6" fill="{text}" opacity="0.5"/><rect x="24" y="204" width="210" height="12" rx="6" fill="{text}" opacity="0.5"/><rect x="330" y="92" width="260" height="22" rx="8" fill="{accent}" opacity="0.85"/>{lines}</svg>"##
    )
}

/// A drawing in dark green strokes, for the paper of the news banner.
fn illustration_svg(variant: u32) -> String {
    let leaf = |x: f32, y: f32, r: f32| {
        format!(
            r##"<path d="M{x} {y} q{a} -{b} {c} -{d} q-{e} {f} -{c} {d}z" fill="none" stroke="#2f5f35" stroke-width="3" stroke-linejoin="round"/>"##,
            a = r * 0.6,
            b = r * 0.2,
            c = r,
            d = r * 0.5,
            e = r * 0.1,
            f = r * 0.35,
        )
    };
    let mut leaves = String::new();
    for i in 0..9 {
        let x = 70.0 + i as f32 * 44.0;
        let y = 250.0 - ((i + variant) % 4) as f32 * 18.0;
        leaves.push_str(&leaf(x, y, 30.0 + (i % 3) as f32 * 6.0));
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 320"><path d="M20 290 C 120 250, 200 300, 300 262 S 440 280, 460 270" fill="none" stroke="#2f5f35" stroke-width="3" stroke-linecap="round"/><path d="M40 270 C 60 200, 110 150, 170 150 C 230 150, 250 110, 300 120 C 360 130, 380 190, 430 200" fill="none" stroke="#2f5f35" stroke-width="3" stroke-linecap="round"/>{leaves}<circle cx="{cx}" cy="96" r="22" fill="none" stroke="#2f5f35" stroke-width="3"/><path d="M{bx} 96 l24 -6 l-8 14z" fill="none" stroke="#2f5f35" stroke-width="3" stroke-linejoin="round"/></svg>"##,
        cx = 200 + variant * 12,
        bx = 222 + variant * 12,
    )
}

/// Writes the pictures of the demo and tells the window about them.
fn send_pictures(dir: &Path, events: &async_channel::Sender<Event>, apps: &[Demo]) {
    let _ = std::fs::create_dir_all(dir);
    let put = |url: &str, svg: String, name: &str| {
        let path: PathBuf = dir.join(name);
        if std::fs::write(&path, svg).is_ok() {
            if let Ok(url) = Url::parse(url) {
                let _ = events.try_send(Event::ImageReady { url, path });
            }
        }
    };
    for app in apps {
        put(
            &app.icon_url(),
            icon_svg(app.from, app.to, app.glyph),
            &format!("{}-icon.svg", app.id),
        );
        put(
            &app.shot_url(false),
            screenshot_svg(false, app.from),
            &format!("{}-light.svg", app.id),
        );
        put(
            &app.shot_url(true),
            screenshot_svg(true, app.to),
            &format!("{}-dark.svg", app.id),
        );
    }
    for variant in 0..8u32 {
        put(
            &format!("https://hedgerow.tools/assets/demo/news-{variant}.svg"),
            illustration_svg(variant),
            &format!("news-{variant}.svg"),
        );
    }
    put(HEDGEROW_ILLUSTRATION_URL, illustration_svg(3), "hedge.svg");
}

// ---- the apps --------------------------------------------------------------------------------

struct Demo {
    id: &'static str,
    name: &'static str,
    summary: (&'static str, &'static str),
    description: (&'static str, &'static str),
    from: &'static str,
    to: &'static str,
    glyph: &'static str,
    /// The system the app has a build for: `win`, `mac` or `both`.
    builds: &'static str,
    /// What is installed, and who looks after it.
    installed: Option<(&'static str, Managed)>,
    latest: &'static str,
}

impl Demo {
    fn icon_url(&self) -> String {
        format!("https://hedgerow.tools/assets/demo/{}-icon.svg", self.id)
    }

    fn shot_url(&self, dark: bool) -> String {
        format!(
            "https://hedgerow.tools/assets/demo/{}-{}.svg",
            self.id,
            if dark { "dark" } else { "light" }
        )
    }

    fn entry(&self) -> AppEntry {
        let mut platforms = serde_json::Map::new();
        if self.builds != "mac" {
            platforms.insert(
                "windows_x86_64".into(),
                json!({"display_name": self.name, "exe_name": format!("{}.exe", self.id)}),
            );
        }
        if self.builds != "win" {
            platforms.insert(
                "darwin_universal".into(),
                json!({"bundle_id": format!("net.example.{}", self.id), "app_name": format!("{}.app", self.name)}),
            );
        }
        serde_json::from_value(json!({
            "id": self.id,
            "name": self.name,
            "summary": {"en": self.summary.0, "nb": self.summary.1},
            "description": {"en": self.description.0, "nb": self.description.1},
            "icon_url": self.icon_url(),
            "screenshots": [
                {"url": self.shot_url(false), "alt": {"en": format!("{} in the light theme", self.name), "nb": format!("{} i lyst tema", self.name)}, "theme": "light"},
                {"url": self.shot_url(true), "alt": {"en": format!("{} in the dark theme", self.name), "nb": format!("{} i mørkt tema", self.name)}, "theme": "dark"}
            ],
            "homepage": format!("https://hedgerow.tools/{}/", self.id),
            "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
            "update_pubkey": "demo",
            "latest_version": self.latest,
            "min_version": "0.1.0",
            "min_launcher_version": "0.0.0",
            "platforms": platforms,
            "license": "free"
        }))
        .expect("a demo app entry")
    }
}

const APPS: &[Demo] = &[
    Demo {
        id: "nimble-newt",
        name: "Nimble Newt",
        summary: (
            "A fast, modern text editor with the simplicity of Notepad++.",
            "En rask, moderne tekstredigerer med enkelheten til Notepad++.",
        ),
        description: (
            "Nimble Newt opens instantly, remembers your tabs and keeps out of the way. Compare a tab with the saved version and follow the editorconfig of the project.",
            "Nimble Newt åpner umiddelbart, husker fanene dine og holder seg unna. Sammenlign en fane med den lagrede versjonen og følg .editorconfig i prosjektet.",
        ),
        from: "#3f7d45",
        to: "#8cc084",
        glyph: "M28 66 L28 30 L68 66 L68 30",
        builds: "both",
        installed: Some(("0.5.0", Managed::ByLauncher)),
        latest: "0.5.0",
    },
    Demo {
        id: "patient-partridge",
        name: "Patient Partridge",
        summary: (
            "A calm PDF reader with annotations.",
            "En rolig PDF-leser med merknader.",
        ),
        description: (
            "Read, highlight and comment on PDF files without a subscription, an account or anything leaving your computer.",
            "Les, marker og kommenter PDF-filer uten abonnement, konto eller noe som forlater maskinen din.",
        ),
        from: "#b4642a",
        to: "#e0a35c",
        glyph: "M34 68 L34 28 L56 28 Q70 28 70 42 Q70 56 56 56 L34 56",
        builds: "both",
        installed: Some(("0.3.2", Managed::ByLauncher)),
        latest: "0.4.0",
    },
    Demo {
        id: "vigilant-vole",
        name: "Vigilant Vole",
        summary: (
            "Uptime monitoring that you host yourself.",
            "Oppetidsovervåking som du driver selv.",
        ),
        description: (
            "Watches your sites and services and tells you when something is down.",
            "Passer på nettsteder og tjenester og sier fra når noe er nede.",
        ),
        from: "#35607f",
        to: "#7fb0d4",
        glyph: "M24 52 L38 52 L46 32 L58 70 L66 52 L74 52",
        builds: "both",
        installed: None,
        latest: "0.19.0",
    },
    Demo {
        id: "wise-wren",
        name: "Wise Wren",
        summary: (
            "Keeps the containers on your server up to date.",
            "Holder containerne på serveren din oppdatert.",
        ),
        description: (
            "Shows which containers have a new image and updates them when you say so.",
            "Viser hvilke containere som har nytt bilde og oppdaterer dem når du sier fra.",
        ),
        from: "#6b4f8a",
        to: "#b49ad0",
        glyph: "M30 36 L42 66 L48 46 L54 66 L66 36",
        builds: "both",
        installed: Some(("1.2.0", Managed::ByApp)),
        latest: "1.2.0",
    },
    Demo {
        id: "mac-only-demo",
        name: "Keen Kestrel",
        summary: (
            "Errors and analytics, without the tracking.",
            "Feil og statistikk, uten sporing.",
        ),
        description: (
            "Collects the errors of your apps and counts visits without cookies.",
            "Samler feilene i appene dine og teller besøk uten informasjonskapsler.",
        ),
        from: "#8a3f3f",
        to: "#d98b8b",
        glyph: "M28 62 L48 32 L68 62 M38 52 L58 52",
        // Has a build for the system that the screenshot job does not run on.
        builds: "other",
        installed: None,
        latest: "0.2.0",
    },
];

/// The target the demo pretends to run on; the same as the real one when there is one.
fn target() -> Option<Target> {
    hedgerow_core::current_target().or(Some(Target::WindowsX64))
}

fn demo_installation(demo: &Demo, entry: &AppEntry, scenario: &str) -> Option<Installation> {
    if scenario == "empty" {
        return None;
    }
    let (installed_version, managed) = demo.installed?;
    let (kind, location) = if demo_repair_disposition(scenario).is_some() {
        let mac = entry.platforms.darwin_universal.as_ref()?;
        // This is a macOS display path even on a Windows screenshot runner.
        (
            InstallKind::MacApp,
            PathBuf::from(format!("/Applications/{}", mac.app_name)),
        )
    } else {
        let kind = if managed == Managed::ByApp {
            InstallKind::Msi
        } else {
            InstallKind::NsisUser
        };
        (kind, PathBuf::from("C:/Apps"))
    };
    Some(Installation {
        kind,
        managed,
        version: Some(version(installed_version)),
        location,
    })
}

fn app_cards(target: Option<Target>, fresh: Freshness, scenario: &str) -> Vec<AppCard> {
    let launcher = version("1.0.0");
    APPS.iter()
        .map(|demo| {
            // "other": a build for the system that this is not.
            let mut entry = demo.entry();
            if demo.builds == "other" {
                let (keep_windows, keep_mac) = match target {
                    Some(Target::MacUniversal) => (true, false),
                    _ => (false, true),
                };
                let mut shown = serde_json::to_value(&entry).expect("an entry as JSON");
                let platforms = shown["platforms"].as_object_mut().expect("platforms");
                platforms.clear();
                if keep_windows {
                    platforms.insert(
                        "windows_x86_64".into(),
                        json!({"display_name": demo.name, "exe_name": "x.exe"}),
                    );
                }
                if keep_mac {
                    platforms.insert(
                        "darwin_universal".into(),
                        json!({"bundle_id": "net.example.x", "app_name": "X.app"}),
                    );
                }
                entry = serde_json::from_value(shown).expect("an entry");
            }
            let inst = demo_installation(demo, &entry, scenario);
            if matches!(scenario, "overview" | "queue") {
                let sizes = match demo.id {
                    "nimble-newt" => {
                        entry.latest_version = version("0.5.1");
                        Some((9, 12))
                    }
                    "patient-partridge" => Some((15, 18)),
                    _ => None,
                };
                if let Some((windows_mib, mac_mib)) = sizes {
                    if let Some(windows) = &mut entry.platforms.windows_x86_64 {
                        windows.download_bytes = Some(windows_mib * 1024 * 1024);
                    }
                    if let Some(mac) = &mut entry.platforms.darwin_universal {
                        mac.download_bytes = Some(mac_mib * 1024 * 1024);
                    }
                }
            }
            if scenario == "installing" && demo.id == "patient-partridge" {
                if let Some(windows) = &mut entry.platforms.windows_x86_64 {
                    windows.download_bytes = Some(29 * 1024 * 1024);
                }
                if let Some(mac) = &mut entry.platforms.darwin_universal {
                    mac.download_bytes = Some(29 * 1024 * 1024);
                }
            }
            let offer = Some(Ok(Offer::Available(entry.latest_version.clone())));
            let view = app_view(
                &entry,
                target,
                inst.as_ref(),
                offer.as_ref(),
                fresh,
                &launcher,
            );
            AppCard {
                entry,
                view,
                icon: None,
                install_location: inst.map(|x| x.location),
            }
        })
        .collect()
}

/// One news item of the demo: id, app name, app id, title (en, nb) and text (en, nb).
type NewsRow = (
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

fn news(scenario: &str) -> Vec<NewsItem> {
    let items: &[NewsRow] = &[
        (
            "patient-partridge-0-4-0",
            "Patient Partridge",
            Some("patient-partridge"),
            "Annotations in Patient Partridge",
            "Merknader i Patient Partridge",
            "Highlight text and add comments to PDF files.",
            "Marker tekst og legg til kommentarer i PDF-filer.",
        ),
        (
            "vv-menu",
            "Vigilant Vole",
            None,
            "A new side menu in Vigilant Vole",
            "Ny sidemeny i Vigilant Vole",
            "Pages in the style of the other Hedgerow apps.",
            "Sider i samme stil som de andre Hedgerow-appene.",
        ),
        (
            "ff-share",
            "Faithful Ferret",
            None,
            "Share single items in Faithful Ferret",
            "Del enkeltoppføringer i Faithful Ferret",
            "Share one item between accounts without sharing the vault.",
            "Del én oppføring mellom kontoer uten å dele hvelvet.",
        ),
        (
            "kk-reports",
            "Keen Kestrel",
            None,
            "Weekly reports in Keen Kestrel",
            "Ukerapporter i Keen Kestrel",
            "A short summary of errors and visits every Monday.",
            "En kort oppsummering av feil og besøk hver mandag.",
        ),
        (
            "ww-batch",
            "Wise Wren",
            None,
            "Update many containers at once",
            "Oppdater mange containere samtidig",
            "Pick the containers and update them in one go.",
            "Velg containerne og oppdater dem i ett grep.",
        ),
        (
            "pf-timer",
            "Punctual Puffin",
            None,
            "A timer that follows you",
            "En timer som følger deg",
            "Start the timer on one computer and stop it on another.",
            "Start timeren på én maskin og stopp den på en annen.",
        ),
        (
            "mm-start",
            "Mindful Magpie",
            None,
            "Your start page, your way",
            "Startsiden din, på din måte",
            "Arrange the links and widgets you use every day.",
            "Ordne lenkene og widgetene du bruker hver dag.",
        ),
        (
            "pp-pigeon",
            "Postal Pigeon",
            None,
            "Notifications for all apps",
            "Varsler for alle appene",
            "One relay for the notifications of every Hedgerow app.",
            "Ett relé for varslene fra alle Hedgerow-appene.",
        ),
    ];
    let count = match scenario {
        "empty" => 0,
        "carousel" => items.len(),
        _ => 3,
    };
    let mut published: Vec<NewsItem> = items
        .iter()
        .take(count)
        .enumerate()
        .map(
            |(i, (id, app, app_id, title_en, title_nb, text_en, text_nb))| {
                let mut item = json!({
                    "id": id,
                    "app_name": app,
                    "title": {"en": title_en, "nb": title_nb},
                    "text": {"en": text_en, "nb": text_nb},
                    "published_at": format!("2026-12-{:02}T10:00:00Z", 12 - i),
                    "illustration": {
                        "light": format!("https://hedgerow.tools/assets/demo/news-{i}.svg"),
                        "dark": format!("https://hedgerow.tools/assets/demo/news-{i}.svg")
                    }
                });
                match app_id {
                    Some(app_id) => item["app_id"] = json!(app_id),
                    None => item["link"] = json!(format!("https://hedgerow.tools/{id}/")),
                }
                serde_json::from_value(item).expect("a demo news item")
            },
        )
        .collect();
    if matches!(scenario, "overview" | "queue") {
        published.insert(0, serde_json::from_value(json!({
            "id": "nimble-newt-0-5-1",
            "app_name": "Nimble Newt",
            "app_id": "nimble-newt",
            "title": {"en": "Faster search", "nb": "Raskere søk"},
            "text": {"en": "Results appear sooner when you search in large files.", "nb": "Treffene vises raskere når du søker i store filer."},
            "published_at": "2026-12-13T10:00:00Z"
        })).expect("a demo news item"));
    }
    published
}

pub(crate) fn clock() -> Timestamp {
    "2026-12-14T14:05:00Z".parse().expect("a demo time")
}

fn demo_repair_disposition(scenario: &str) -> Option<RepairDisposition> {
    match scenario {
        "repair-confirmed" => Some(RepairDisposition::OriginalRetained),
        "repair-uncertain" => Some(RepairDisposition::Uncertain),
        _ => None,
    }
}

fn demo_repair_notice(scenario: &str) -> Option<RepairNotice> {
    Some(RepairNotice {
        disposition: demo_repair_disposition(scenario)?,
        location: Some("/Applications/.hedgerow-repair-demo".into()),
    })
}

fn state(scenario: &str, checked_at: Timestamp) -> LauncherState {
    let target = if demo_repair_disposition(scenario).is_some() {
        Some(Target::MacUniversal)
    } else {
        target()
    };
    let (freshness, source, last_error) = match scenario {
        "expired" => (
            Freshness::Expired,
            CatalogSource::Cache,
            Some(OpErrorKind::Offline),
        ),
        "clock" => (Freshness::ClockSuspect, CatalogSource::Network, None),
        "offline" => (
            Freshness::Fresh,
            CatalogSource::Cache,
            Some(OpErrorKind::Offline),
        ),
        _ => (Freshness::Fresh, CatalogSource::Network, None),
    };
    let mut apps = app_cards(target, freshness, scenario);
    // The list of installed apps does not carry the picture paths here: the window gets them
    // by `ImageReady`.
    for card in &mut apps {
        card.icon = None;
    }
    LauncherState {
        update_check: hedgerow_backend::UpdateCheck {
            generation: 1,
            status: last_error.map_or(
                hedgerow_backend::UpdateCheckStatus::Complete,
                hedgerow_backend::UpdateCheckStatus::Failed,
            ),
            checked: apps
                .iter()
                .filter(|app| app.view.actions.update || app.view.actions.uninstall)
                .map(|app| app.entry.id.clone())
                .collect(),
            last_success: (freshness == Freshness::Fresh && last_error.is_none())
                .then_some(checked_at),
        },
        catalog: Some(CatalogInfo {
            seq: 42,
            generated_at: "2026-12-13T04:17:00Z".parse().expect("a time"),
            expires_at: "2027-01-11T04:17:00Z".parse().expect("a time"),
            freshness,
            source,
            last_error,
        }),
        apps,
        target,
        launcher_version: version("1.0.0"),
        news: news(scenario),
    }
}

/// What the backend says about the update of Hedgerow in a scenario of the demo.
fn self_update_events(scenario: &str) -> Vec<SelfUpdateState> {
    let available = SelfUpdateState::Available {
        version: version(SELF_VERSION),
        notes: SELF_NOTES.to_string(),
    };
    let downloading = SelfUpdateState::Downloading {
        received: 18 * 1024 * 1024,
        total: Some(29 * 1024 * 1024),
    };
    match scenario {
        "update-downloading" => vec![available, downloading],
        "update-ready" => vec![available, downloading, SelfUpdateState::Ready],
        "update-failed" => vec![
            available,
            downloading,
            SelfUpdateState::Failed(OpErrorKind::Offline),
        ],
        "update-move" => vec![available, SelfUpdateState::Failed(OpErrorKind::NotWritable)],
        "update-uptodate" => vec![SelfUpdateState::UpToDate],
        _ => vec![available],
    }
}

/// What the scenario `startfail` says went wrong.
pub fn start_failure() -> OpError {
    OpError::new(OpErrorKind::PermissionDenied, "demo")
}

/// Starts the fake backend of a scenario. It answers a few commands the way the real one does
/// (an install runs through its steps, the rest is ignored).
pub fn start(scenario: &str) -> BackendHandle {
    let (commands, command_rx) = async_channel::unbounded::<Command>();
    let (event_tx, events) = async_channel::unbounded::<Event>();
    let scenario = scenario.to_string();
    std::thread::Builder::new()
        .name("hedgerow-demo".into())
        .spawn(move || {
            let dir = std::env::temp_dir().join(format!("hedgerow-demo-{}", std::process::id()));
            let initial_check = "2026-12-14T13:55:00Z".parse().expect("a demo time");
            let fixture = if scenario == "queue-partial" {
                "queue"
            } else {
                &scenario
            };
            let mut current = state(fixture, initial_check);
            let mut queue = if scenario == "queue-partial" {
                DemoQueue::partial(&mut current)
            } else {
                DemoQueue::default()
            };
            let _ = event_tx.try_send(Event::State(current.clone()));
            if !queue.state.items.is_empty() {
                queue.publish(&event_tx);
            }
            send_pictures(&dir, &event_tx, APPS);
            let pp = hedgerow_catalog::AppId::new("patient-partridge").expect("an id");
            let nn = hedgerow_catalog::AppId::new("nimble-newt").expect("an id");
            let recovery = demo_repair_notice(&scenario);
            let send_recovery = || {
                let _ = event_tx.try_send(Event::RepairNotice {
                    id: nn.clone(),
                    result: Ok(recovery.clone()),
                });
            };
            if recovery.is_some() {
                send_recovery();
            }
            let mut launcher_state = SelfUpdateState::Idle;
            let self_events = |launcher_state: &mut SelfUpdateState, state: SelfUpdateState| {
                *launcher_state = state.clone();
                let _ = event_tx.try_send(Event::SelfUpdate(state));
            };
            match scenario.as_str() {
                "installing" => {
                    let selected = announce_demo_release(&current, &pp, &event_tx);
                    let _ = event_tx.try_send(Event::Progress {
                        id: pp.clone(),
                        ev: demo_download(selected.as_ref(), 62),
                    });
                }
                "running" => {
                    let _ = event_tx.try_send(Event::Failed {
                        id: Some(nn.clone()),
                        err: OpError::new(OpErrorKind::AppRunning, "demo"),
                    });
                }
                "error" => {
                    let _ = event_tx.try_send(Event::Failed {
                        id: Some(pp),
                        err: OpError::new(OpErrorKind::SignatureInvalid, "demo"),
                    });
                }
                other if other.starts_with("update") => {
                    for event in self_update_events(other) {
                        self_events(&mut launcher_state, event);
                    }
                }
                _ => {}
            }
            // Keep accepting commands while a queued app is working, especially Stop.
            loop {
                let command = if queue.state.active {
                    queue.advance(&mut current, &event_tx);
                    match command_rx.try_recv() {
                        Ok(command) => command,
                        Err(async_channel::TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                        Err(async_channel::TryRecvError::Closed) => break,
                    }
                } else {
                    let Ok(command) = command_rx.recv_blocking() else {
                        break;
                    };
                    command
                };
                if queue.state.active
                    && matches!(command, Command::InstallSelfUpdate | Command::Relaunch)
                {
                    let state = launcher_state.clone();
                    let _ = event_tx.try_send(Event::SelfUpdateRejected {
                        kind: OpErrorKind::Busy,
                        state,
                    });
                    continue;
                }
                if queue.command(&command, &event_tx) {
                    continue;
                }
                match &command {
                    Command::QuickOpen { id, request } => {
                        let result = if current
                            .apps
                            .iter()
                            .any(|app| app.entry.id == *id && app.view.actions.open)
                        {
                            let _ = event_tx.try_send(Event::AppOpened(id.clone()));
                            Ok(())
                        } else {
                            Err(OpError::new(
                                OpErrorKind::NotAvailable,
                                "the demo app is not installed",
                            ))
                        };
                        let _ = event_tx.try_send(Event::QuickOpenFinished {
                            id: id.clone(),
                            request: *request,
                            result,
                        });
                        continue;
                    }
                    Command::Open(id) => {
                        if current
                            .apps
                            .iter()
                            .any(|app| app.entry.id == *id && app.view.actions.open)
                        {
                            let _ = event_tx.try_send(Event::AppOpened(id.clone()));
                        }
                        continue;
                    }
                    Command::ObserveRepairNotice(id)
                    | Command::CheckRepairNotice(id)
                    | Command::RevealRepairNotice(id)
                        if id == &nn && recovery.is_some() =>
                    {
                        send_recovery();
                        continue;
                    }
                    Command::RecoverWindowsRepair(id) => {
                        let _ = event_tx.try_send(Event::RepairRecoveryAbsent(id.clone()));
                        continue;
                    }
                    Command::Repair(update) => {
                        let _ = event_tx.try_send(Event::Failed {
                            id: Some(update.id.clone()),
                            err: OpError::new(
                                OpErrorKind::RepairUnavailable,
                                "the demo has no signed repair payload",
                            ),
                        });
                        continue;
                    }
                    Command::Refresh => {
                        current.update_check.generation += 1;
                        let mut checking = current.clone();
                        checking.update_check.status =
                            hedgerow_backend::UpdateCheckStatus::Checking;
                        let _ = event_tx.try_send(Event::State(checking));
                        let _ = event_tx.try_send(Event::RefreshHandled);
                        std::thread::sleep(Duration::from_millis(350));
                        if current.update_check.last_success.is_some() {
                            current.update_check.last_success = Some(clock());
                        }
                        let _ = event_tx.try_send(Event::State(current.clone()));
                    }
                    Command::CheckSelfUpdate { .. } => {
                        self_events(&mut launcher_state, SelfUpdateState::Checking);
                        std::thread::sleep(Duration::from_millis(1200));
                        self_events(&mut launcher_state, SelfUpdateState::UpToDate);
                    }
                    Command::InstallSelfUpdate => {
                        for step in 1..=10u64 {
                            self_events(
                                &mut launcher_state,
                                SelfUpdateState::Downloading {
                                    received: step * 3 * 1024 * 1024,
                                    total: Some(30 * 1024 * 1024),
                                },
                            );
                            std::thread::sleep(Duration::from_millis(300));
                        }
                        self_events(&mut launcher_state, SelfUpdateState::Installing);
                        std::thread::sleep(Duration::from_millis(800));
                        self_events(&mut launcher_state, SelfUpdateState::Ready);
                    }
                    Command::Relaunch => {
                        self_events(&mut launcher_state, SelfUpdateState::Relaunching);
                    }
                    _ => {}
                }
                if let Command::Update(update) = &command {
                    let offered = current.apps.iter().any(|card| {
                        card.entry.id == update.id
                            && matches!(&card.view.status, AppStatus::UpdateAvailable { latest, .. }
                                if latest == &update.version)
                    });
                    if !offered {
                        let _ = event_tx.try_send(Event::AppOfferChanged(update.id.clone()));
                        continue;
                    }
                }
                if let Command::Install(id) | Command::Update(AppUpdate { id, .. }) = command {
                    let selected = announce_demo_release(&current, &id, &event_tx);
                    for step in 1..=10u64 {
                        let _ = event_tx.try_send(Event::Progress {
                            id: id.clone(),
                            ev: demo_download(selected.as_ref(), step * 10),
                        });
                        std::thread::sleep(Duration::from_millis(400));
                    }
                    let _ = event_tx.try_send(Event::Progress {
                        id: id.clone(),
                        ev: OpEvent::Verifying,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    let _ = event_tx.try_send(Event::Progress {
                        id: id.clone(),
                        ev: OpEvent::Installing,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    if matches!(fixture, "overview" | "queue") {
                        complete_overview_update(&mut current, &id);
                        let _ = event_tx.try_send(Event::State(current.clone()));
                        if let Some(release) = selected {
                            if queue.state.resolve_individual_update(&id, &release.version) {
                                queue.publish(&event_tx);
                            }
                        }
                    }
                    let _ = event_tx.try_send(Event::Done { id });
                }
            }
        })
        .expect("the thread of the demo");
    BackendHandle { commands, events }
}

#[derive(Default)]
struct DemoQueue {
    state: UpdateQueue,
    finishes: Option<Instant>,
    partridge_failed: bool,
}

impl DemoQueue {
    fn partial(current: &mut LauncherState) -> Self {
        let items = hedgerow_ui_model::updates_status(Some(current), false, false, clock())
            .approved_updates(&Default::default())
            .into_iter()
            .map(|update| {
                let status = if update.id.as_str() == "patient-partridge" {
                    QueueItemStatus::Failed(OpErrorKind::AppRunning)
                } else {
                    complete_overview_update(current, &update.id);
                    QueueItemStatus::Updated
                };
                QueueItem { update, status }
            })
            .collect();
        Self {
            state: UpdateQueue {
                items,
                ..UpdateQueue::default()
            },
            partridge_failed: true,
            ..Self::default()
        }
    }

    fn publish(&self, tx: &async_channel::Sender<Event>) {
        let _ = tx.try_send(Event::UpdateQueue(self.state.clone()));
    }

    fn command(&mut self, command: &Command, tx: &async_channel::Sender<Event>) -> bool {
        use QueueItemStatus as Status;
        match command {
            Command::StartUpdates(_) | Command::StartInstalls(_) | Command::RetryUpdates
                if self.state.active =>
            {
                let _ = tx.try_send(Event::UpdateQueueRejected(OpErrorKind::Busy));
                return true;
            }
            Command::StartUpdates(_) | Command::StartInstalls(_) => {
                let updates = match command {
                    Command::StartUpdates(updates) => updates.clone(),
                    Command::StartInstalls(apps) => apps
                        .iter()
                        .map(|approval| approval.update.clone())
                        .collect(),
                    _ => unreachable!(),
                };
                self.state.new_installs = matches!(command, Command::StartInstalls(_));
                self.state.items = updates
                    .into_iter()
                    .map(|update: AppUpdate| QueueItem {
                        update,
                        status: Status::Waiting,
                    })
                    .collect();
            }
            Command::RetryUpdates => {
                for row in &mut self.state.items {
                    if row.status.can_retry() {
                        row.status = Status::Waiting;
                    }
                }
            }
            Command::StopUpdates => {
                if self.state.active {
                    self.state.stopping = true;
                    for row in &mut self.state.items {
                        if row.status == Status::Waiting {
                            row.status = Status::Stopped;
                        }
                    }
                    self.publish(tx);
                }
                return true;
            }
            Command::QuickOpen { id, request } if self.state.active => {
                let _ = tx.try_send(Event::QuickOpenFinished {
                    id: id.clone(),
                    request: *request,
                    result: Err(OpError::new(OpErrorKind::Busy, "the demo queue is running")),
                });
                return true;
            }
            Command::Install(id)
            | Command::Repair(AppUpdate { id, .. })
            | Command::Update(AppUpdate { id, .. })
            | Command::Uninstall(id)
            | Command::Open(id)
                if self.state.active =>
            {
                let _ = tx.try_send(Event::Failed {
                    id: Some(id.clone()),
                    err: OpError::new(OpErrorKind::Busy, "the demo queue is running"),
                });
                return true;
            }
            _ => return false,
        }
        self.state.active = self
            .state
            .items
            .iter()
            .any(|row| row.status == Status::Waiting);
        self.state.stopping = false;
        self.publish(tx);
        true
    }

    fn advance(&mut self, state: &mut LauncherState, tx: &async_channel::Sender<Event>) {
        use QueueItemStatus as Status;
        let now = Instant::now();
        if let Some(end) = self.finishes {
            if now < end {
                return;
            }
            self.finishes = None;
            if let Some(row) = self
                .state
                .items
                .iter_mut()
                .find(|row| row.status == Status::Running)
            {
                if !self.state.new_installs
                    && row.update.id.as_str() == "patient-partridge"
                    && !self.partridge_failed
                {
                    self.partridge_failed = true;
                    row.status = Status::Failed(OpErrorKind::AppRunning);
                } else {
                    if self.state.new_installs {
                        if let Some(card) = state
                            .apps
                            .iter_mut()
                            .find(|card| card.entry.id == row.update.id)
                        {
                            card.view.status = AppStatus::Installed {
                                version: Some(row.update.version.clone()),
                                managed: Managed::ByLauncher,
                            };
                            card.install_location =
                                Some(std::path::PathBuf::from(format!("demo/{}", card.entry.id)));
                            card.view.actions.install = false;
                            card.view.actions.open = true;
                            card.view.actions.uninstall = true;
                        }
                    } else {
                        complete_overview_update(state, &row.update.id);
                    }
                    let _ = tx.try_send(Event::State(state.clone()));
                    row.status = Status::Updated;
                }
            }
            self.publish(tx);
        }
        if let Some(row) = self
            .state
            .items
            .iter_mut()
            .find(|row| row.status == Status::Waiting)
        {
            row.status = Status::Running;
            let id = row.update.id.clone();
            self.finishes = Some(now + Duration::from_millis(900));
            self.publish(tx);
            let selected = announce_demo_release(state, &id, tx);
            let _ = tx.try_send(Event::Progress {
                id,
                ev: demo_download(selected.as_ref(), 50),
            });
        } else {
            self.state.active = false;
            self.state.stopping = false;
            self.publish(tx);
        }
    }
}

fn announce_demo_release(
    state: &LauncherState,
    id: &AppId,
    tx: &async_channel::Sender<Event>,
) -> Option<InstallSelection> {
    let card = state.apps.iter().find(|card| &card.entry.id == id)?;
    let (installed, version) = match &card.view.status {
        AppStatus::UpdateAvailable { installed, latest } => {
            (Some(installed.clone()), latest.clone())
        }
        _ => (None, card.view.latest.clone()?),
    };
    let download_bytes = catalog_download_bytes(&card.entry, &version, state.target);
    let release = InstallSelection {
        installed,
        version,
        download_bytes,
    };
    let _ = tx.try_send(Event::InstallSelected {
        id: id.clone(),
        release: release.clone(),
    });
    Some(release)
}

fn demo_download(release: Option<&InstallSelection>, percent: u64) -> OpEvent {
    let total = release.and_then(|r| r.download_bytes);
    let sample = total.unwrap_or(30 * 1024 * 1024);
    OpEvent::Downloading {
        received: sample.saturating_mul(percent) / 100,
        total,
    }
}

fn complete_overview_update(state: &mut LauncherState, id: &hedgerow_catalog::AppId) {
    let Some(card) = state.apps.iter_mut().find(|card| &card.entry.id == id) else {
        return;
    };
    if let hedgerow_core::AppStatus::UpdateAvailable { latest, .. } = &card.view.status {
        card.view.status = hedgerow_core::AppStatus::Installed {
            version: Some(latest.clone()),
            managed: Managed::ByLauncher,
        };
        card.view.actions.update = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hedgerow_backend::UpdateCheckStatus;
    use std::time::Instant;

    fn next_event(events: &async_channel::Receiver<Event>) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "the demo did not send state");
            match events.try_recv() {
                Ok(event) => return event,
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("the demo stopped: {err}"),
            }
        }
    }

    #[test]
    fn recovery_demo_returns_both_outcomes_without_accessing_a_real_folder() {
        for (scenario, disposition) in [
            ("repair-confirmed", RepairDisposition::OriginalRetained),
            ("repair-uncertain", RepairDisposition::Uncertain),
        ] {
            let handle = start(scenario);
            let state = next_state(&handle.events);
            assert_eq!(state.target, Some(Target::MacUniversal));
            let app = AppId::new("nimble-newt").unwrap();
            let card = state.apps.iter().find(|card| card.entry.id == app).unwrap();
            let demo = APPS.iter().find(|demo| demo.id == app.as_str()).unwrap();
            let installed = demo_installation(demo, &card.entry, scenario).unwrap();
            assert_eq!(installed.kind, InstallKind::MacApp);
            assert_eq!(
                card.install_location.as_deref().and_then(Path::to_str),
                Some("/Applications/Nimble Newt.app")
            );
            let windows = demo_installation(demo, &card.entry, "catalog").unwrap();
            assert_eq!(windows.kind, InstallKind::NsisUser);
            assert_eq!(windows.location.as_path(), Path::new("C:/Apps"));
            let assert_notice = || loop {
                if let Event::RepairNotice { id, result } = next_event(&handle.events) {
                    assert_eq!(id, app);
                    let notice = result.unwrap().unwrap();
                    assert_eq!(notice.disposition, disposition);
                    assert_eq!(
                        notice.location,
                        Some("/Applications/.hedgerow-repair-demo".into())
                    );
                    break;
                }
            };
            assert_notice();
            for command in [
                Command::ObserveRepairNotice(app.clone()),
                Command::RevealRepairNotice(app.clone()),
            ] {
                handle.commands.try_send(command).unwrap();
                assert_notice();
            }
        }
    }

    fn next_state(events: &async_channel::Receiver<Event>) -> LauncherState {
        loop {
            if let Event::State(state) = next_event(events) {
                return state;
            }
        }
    }

    #[test]
    fn overview_demo_downloads_use_each_selected_apps_fixture_size() {
        let handle = start("overview");
        let current = next_state(&handle.events);
        let sizes = if current.target == Some(Target::MacUniversal) {
            [12, 18]
        } else {
            [9, 15]
        };
        for (id, mib) in ["nimble-newt", "patient-partridge"].into_iter().zip(sizes) {
            let id = AppId::new(id).unwrap();
            let expected = mib * 1024 * 1024;
            handle
                .commands
                .try_send(Command::Install(id.clone()))
                .unwrap();
            let mut selection_seen = false;
            let mut download_seen = false;
            loop {
                match next_event(&handle.events) {
                    Event::InstallSelected { id: app, release } if app == id => {
                        assert_eq!(release.download_bytes, Some(expected));
                        selection_seen = true;
                    }
                    Event::Progress {
                        id: app,
                        ev: OpEvent::Downloading { received, total },
                    } if app == id => {
                        assert!(selection_seen);
                        assert_eq!(total, Some(expected));
                        if !download_seen {
                            assert_eq!(received, expected / 10);
                        }
                        download_seen = true;
                    }
                    Event::Done { id: app } if app == id => break,
                    _ => {}
                }
            }
            assert!(download_seen);
        }
    }

    #[test]
    fn checking_demo_apps_replies_with_a_completed_check_at_the_demo_time() {
        let handle = start("catalog");
        let initial = next_state(&handle.events);
        assert_eq!(initial.update_check.status, UpdateCheckStatus::Complete);
        assert!(initial.update_check.last_success.unwrap() < clock());
        handle.commands.try_send(Command::Refresh).unwrap();

        let checking = next_state(&handle.events);
        assert_eq!(checking.update_check.status, UpdateCheckStatus::Checking);
        assert_eq!(
            checking.update_check.last_success,
            initial.update_check.last_success
        );
        assert_eq!(
            checking.update_check.generation,
            initial.update_check.generation + 1
        );
        assert_eq!(next_event(&handle.events), Event::RefreshHandled);
        let complete = next_state(&handle.events);
        assert_eq!(complete.update_check.status, UpdateCheckStatus::Complete);
        assert_eq!(complete.update_check.last_success, Some(clock()));
        assert!(complete.catalog.unwrap().expires_at > clock());
    }

    #[test]
    fn overview_demo_has_two_offers_and_updates_them_individually() {
        use hedgerow_ui_model::{update_row, updates_status, Locale};
        let mut demo = state("overview", clock());
        let overview = updates_status(Some(&demo), false, false, clock());
        assert_eq!(overview.apps.len(), 2);
        assert_eq!(overview.managed_elsewhere.len(), 1);
        assert!(overview
            .summary(&Default::default(), demo.target)
            .total_bytes
            .is_some());
        assert!(overview.apps.iter().all(|card| {
            update_row(card, demo.target, &demo.news, Locale::En)
                .is_some_and(|row| row.whats_new.is_some())
        }));
        let updated = overview.apps[0].entry.id.clone();
        complete_overview_update(&mut demo, &updated);
        let remaining = updates_status(Some(&demo), false, false, clock());
        assert_eq!(remaining.apps.len(), 1);
        assert_ne!(remaining.apps[0].entry.id, updated);
    }

    #[test]
    fn partial_queue_demo_starts_with_a_completed_result_and_can_retry() {
        let handle = start("queue-partial");
        let current = next_state(&handle.events);
        let Event::UpdateQueue(queue) = next_event(&handle.events) else {
            panic!("the partial result follows the initial app state");
        };
        assert!(!queue.active);
        assert_eq!(queue.items.len(), 2);
        assert_eq!(queue.items[0].update.id.as_str(), "nimble-newt");
        assert_eq!(queue.items[0].status, QueueItemStatus::Updated);
        assert_eq!(queue.items[1].update.id.as_str(), "patient-partridge");
        assert_eq!(
            queue.items[1].status,
            QueueItemStatus::Failed(OpErrorKind::AppRunning)
        );
        let offers = hedgerow_ui_model::updates_status(Some(&current), false, false, clock())
            .approved_updates(&Default::default());
        assert_eq!(offers, vec![queue.items[1].update.clone()]);

        handle.commands.try_send(Command::RetryUpdates).unwrap();
        loop {
            match next_event(&handle.events) {
                Event::UpdateQueue(queue) if !queue.active => {
                    assert!(queue
                        .items
                        .iter()
                        .all(|row| row.status == QueueItemStatus::Updated));
                    break;
                }
                Event::InstallSelected { id, .. } => assert_eq!(id.as_str(), "patient-partridge"),
                _ => {}
            }
        }
    }

    #[test]
    fn an_individual_update_clears_the_failed_result_in_the_partial_queue_demo() {
        use hedgerow_ui_model::{queue_view, t, Locale};
        let handle = start("queue-partial");
        let _ = next_state(&handle.events);
        let Event::UpdateQueue(partial) = next_event(&handle.events) else {
            panic!("the demo starts with a finished queue");
        };
        let failed = partial.items[1].update.clone();
        let before = queue_view(&partial, ToString::to_string, None, Locale::En);
        assert!(before.can_retry);
        assert!(before.rows[1].failed);
        assert_eq!(before.rows[1].status, t(Locale::En, "queue.close_app"));

        let stale = AppUpdate {
            version: version("9.9.9"),
            ..failed.clone()
        };
        handle.commands.try_send(Command::Update(stale)).unwrap();
        loop {
            match next_event(&handle.events) {
                Event::AppOfferChanged(id) if id == failed.id => break,
                Event::InstallSelected { .. } => {
                    panic!("the demo must respect the approved version")
                }
                _ => {}
            }
        }

        handle
            .commands
            .try_send(Command::Update(failed.clone()))
            .unwrap();
        let mut reconciled = false;
        loop {
            match next_event(&handle.events) {
                Event::InstallSelected { id, release } => {
                    assert_eq!(id, failed.id);
                    assert_eq!(release.version, failed.version);
                }
                Event::UpdateQueue(queue) => {
                    assert_eq!(queue.items[0], partial.items[0]);
                    assert_eq!(queue.items[1].update, failed);
                    let after = queue_view(&queue, ToString::to_string, None, Locale::En);
                    assert!(!after.can_retry);
                    assert!(!after.rows[1].failed);
                    assert_ne!(after.rows[1].status, before.rows[1].status);
                    reconciled = true;
                }
                Event::Done { id } if id == failed.id => break,
                _ => {}
            }
        }
        assert!(reconciled);
    }

    #[test]
    fn queue_demo_retries_only_the_app_that_was_open() {
        use hedgerow_ui_model::updates_status;
        let mut current = state("queue", clock());
        let approved = updates_status(Some(&current), false, false, clock())
            .approved_updates(&Default::default());
        assert_eq!(approved.len(), 2);
        let (events, _receiver) = async_channel::unbounded();
        let mut demo = DemoQueue::default();
        assert!(demo.command(&Command::StartUpdates(approved), &events));
        demo.advance(&mut current, &events);
        demo.finishes = Some(Instant::now());
        demo.advance(&mut current, &events);
        demo.finishes = Some(Instant::now());
        demo.advance(&mut current, &events);
        assert!(!demo.state.active);
        assert_eq!(demo.state.items[0].status, QueueItemStatus::Updated);
        assert_eq!(
            demo.state.items[1].status,
            QueueItemStatus::Failed(OpErrorKind::AppRunning),
        );

        assert!(demo.command(&Command::RetryUpdates, &events));
        demo.advance(&mut current, &events);
        assert_eq!(demo.state.running().unwrap().as_str(), "patient-partridge");
        demo.finishes = Some(Instant::now());
        demo.advance(&mut current, &events);
        assert!(demo
            .state
            .items
            .iter()
            .all(|row| row.status == QueueItemStatus::Updated));
        assert!(updates_status(Some(&current), false, false, clock())
            .apps
            .is_empty());
    }
}
