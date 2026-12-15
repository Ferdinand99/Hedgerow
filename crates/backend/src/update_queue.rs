//! A user-approved, in-memory sequence of app updates.

use std::collections::HashSet;
use std::sync::Arc;

use hedgerow_catalog::{AppEntry, AppId, License, Platforms};
use hedgerow_core::Target;
use semver::Version;

use crate::engine::{Busy, Ctx, ReservationKind};
use crate::errors::{OpError, OpErrorKind};
use crate::ops::InstallOutcome;
use crate::Event;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdate {
    pub id: AppId,
    pub version: Version,
}

/// The reviewed install target and the measurement available when it was displayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallApproval {
    pub update: AppUpdate,
    pub download_bytes: Option<u64>,
    target: Target,
    platform: Platforms,
    key: String,
    source: url::Url,
    min_version: Version,
    min_launcher_version: Version,
    license: License,
}

impl InstallApproval {
    pub fn from_entry(entry: &AppEntry, target: Target) -> Option<Self> {
        let mut platform = Platforms::default();
        let download_bytes = match target {
            Target::WindowsX64 => {
                let mut config = entry.platforms.windows_x86_64.clone()?;
                let size = config.download_bytes.take();
                platform.windows_x86_64 = Some(config);
                size
            }
            Target::MacUniversal => {
                let mut config = entry.platforms.darwin_universal.clone()?;
                let size = config.download_bytes.take();
                platform.darwin_universal = Some(config);
                size
            }
        };
        Some(Self {
            update: AppUpdate {
                id: entry.id.clone(),
                version: entry.latest_version.clone(),
            },
            download_bytes,
            target,
            platform,
            key: entry.update_pubkey.clone(),
            source: entry.latest_json_url.clone(),
            min_version: entry.min_version.clone(),
            min_launcher_version: entry.min_launcher_version.clone(),
            license: entry.license,
        })
    }

    pub(crate) fn matches(
        &self,
        entry: &AppEntry,
        target: Option<Target>,
        manifest: Option<&Result<hedgerow_core::LatestManifest, hedgerow_core::ArtifactError>>,
    ) -> bool {
        let display =
            crate::state::entry_for_display(entry, target, manifest, std::env::consts::ARCH);
        target
            .and_then(|target| Self::from_entry(&display, target))
            .as_ref()
            == Some(self)
    }
}

