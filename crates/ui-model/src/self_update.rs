//! What the window says about the update of the launcher itself: the quiet pill at the bottom of
//! the side menu, the line on the settings page and the release notes.
//!
//! The backend tells the state of the update ([`SelfUpdateState`]); [`SelfUpdateTracker`] keeps
//! what the window has to remember between the states (the version on offer, whether the new
//! program is already in place), and [`self_update_model`] turns that into what is drawn. The
//! rules are tested here, on any system; the views only draw the model.

use hedgerow_backend::{OpErrorKind, SelfUpdateState};
use semver::Version;

use crate::format;
use crate::i18n::{t, tf, Locale};

/// The newest version that the backend offered, kept while it is being installed so that the
/// window can still name it, and so that a failed install can be tried again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfOffer {
    pub version: Version,
    /// Plain text from the release. It is not trusted: it is shown as text, never as markup.
    pub notes: String,
}

/// What the window knows about the update of the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfUpdateTracker {
    state: SelfUpdateState,
    offer: Option<SelfOffer>,
    /// The new program is in place and only has to be started (`Ready`, and a failed start).
    in_place: bool,
}

impl Default for SelfUpdateTracker {
    fn default() -> Self {
        SelfUpdateTracker::new()
    }
}

impl SelfUpdateTracker {
    pub fn new() -> SelfUpdateTracker {
        SelfUpdateTracker {
            state: SelfUpdateState::Idle,
            offer: None,
            in_place: false,
        }
    }

    pub fn state(&self) -> &SelfUpdateState {
        &self.state
    }

    pub fn offer(&self) -> Option<&SelfOffer> {
        self.offer.as_ref()
    }

    /// Whether the new program is already in place.
    pub fn in_place(&self) -> bool {
        self.in_place
    }

    /// Whether the user can ask for the update now: it is on offer, or an earlier try failed
    /// before anything was put in place.
    pub fn can_install(&self) -> bool {
        match &self.state {
            SelfUpdateState::Available { .. } => true,
            SelfUpdateState::Failed(_) => self.offer.is_some() && !self.in_place,
            _ => false,
        }
    }

    /// Whether the new program is in place and can be started.
    pub fn can_restart(&self) -> bool {
        match &self.state {
            SelfUpdateState::Ready => true,
            SelfUpdateState::Failed(_) => self.in_place,
            _ => false,
        }
    }

    /// Whether a check or an install is going on (a second one would be refused).
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            SelfUpdateState::Checking
                | SelfUpdateState::Downloading { .. }
                | SelfUpdateState::Installing
                | SelfUpdateState::Relaunching
        )
    }

    /// One state from the backend.
    pub fn apply(&mut self, state: SelfUpdateState) {
        match &state {
            SelfUpdateState::Available { version, notes } => {
                self.offer = Some(SelfOffer {
                    version: version.clone(),
                    notes: notes.clone(),
                });
                self.in_place = false;
            }
            SelfUpdateState::Idle | SelfUpdateState::UpToDate | SelfUpdateState::NotConfigured => {
                self.offer = None;
                self.in_place = false;
            }
            SelfUpdateState::Ready => self.in_place = true,
            SelfUpdateState::Downloading { .. } => self.in_place = false,
            // These keep what is known: a check that is running does not take the offer away,
            // and a failure leaves the update where it was.
            SelfUpdateState::Checking
            | SelfUpdateState::Installing
            | SelfUpdateState::Relaunching
            | SelfUpdateState::Failed(_) => {}
        }
        self.state = state;
    }

    /// The user closed a failure: back to what stands behind it, the program that is in place,
    /// the update on offer, or nothing.
    pub fn dismiss(&mut self) {
        if !matches!(self.state, SelfUpdateState::Failed(_)) {
            return;
        }
        self.state = if self.in_place {
            SelfUpdateState::Ready
        } else if let Some(offer) = &self.offer {
            SelfUpdateState::Available {
                version: offer.version.clone(),
                notes: offer.notes.clone(),
            }
        } else {
            SelfUpdateState::Idle
        };
    }

    /// An answer that is only worth a moment ("up to date") goes away.
    pub fn expire(&mut self) {
        if matches!(
            self.state,
            SelfUpdateState::UpToDate | SelfUpdateState::NotConfigured
        ) {
            self.state = SelfUpdateState::Idle;
        }
    }
}

