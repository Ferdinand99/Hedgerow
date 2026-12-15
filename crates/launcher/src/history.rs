//! Bounded local update results. Release metadata and error details are not stored.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, Global};
use hedgerow_backend::{read_limited, write_atomic, AppId, OpErrorKind};
use serde::{Deserialize, Serialize};

use crate::local_storage::{self, Problem, Store};

const LIMIT: usize = 100;
const MAX_BYTES: u64 = 1024 * 1024;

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
        let mut entries: VecDeque<Entry> = match read_limited(&path, MAX_BYTES) {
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
        write_atomic(&self.path, &serde_json::to_vec_pretty(&updated)?)?;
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

    #[test]
    fn only_the_latest_results_survive_reopening_and_failed_writes_leave_them_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.json");
        let mut history = History::load(path.clone()).unwrap();
        let entry = Entry {
            app: AppId::new("newt").unwrap(),
            from: Some("1.2.2".into()),
            to: "1.2.3".into(),
            outcome: Outcome::Updated,
            reason: None,
            at: "2026-01-01T00:00:00Z".into(),
        };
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