pub(crate) enum QueuePlan {
    Updates(Vec<AppUpdate>),
    Installs(Vec<InstallApproval>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueItemStatus {
    Waiting,
    Running,
    Updated,
    AlreadyCurrent,
    OfferChanged,
    Failed(OpErrorKind),
    Stopped,
}

impl QueueItemStatus {
    pub fn can_retry(self) -> bool {
        match self {
            Self::Stopped => true,
            Self::Failed(kind) => !matches!(
                kind,
                OpErrorKind::NotAvailable
                    | OpErrorKind::ManagedElsewhere
                    | OpErrorKind::LauncherTooOld
                    | OpErrorKind::LicenseRequired
            ),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub update: AppUpdate,
    pub status: QueueItemStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateQueue {
    pub items: Vec<QueueItem>,
    pub active: bool,
    pub stopping: bool,
    pub new_installs: bool,
}

impl UpdateQueue {
    pub fn running(&self) -> Option<&AppId> {
        self.items
            .iter()
            .find(|row| row.status == QueueItemStatus::Running)
            .map(|row| &row.update.id)
    }

    /// Resolves a past result when a standalone operation confirms this version or a newer one.
    /// The approved version and all other queue entries are preserved.
    pub fn resolve_individual_update(&mut self, id: &AppId, installed: &Version) -> bool {
        if self.active {
            return false;
        }
        let Some(row) = self.items.iter_mut().find(|row| &row.update.id == id) else {
            return false;
        };
        if installed.cmp_precedence(&row.update.version).is_lt()
            || !matches!(
                row.status,
                QueueItemStatus::Failed(_)
                    | QueueItemStatus::Stopped
                    | QueueItemStatus::OfferChanged
            )
        {
            return false;
        }
        row.status = QueueItemStatus::AlreadyCurrent;
        true
    }

    fn stop_waiting(&mut self) {
        for row in &mut self.items {
            if row.status == QueueItemStatus::Waiting {
                row.status = QueueItemStatus::Stopped;
            }
        }
    }
}

fn stops_queue(error: OpErrorKind) -> bool {
    matches!(
        error,
        OpErrorKind::SignatureInvalid
            | OpErrorKind::VersionRejected
            | OpErrorKind::CatalogInvalid
            | OpErrorKind::CatalogOutdated
            | OpErrorKind::DiskFull
            | OpErrorKind::NotWritable
            | OpErrorKind::HostNotAllowed
    )
}

impl Ctx {
    pub(crate) fn resolve_individual_update(&self, id: &AppId, installed: &Version) {
        let mut busy = self.lock_busy();
        if busy.queue.resolve_individual_update(id, installed) {
            self.send(Event::UpdateQueue(busy.queue.clone()));
        }
    }

    pub(crate) fn block_catalog_updates(&self, busy: &mut Busy, kind: OpErrorKind) {
        busy.catalog_block.get_or_insert(kind);
        if busy.queue.active && busy.queue_catalog_stop.is_none() {
            busy.queue_catalog_stop = Some(kind);
            busy.queue.stopping = true;
            busy.queue.stop_waiting();
            self.send(Event::UpdateQueue(busy.queue.clone()));
        }
    }

    /// Reserve the whole sequence on the command loop, before starting any asynchronous work.
    pub(crate) fn start_updates(self: &Arc<Self>, updates: Option<QueuePlan>) {
        {
            let mut busy = self.lock_busy();
            if busy.queue.active || busy.has_app_work() || busy.self_work_pending() {
                self.send(Event::UpdateQueueRejected(OpErrorKind::Busy));
                return;
            }
            if let Some(kind) = busy.catalog_block {
                self.send(Event::UpdateQueueRejected(kind));
                return;
            }
            busy.queue_catalog_stop = None;
            if let Some(plan) = updates {
                let (updates, approvals) = match plan {
                    QueuePlan::Updates(updates) => (updates, Vec::new()),
                    QueuePlan::Installs(approvals) => (
                        approvals
                            .iter()
                            .map(|approval| approval.update.clone())
                            .collect(),
                        approvals,
                    ),
                };
                let mut seen = HashSet::new();
                if updates.is_empty() || updates.iter().any(|update| !seen.insert(&update.id)) {
                    self.send(Event::UpdateQueueRejected(OpErrorKind::NotAvailable));
                    return;
                }
                busy.queue.new_installs = !approvals.is_empty();
                busy.install_approvals = approvals;
                busy.queue.items = updates
                    .into_iter()
                    .map(|update| QueueItem {
                        update,
                        status: QueueItemStatus::Waiting,
                    })
                    .collect();
            } else {
                let queue = &mut busy.queue;
                for row in &mut queue.items {
                    if row.status.can_retry() {
                        row.status = QueueItemStatus::Waiting;
                    }
                }
                if !queue
                    .items
                    .iter()
                    .any(|row| row.status == QueueItemStatus::Waiting)
                {
                    self.send(Event::UpdateQueueRejected(OpErrorKind::NotAvailable));
                    return;
                }
            }
            busy.queue.active = true;
            busy.queue.stopping = false;
            self.send(Event::UpdateQueue(busy.queue.clone()));
        }
        let ctx = self.clone();
        tokio::spawn(async move { ctx.run_updates().await });
    }

    pub(crate) fn stop_updates(&self) {
        let mut busy = self.lock_busy();
        let queue = &mut busy.queue;
        if queue.active && !queue.stopping {
            queue.stopping = true;
            queue.stop_waiting();
            self.send(Event::UpdateQueue(queue.clone()));
        }
    }

    async fn run_updates(self: Arc<Self>) {
        loop {
            let (index, update, install) = {
                let mut busy = self.lock_busy();
                let queue = &mut busy.queue;
                if *self.shutdown.borrow() {
                    queue.stop_waiting();
                }
                let Some(index) = queue
                    .items
                    .iter()
                    .position(|row| row.status == QueueItemStatus::Waiting)
                else {
                    queue.active = false;
                    queue.stopping = false;
                    self.send(Event::UpdateQueue(queue.clone()));
                    break;
                };
                queue.items[index].status = QueueItemStatus::Running;
                self.send(Event::UpdateQueue(queue.clone()));
                let update = queue.items[index].update.clone();
                (index, update, busy.install_approvals.get(index).cloned())
            };
            let ctx = self.clone();
            let approved = update.clone();
            let new_installs = install.is_some();
            let result = tokio::spawn(async move {
                let update = approved;
                let (guard, cancel) = ctx.acquire(&update.id, ReservationKind::Install, true)?;
                ctx.install(
                    &update.id,
                    guard,
                    cancel,
                    Some(&update.version),
                    install.as_ref(),
                    false,
                )
                .await
            })
            .await
            .unwrap_or_else(|e| {
                Err(OpError::other(format!(
                    "the app update failed unexpectedly: {e}"
                )))
            });

            if !new_installs && matches!(result, Ok(InstallOutcome::OfferChanged)) {
                self.invalidate_offer(&update);
            }
            self.emit_state();
            let mut busy = self.lock_busy();
            let queue = &mut busy.queue;
            queue.items[index].status = match result {
                Ok(InstallOutcome::Installed(_)) => QueueItemStatus::Updated,
                Ok(InstallOutcome::Current(_)) => QueueItemStatus::AlreadyCurrent,
                Ok(InstallOutcome::OfferChanged) => QueueItemStatus::OfferChanged,
                Err(err) => {
                    eprintln!("hedgerow: {err}");
                    if stops_queue(err.kind) {
                        queue.stop_waiting();
                    }
                    QueueItemStatus::Failed(err.kind)
                }
            };
            self.send(Event::UpdateQueue(queue.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_individual_install_below_the_approved_version_does_not_resolve_the_item() {
        let id = AppId::new("some-app").unwrap();
        let mut queue = UpdateQueue {
            items: vec![QueueItem {
                update: AppUpdate {
                    id: id.clone(),
                    version: Version::parse("1.2.3+build7").unwrap(),
                },
                status: QueueItemStatus::Stopped,
            }],
            ..UpdateQueue::default()
        };
        assert!(!queue.resolve_individual_update(&id, &Version::new(1, 2, 2)));
        assert!(queue.items[0].status.can_retry());
        assert!(queue.resolve_individual_update(&id, &Version::new(1, 2, 3)));
        assert_eq!(queue.items[0].status, QueueItemStatus::AlreadyCurrent);
        assert_eq!(
            queue.items[0].update.version,
            Version::parse("1.2.3+build7").unwrap()
        );
    }
}