/// How strongly the pill speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfTone {
    /// An answer to a check: nothing to do.
    Quiet,
    /// A newer version is there.
    Offer,
    /// Something is going on.
    Busy,
    /// The new version is in place.
    Ready,
    /// It did not work.
    Problem,
}

/// What a button of the pill does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfAction {
    /// Download and put the new version in place.
    Install,
    /// Start the new version and close this window.
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfButton {
    pub label: String,
    pub action: SelfAction,
    /// A button that is not enabled is drawn dim and does nothing (the restart while an app is
    /// being installed or removed).
    pub enabled: bool,
}

/// The progress line of the pill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SelfProgress {
    /// From 0 to 1.
    Known(f32),
    /// The end is not known.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelfUpdateModel {
    pub tone: SelfTone,
    pub text: String,
    pub progress: Option<SelfProgress>,
    pub button: Option<SelfButton>,
    /// A line under the text, for what the button waits for.
    pub hint: Option<String>,
    /// The release notes can be opened (there are some to read).
    pub notes: bool,
    /// The failure can be closed.
    pub can_dismiss: bool,
}

/// The i18n key of the failure of an update. A failure that has no text of its own says "Something
/// went wrong".
pub fn error_key(kind: OpErrorKind, on_mac: bool) -> &'static str {
    match kind {
        OpErrorKind::SignatureInvalid => "selfupdate.error.signature_invalid",
        OpErrorKind::VersionRejected => "selfupdate.error.version_rejected",
        OpErrorKind::NotAvailable => "selfupdate.error.not_available",
        OpErrorKind::RateLimited => "selfupdate.error.rate_limited",
        OpErrorKind::Offline => "selfupdate.error.offline",
        OpErrorKind::DiskFull => "selfupdate.error.disk_full",
        OpErrorKind::PermissionDenied => "selfupdate.error.permission_denied",
        OpErrorKind::NotWritable if on_mac => "selfupdate.error.not_writable_mac",
        OpErrorKind::NotWritable => "selfupdate.error.not_writable",
        OpErrorKind::Busy => "selfupdate.error.busy",
        _ => "selfupdate.error.other",
    }
}

/// What the pill says, or `None` when there is nothing to say. `on_mac` picks the text for a
/// program that can not replace itself where it is. `apps_busy` is true while an app is being
/// installed or removed: the restart is not offered then, so that nothing is cut short.
pub fn self_update_model(
    tracker: &SelfUpdateTracker,
    locale: Locale,
    on_mac: bool,
    apps_busy: bool,
) -> Option<SelfUpdateModel> {
    let version = tracker.offer().map(|o| o.version.to_string());
    let has_notes = tracker.offer().is_some_and(|o| !o.notes.trim().is_empty());
    let button = |key: &str, action| SelfButton {
        label: t(locale, key).to_string(),
        action,
        enabled: action != SelfAction::Restart || !apps_busy,
    };
    let wait_hint = |button: &Option<SelfButton>| {
        button
            .as_ref()
            .filter(|b| !b.enabled)
            .map(|_| t(locale, "selfupdate.wait_for_apps").to_string())
    };
    let quiet = |key: &str| SelfUpdateModel {
        tone: SelfTone::Quiet,
        text: t(locale, key).to_string(),
        progress: None,
        button: None,
        hint: None,
        notes: false,
        can_dismiss: false,
    };
    let model = match tracker.state() {
        SelfUpdateState::Idle => return None,
        SelfUpdateState::Checking => quiet("selfupdate.checking"),
        SelfUpdateState::UpToDate => quiet("selfupdate.up_to_date"),
        SelfUpdateState::NotConfigured => quiet("selfupdate.not_configured"),
        SelfUpdateState::Available { version, .. } => SelfUpdateModel {
            tone: SelfTone::Offer,
            text: tf(
                locale,
                "selfupdate.available",
                &[("version", &version.to_string())],
            ),
            progress: None,
            button: Some(button("selfupdate.install", SelfAction::Install)),
            hint: None,
            notes: has_notes,
            can_dismiss: false,
        },
        SelfUpdateState::Downloading { received, total } => {
            let fraction = format::fraction(*received, *total);
            let text = match fraction {
                Some(f) => tf(
                    locale,
                    "selfupdate.downloading",
                    &[("percent", &((f * 100.0).floor() as u32).to_string())],
                ),
                None => t(locale, "selfupdate.downloading_plain").to_string(),
            };
            SelfUpdateModel {
                tone: SelfTone::Busy,
                text,
                progress: Some(fraction.map_or(SelfProgress::Unknown, SelfProgress::Known)),
                button: None,
                hint: None,
                notes: false,
                can_dismiss: false,
            }
        }
        SelfUpdateState::Installing => SelfUpdateModel {
            tone: SelfTone::Busy,
            text: t(locale, "selfupdate.installing").to_string(),
            progress: Some(SelfProgress::Unknown),
            button: None,
            hint: None,
            notes: false,
            can_dismiss: false,
        },
        SelfUpdateState::Ready => {
            let restart = Some(button("selfupdate.restart", SelfAction::Restart));
            SelfUpdateModel {
                tone: SelfTone::Ready,
                text: match &version {
                    Some(v) => tf(locale, "selfupdate.ready", &[("version", v)]),
                    None => t(locale, "selfupdate.ready_plain").to_string(),
                },
                progress: None,
                hint: wait_hint(&restart),
                button: restart,
                notes: has_notes,
                can_dismiss: false,
            }
        }
        SelfUpdateState::Relaunching => SelfUpdateModel {
            tone: SelfTone::Busy,
            text: t(locale, "selfupdate.relaunching").to_string(),
            progress: Some(SelfProgress::Unknown),
            button: None,
            hint: None,
            notes: false,
            can_dismiss: false,
        },
        SelfUpdateState::Failed(kind) => {
            let button = if tracker.can_restart() {
                Some(button("selfupdate.restart", SelfAction::Restart))
            } else if tracker.can_install() && *kind != OpErrorKind::NotWritable {
                Some(button("common.retry", SelfAction::Install))
            } else {
                None
            };
            SelfUpdateModel {
                tone: SelfTone::Problem,
                text: t(locale, error_key(*kind, on_mac)).to_string(),
                progress: None,
                hint: wait_hint(&button),
                button,
                notes: false,
                can_dismiss: true,
            }
        }
    };
    Some(model)
}

