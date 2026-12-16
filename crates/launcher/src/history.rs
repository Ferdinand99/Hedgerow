//! Bounded local update results. Release metadata and error details are not stored.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, Global};
use hedgerow_backend::{read_limited, write_atomic, AppId, OpErrorKind};
use serde::{Deserialize, Serialize};

use crate::local_storage::{self, Problem, Store};

const LIMIT: usize = 100;
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Updated,
    Current,
    Changed,
    Stopped,
    Failed,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => "queue.updated",
            Self::Current => "queue.current",
            Self::Changed => "history.changed",
            Self::Stopped => "history.stopped",
            Self::Failed => "history.failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    AppRunning,
    Network,
    DiskSpace,
    Permission,
    Verification,
    Unavailable,
    Busy,
    #[serde(other)]
    Unknown,
}

impl From<OpErrorKind> for FailureReason {
    fn from(kind: OpErrorKind) -> Self {
        use OpErrorKind as Kind;
        match kind {
            Kind::AppRunning => Self::AppRunning,
            Kind::Offline | Kind::RateLimited => Self::Network,
            Kind::DiskFull => Self::DiskSpace,
            Kind::PermissionDenied | Kind::NotWritable => Self::Permission,
            Kind::CatalogInvalid
            | Kind::CatalogOutdated
            | Kind::SignatureInvalid
            | Kind::VersionRejected
            | Kind::HostNotAllowed => Self::Verification,
            Kind::NotAvailable
            | Kind::RepairUnavailable
            | Kind::RepairCopyPresent
            | Kind::NoInterruptedRepair
            | Kind::ManagedElsewhere
            | Kind::LauncherTooOld
            | Kind::LicenseRequired
            | Kind::NameTaken => Self::Unavailable,
            Kind::Busy => Self::Busy,
            Kind::Cancelled | Kind::Other => Self::Unknown,
        }
    }
}

impl FailureReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::AppRunning => "history.reason.app_running",
            Self::Network => "history.reason.network",
            Self::DiskSpace => "history.reason.disk_space",
            Self::Permission => "history.reason.permission",
            Self::Verification => "history.reason.verification",
            Self::Unavailable => "history.reason.unavailable",
            Self::Busy => "history.reason.busy",
            Self::Unknown => "history.reason.unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Entry {
    pub app: AppId,
    pub from: Option<String>,
    pub to: String,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FailureReason>,
    pub at: String,
}

struct History {
    path: PathBuf,
    entries: VecDeque<Entry>,
}

impl Global for History {}

impl History {
    fn load(path: PathBuf) -> io::Result<Self> {
        let mut entries: VecDeque<Entry> = match read_limited(&path, MAX_BYTES as u64) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => VecDeque::new(),
            Err(error) => return Err(error),
        };
        entries.truncate(LIMIT);
        Ok(Self { path, entries })
    }

    fn append(&mut self, entry: Entry) -> io::Result<()> {
        let mut updated = self.entries.clone();
        updated.push_front(entry);
        updated.truncate(LIMIT);
        let mut bytes = vec![b'['];
        let mut retained = 0;
        for item in &updated {
            let row = serde_json::to_vec(item)?;
            let separator = usize::from(retained > 0);
            // The separator and the closing bracket count toward the read limit too.
            if bytes.len() + separator + row.len() + 1 > MAX_BYTES {
                break;
            }
            if separator != 0 {
                bytes.push(b',');
            }
            bytes.extend(row);
            retained += 1;
        }
        if retained == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "history entry exceeds the file limit",
            ));
        }
        bytes.push(b']');
        write_atomic(&self.path, &bytes)?;
        updated.truncate(retained);
        self.entries = updated;
        Ok(())
    }
}

pub fn setup(directory: &Path, cx: &mut App) {
    match History::load(directory.join(Store::History.file_name())) {
        Ok(store) => {
            local_storage::report(Store::History, None, cx);
            cx.set_global(store);
        }
        Err(error) => {
            local_storage::report(Store::History, Some(Problem::Read), cx);
            eprintln!("hedgerow: could not read update history: {error}");
        }
    }
}

pub fn entries(cx: &App) -> Option<&VecDeque<Entry>> {
    cx.try_global::<History>().map(|store| &store.entries)
}

pub fn record(entry: Entry, cx: &mut App) {
    if cx.try_global::<History>().is_some() {
        let result = cx.global_mut::<History>().append(entry);
        local_storage::report(
            Store::History,
            result.as_ref().err().map(|_| Problem::Write),
            cx,
        );
        if let Err(error) = result {
            eprintln!("hedgerow: could not record update result: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reads_older_entries_and_unrecognized_categories() {
        let row = br#"{"app":"newt","from":"1.0.0","to":"2.0.0","outcome":"failed","at":"2026-01-01T00:00:00Z"}"#;
        assert_eq!(serde_json::from_slice::<Entry>(row).unwrap().reason, None);
        let mut row: serde_json::Value = serde_json::from_slice(row).unwrap();
        row["reason"] = "new_category".into();
        assert_eq!(
            serde_json::from_value::<Entry>(row).unwrap().reason,
            Some(FailureReason::Unknown)
        );
    }

    fn update(version: &str) -> Entry {
        Entry {
            app: AppId::new("newt").unwrap(),
            from: Some("1.2.2".into()),
            to: version.into(),
            outcome: Outcome::Updated,
            reason: None,
            at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn history_trims_only_oldest_entries_to_keep_a_nearly_full_file_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.json");
        let recent = update("1.3.0");
        let mut old = update("1.2.3");
        let small = serde_json::to_vec(&[recent.clone(), old.clone()])
            .unwrap()
            .len();
        old.to.push_str(&"a".repeat(MAX_BYTES - small - 16));
        let seed = serde_json::to_vec(&[recent.clone(), old]).unwrap();
        assert_eq!(seed.len(), MAX_BYTES - 16);
        std::fs::write(&path, seed).unwrap();

        let newest = update("1.3.1");
        let mut history = History::load(path.clone()).unwrap();
        history.append(newest.clone()).unwrap();
        assert_eq!(history.entries, VecDeque::from([newest, recent]));
        assert_eq!(
            History::load(path.clone()).unwrap().entries,
            history.entries
        );
        assert!(std::fs::metadata(path).unwrap().len() <= MAX_BYTES as u64);
    }

    #[test]
    fn one_entry_that_exceeds_the_serialized_limit_leaves_the_previous_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.json");
        let mut history = History::load(path.clone()).unwrap();
        history.append(update("1.3.0")).unwrap();
        let previous = std::fs::read(&path).unwrap();
        // JSON escapes quotes, so this field by itself is below the serialized byte limit.
        let huge = update(&"\"".repeat(MAX_BYTES / 2));
        let error = history.append(huge).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        assert_eq!(history.entries, History::load(path).unwrap().entries);
    }

    #[test]
    fn only_the_latest_results_survive_reopening_and_failed_writes_leave_them_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.json");
        let mut history = History::load(path.clone()).unwrap();
        let entry = update("1.2.3");
        for index in 0..=LIMIT {
            history
                .append(Entry {
                    to: format!("2.0.{index}"),
                    ..entry.clone()
                })
                .unwrap();
        }
        let mut loaded = History::load(path).unwrap();
        assert_eq!(loaded.entries.len(), LIMIT);
        assert_eq!(loaded.entries[0].to, "2.0.100");
        assert_eq!(loaded.entries[LIMIT - 1].to, "2.0.1");
        loaded.path = dir.path().join("unavailable").join("file");
        assert!(loaded.append(entry).is_err());
        assert_eq!(loaded.entries, history.entries);
    }
}
