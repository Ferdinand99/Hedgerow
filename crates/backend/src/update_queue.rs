//! A user-approved, in-memory sequence of app updates.

use std::collections::HashSet;
use std::sync::Arc;

use hedgerow_catalog::AppId;
use semver::Version;

use crate::engine::{Busy, Ctx};
use crate::errors::{OpError, OpErrorKind};
use crate::ops::InstallOutcome;
use crate::Event;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdate {
    pub id: AppId,
    pub version: Version,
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
}

impl UpdateQueue {
    pub fn running(&self) -> Option<&AppId> {
        self.items
            .iter()
            .find(|row| row.status == QueueItemStatus::Running)
            .map(|row| &row.update.id)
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
    pub(crate) fn start_updates(self: &Arc<Self>, updates: Option<Vec<AppUpdate>>) {
        {
            let mut busy = self.lock_busy();
            if busy.queue.active || !busy.apps.is_empty() || busy.self_work_pending() {
                self.send(Event::UpdateQueueRejected(OpErrorKind::Busy));
                return;
            }
            if let Some(kind) = busy.catalog_block {
                self.send(Event::UpdateQueueRejected(kind));
                return;
            }
            busy.queue_catalog_stop = None;
            let queue = &mut busy.queue;
            if let Some(updates) = updates {
                let mut seen = HashSet::new();
                if updates.is_empty() || updates.iter().any(|update| !seen.insert(&update.id)) {
                    self.send(Event::UpdateQueueRejected(OpErrorKind::NotAvailable));
                    return;
                }
                queue.items = updates
                    .into_iter()
                    .map(|update| QueueItem {
                        update,
                        status: QueueItemStatus::Waiting,
                    })
                    .collect();
            } else {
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
            queue.active = true;
            queue.stopping = false;
            self.send(Event::UpdateQueue(queue.clone()));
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
            let (index, update) = {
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
                (index, queue.items[index].update.clone())
            };
            let ctx = self.clone();
            let approved = update.clone();
            let result = tokio::spawn(async move {
                let update = approved;
                let (guard, cancel) = ctx.acquire(&update.id, true, true)?;
                ctx.install(&update.id, guard, cancel, Some(&update.version))
                    .await
            })
            .await
            .unwrap_or_else(|e| {
                Err(OpError::other(format!(
                    "the app update failed unexpectedly: {e}"
                )))
            });

            if matches!(result, Ok(InstallOutcome::OfferChanged)) {
                self.invalidate_offer(&update);
            }
            self.emit_state();
            let mut busy = self.lock_busy();
            let queue = &mut busy.queue;
            queue.items[index].status = match result {
                Ok(InstallOutcome::Installed) => QueueItemStatus::Updated,
                Ok(InstallOutcome::Current) => QueueItemStatus::AlreadyCurrent,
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