/// The line of the settings page: what the pill says, or a sentence about the checks that the
/// program makes on its own when there is nothing to say.
pub fn settings_status(tracker: &SelfUpdateTracker, locale: Locale, on_mac: bool) -> String {
    match self_update_model(tracker, locale, on_mac, false) {
        Some(model) => model.text,
        None => t(locale, "selfupdate.settings_idle").to_string(),
    }
}

/// The title of the sheet with the release notes.
pub fn notes_title(version: &str, locale: Locale) -> String {
    tf(locale, "selfupdate.notes_title", &[("version", version)])
}

/// The release notes as lines of plain text, for the sheet: carriage returns are dropped, trailing
/// blanks are cut, and nothing is turned into markup. An empty text gives one line that says there
/// are no notes.
pub fn notes_lines(notes: &str, locale: Locale) -> Vec<String> {
    let lines: Vec<String> = notes
        .replace('\r', "")
        .lines()
        .map(|line| line.trim_end().to_string())
        .collect();
    let start = lines.iter().position(|l| !l.is_empty());
    let end = lines.iter().rposition(|l| !l.is_empty());
    match (start, end) {
        (Some(start), Some(end)) => lines[start..=end].to_vec(),
        _ => vec![t(locale, "selfupdate.notes_empty").to_string()],
    }
}

/// One line of the release notes, as the sheet draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteLine {
    /// An empty line: a small gap.
    Blank,
    /// A short line of its own that introduces a list ("Bug Fixes"): drawn stronger.
    Heading(String),
    /// A list item without its "- ". It is drawn with a bullet, and a long one wraps under its
    /// own first word, not under the bullet. `depth` is the nesting (0 to 2).
    Item { text: String, depth: u8 },
    /// Anything else, as plain text.
    Text(String),
}

/// The longest line that is taken for a heading, in characters.
const HEADING_MAX_CHARS: usize = 60;

/// The release notes as the sheet draws them: the lines of `notes_lines`, told apart as headings,
/// list items and text. The text of a line is never changed and never read as markup; only the
/// "- " in front of a list item is left out, because the sheet draws a bullet there.
pub fn notes_view(notes: &str, locale: Locale) -> Vec<NoteLine> {
    let lines = notes_lines(notes, locale);
    let item = |line: &str| -> Option<(u8, String)> {
        let body = line.trim_start();
        let rest = body.strip_prefix("- ")?;
        let indent = line.len() - body.len();
        Some(((indent / 2).min(2) as u8, rest.trim().to_string()))
    };
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            out.push(NoteLine::Blank);
        } else if let Some((depth, text)) = item(line) {
            out.push(NoteLine::Item { text, depth });
        } else {
            let alone = i == 0 || lines[i - 1].is_empty();
            let short = line.chars().count() <= HEADING_MAX_CHARS;
            let leads_a_list = lines[i + 1..]
                .iter()
                .find(|l| !l.is_empty())
                .is_some_and(|l| item(l).is_some());
            if alone && short && leads_a_list {
                out.push(NoteLine::Heading(line.trim().to_string()));
            } else {
                out.push(NoteLine::Text(line.clone()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn available(version: &str, notes: &str) -> SelfUpdateState {
        SelfUpdateState::Available {
            version: v(version),
            notes: notes.to_string(),
        }
    }

    fn tracker(states: &[SelfUpdateState]) -> SelfUpdateTracker {
        let mut tracker = SelfUpdateTracker::new();
        for state in states {
            tracker.apply(state.clone());
        }
        tracker
    }

    fn model(tracker: &SelfUpdateTracker) -> SelfUpdateModel {
        self_update_model(tracker, Locale::En, false, false).unwrap()
    }

    #[test]
    fn nothing_is_said_while_nothing_is_on_offer() {
        assert!(self_update_model(&SelfUpdateTracker::new(), Locale::En, false, false).is_none());
    }

    #[test]
    fn an_offer_names_the_version_and_has_the_update_button() {
        let t = tracker(&[available("0.2.0", "Fixes.")]);
        let m = model(&t);
        assert_eq!(m.tone, SelfTone::Offer);
        assert_eq!(m.text, "New version of Hedgerow – 0.2.0");
        let button = m.button.unwrap();
        assert_eq!(button.action, SelfAction::Install);
        assert_eq!(button.label, "Update and restart");
        assert!(m.notes);
        let nb = self_update_model(&t, Locale::Nb, false, false).unwrap();
        assert_eq!(nb.text, "Ny versjon av Hedgerow – 0.2.0");
        assert_eq!(nb.button.unwrap().label, "Oppdater og start på nytt");
    }

    #[test]
    fn the_notes_are_offered_only_when_there_are_some() {
        assert!(!model(&tracker(&[available("0.2.0", "  \n ")])).notes);
        assert!(!model(&tracker(&[available("0.2.0", "")])).notes);
    }

    #[test]
    fn a_download_shows_the_share_and_a_line_that_fills() {
        let t = tracker(&[
            available("0.2.0", ""),
            SelfUpdateState::Downloading {
                received: 25,
                total: Some(100),
            },
        ]);
        let m = model(&t);
        assert_eq!(m.tone, SelfTone::Busy);
        assert_eq!(m.text, "Downloading the update\u{a0}· 25\u{a0}%");
        assert_eq!(m.progress, Some(SelfProgress::Known(0.25)));
        assert!(m.button.is_none());
        // The end is not known yet: the line slides and the text has no number.
        let t = tracker(&[SelfUpdateState::Downloading {
            received: 25,
            total: None,
        }]);
        let m = model(&t);
        assert_eq!(m.text, "Downloading the update…");
        assert_eq!(m.progress, Some(SelfProgress::Unknown));
    }

    #[test]
    fn installing_and_restarting_have_a_line_that_slides_and_no_button() {
        for state in [SelfUpdateState::Installing, SelfUpdateState::Relaunching] {
            let m = model(&tracker(&[state]));
            assert_eq!(m.tone, SelfTone::Busy);
            assert_eq!(m.progress, Some(SelfProgress::Unknown));
            assert!(m.button.is_none());
        }
    }

    #[test]
    fn a_new_version_in_place_says_so_and_offers_the_restart() {
        let t = tracker(&[available("0.2.0", "x"), SelfUpdateState::Ready]);
        assert!(t.can_restart());
        assert!(!t.can_install());
        let m = model(&t);
        assert_eq!(m.tone, SelfTone::Ready);
        assert_eq!(m.text, "Hedgerow 0.2.0 is ready");
        assert_eq!(m.button.unwrap().action, SelfAction::Restart);
        let nb = self_update_model(&t, Locale::Nb, false, false).unwrap();
        assert_eq!(nb.button.unwrap().label, "Start på nytt");
    }

    #[test]
    fn the_answers_to_a_check_are_quiet_and_end_by_themselves() {
        for (state, text) in [
            (SelfUpdateState::Checking, "Checking for updates…"),
            (SelfUpdateState::UpToDate, "Hedgerow is up to date."),
            (
                SelfUpdateState::NotConfigured,
                "This version of Hedgerow does not check for updates.",
            ),
        ] {
            let mut t = tracker(std::slice::from_ref(&state));
            let m = model(&t);
            assert_eq!(m.tone, SelfTone::Quiet);
            assert_eq!(m.text, text);
            assert!(m.button.is_none());
            t.expire();
            let ends = !matches!(state, SelfUpdateState::Checking);
            assert_eq!(*t.state() == SelfUpdateState::Idle, ends, "{state:?}");
        }
    }

    #[test]
    fn a_failed_install_can_be_tried_again_and_remembers_the_offer() {
        let mut t = tracker(&[
            available("0.2.0", "Notes"),
            SelfUpdateState::Downloading {
                received: 1,
                total: Some(2),
            },
            SelfUpdateState::Failed(OpErrorKind::Offline),
        ]);
        assert!(t.can_install());
        let m = model(&t);
        assert_eq!(m.tone, SelfTone::Problem);
        assert!(m.can_dismiss);
        let button = m.button.unwrap();
        assert_eq!(button.action, SelfAction::Install);
        assert_eq!(button.label, "Try again");
        // Closing the failure brings the offer back, with its notes.
        t.dismiss();
        assert_eq!(*t.state(), available("0.2.0", "Notes"));
    }

    #[test]
    fn a_program_that_cannot_replace_itself_is_told_to_move_and_gets_no_retry() {
        let t = tracker(&[
            available("0.2.0", ""),
            SelfUpdateState::Failed(OpErrorKind::NotWritable),
        ]);
        let mac = self_update_model(&t, Locale::En, true, false).unwrap();
        assert_eq!(
            mac.text,
            "Move Hedgerow to the Applications folder and start it again."
        );
        assert!(mac.button.is_none());
        assert!(mac.can_dismiss);
        let nb = self_update_model(&t, Locale::Nb, true, false).unwrap();
        assert_eq!(nb.text, "Flytt Hedgerow til Programmer og start på nytt.");
        // Elsewhere there is no Applications folder to speak of.
        let other = self_update_model(&t, Locale::En, false, false).unwrap();
        assert!(!other.text.contains("Applications"), "{}", other.text);
    }

    #[test]
    fn a_failed_start_keeps_the_update_in_place_and_offers_the_restart_again() {
        let mut t = tracker(&[
            available("0.2.0", ""),
            SelfUpdateState::Ready,
            SelfUpdateState::Failed(OpErrorKind::NotAvailable),
        ]);
        assert!(t.can_restart());
        assert!(!t.can_install());
        assert_eq!(model(&t).button.unwrap().action, SelfAction::Restart);
        t.dismiss();
        assert_eq!(*t.state(), SelfUpdateState::Ready);
    }

    #[test]
    fn a_failure_from_a_check_with_nothing_on_offer_has_no_button() {
        let mut t = tracker(&[
            SelfUpdateState::Checking,
            SelfUpdateState::Failed(OpErrorKind::SignatureInvalid),
        ]);
        let m = model(&t);
        assert!(m.button.is_none());
        assert!(m.text.contains("signature"), "{}", m.text);
        t.dismiss();
        assert_eq!(*t.state(), SelfUpdateState::Idle);
        assert!(self_update_model(&t, Locale::En, false, false).is_none());
    }

    #[test]
    fn a_check_that_is_running_keeps_the_offer() {
        let t = tracker(&[available("0.2.0", "n"), SelfUpdateState::Checking]);
        assert_eq!(t.offer().unwrap().version, v("0.2.0"));
        let t = tracker(&[
            available("0.2.0", "n"),
            SelfUpdateState::Checking,
            SelfUpdateState::UpToDate,
        ]);
        assert!(t.offer().is_none());
    }

    #[test]
    fn the_restart_waits_while_an_app_is_being_installed() {
        let t = tracker(&[available("0.2.0", ""), SelfUpdateState::Ready]);
        let busy = self_update_model(&t, Locale::En, false, true).unwrap();
        let button = busy.button.unwrap();
        assert_eq!(button.action, SelfAction::Restart);
        assert!(!button.enabled);
        assert_eq!(
            busy.hint.as_deref(),
            Some("Wait until the install is done.")
        );
        let free = model(&t);
        assert!(free.button.unwrap().enabled);
        assert!(free.hint.is_none());
        // The update itself can be asked for any time: only the restart is held back.
        let t = tracker(&[available("0.2.0", "")]);
        let offered = self_update_model(&t, Locale::En, false, true).unwrap();
        assert!(offered.button.unwrap().enabled);
    }

    #[test]
    fn every_kind_of_failure_has_a_text_in_both_languages() {
        for kind in OpErrorKind::ALL {
            for on_mac in [false, true] {
                for locale in [Locale::En, Locale::Nb] {
                    let text = t(locale, error_key(kind, on_mac));
                    assert!(!text.starts_with("selfupdate."), "{kind:?}: {text}");
                    assert!(!text.contains('{'), "{kind:?}: {text}");
                }
            }
        }
    }

    #[test]
    fn busy_states_are_the_ones_that_refuse_a_second_request() {
        assert!(tracker(&[SelfUpdateState::Checking]).is_busy());
        assert!(tracker(&[SelfUpdateState::Installing]).is_busy());
        assert!(!tracker(&[available("0.2.0", "")]).is_busy());
        assert!(!tracker(&[SelfUpdateState::UpToDate]).is_busy());
    }

    #[test]
    fn the_notes_are_plain_lines_without_the_blanks_around_them() {
        assert_eq!(
            notes_lines("\r\n\r\n- One\r\n\r\n- Two  \r\n\r\n", Locale::En),
            ["- One", "", "- Two"]
        );
        assert_eq!(
            notes_lines("   \n", Locale::En),
            ["There are no release notes for this version."]
        );
        // Markup stays what it is: text.
        assert_eq!(
            notes_lines("<b>x</b> **y**", Locale::En),
            ["<b>x</b> **y**"]
        );
    }

    #[test]
    fn list_items_headings_and_text_are_told_apart() {
        let notes = "0.1.1 (2026-12-14)\n\nBug Fixes\n\n- launcher: one\n  - nested\n- two\n\nThanks to everyone who tried it.";
        assert_eq!(
            notes_view(notes, Locale::En),
            [
                // Not followed by a list: plain text, however short.
                NoteLine::Text("0.1.1 (2026-12-14)".into()),
                NoteLine::Blank,
                NoteLine::Heading("Bug Fixes".into()),
                NoteLine::Blank,
                NoteLine::Item {
                    text: "launcher: one".into(),
                    depth: 0
                },
                NoteLine::Item {
                    text: "nested".into(),
                    depth: 1
                },
                NoteLine::Item {
                    text: "two".into(),
                    depth: 0
                },
                NoteLine::Blank,
                NoteLine::Text("Thanks to everyone who tried it.".into()),
            ]
        );
    }

    #[test]
    fn a_long_line_before_a_list_is_text_and_markup_is_never_read() {
        let long = "A".repeat(HEADING_MAX_CHARS + 1);
        let notes = format!("{long}\n\n- <b>x</b> **y**\n-not an item");
        assert_eq!(
            notes_view(&notes, Locale::En),
            [
                NoteLine::Text(long),
                NoteLine::Blank,
                NoteLine::Item {
                    text: "<b>x</b> **y**".into(),
                    depth: 0
                },
                NoteLine::Text("-not an item".into()),
            ]
        );
        // A heading must stand on its own: a line right after text is text.
        assert_eq!(
            notes_view("Some text\nNew\n- a", Locale::En)[1],
            NoteLine::Text("New".into())
        );
        // Deep nesting stops at two.
        assert_eq!(
            notes_view("          - deep", Locale::En),
            [NoteLine::Item {
                text: "deep".into(),
                depth: 2
            }]
        );
    }

    #[test]
    fn no_notes_is_one_line_of_text() {
        assert_eq!(
            notes_view("  \n", Locale::Nb),
            [NoteLine::Text(
                t(Locale::Nb, "selfupdate.notes_empty").to_string()
            )]
        );
    }
}
