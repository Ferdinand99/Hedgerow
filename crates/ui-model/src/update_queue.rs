//! Localized progress and results for app updates.

use hedgerow_backend::{AppId, OpError, OpErrorKind, OpEvent, QueueItemStatus, UpdateQueue};

use crate::errors::message_for;
use crate::format;
use crate::i18n::{t, tf, Locale};

pub struct QueueRow {
    pub id: AppId,
    pub title: String,
    pub status: String,
    pub failed: bool,
}

pub struct QueueView {
    pub progress: String,
    pub rows: Vec<QueueRow>,
    pub can_stop: bool,
    pub can_retry: bool,
}

pub fn queue_view(
    queue: &UpdateQueue,
    name: impl Fn(&AppId) -> String,
    progress: Option<&OpEvent>,
    locale: Locale,
) -> QueueView {
    let finished = queue
        .items
        .iter()
        .filter(|row| {
            matches!(
                row.status,
                QueueItemStatus::Updated
                    | QueueItemStatus::AlreadyCurrent
                    | QueueItemStatus::OfferChanged
                    | QueueItemStatus::Failed(_)
            )
        })
        .count();
    let progress_label = tf(
        locale,
        if queue.active {
            "queue.progress"
        } else {
            "queue.finished"
        },
        &[
            ("finished", &finished.to_string()),
            ("total", &queue.items.len().to_string()),
        ],
    );
    let rows = queue
        .items
        .iter()
        .map(|row| {
            let title = name(&row.update.id);
            let status = match row.status {
                QueueItemStatus::Waiting => t(locale, "queue.waiting").into(),
                QueueItemStatus::Running => match progress {
                    Some(OpEvent::Downloading { received, total }) => tf(
                        locale,
                        "queue.downloading",
                        &[("size", &format::progress_sizes(*received, *total, locale))],
                    ),
                    Some(OpEvent::Verifying) => t(locale, "progress.verifying").into(),
                    Some(OpEvent::Installing) => t(locale, "progress.installing").into(),
                    None => t(locale, "queue.checking").into(),
                },
                QueueItemStatus::Updated => t(
                    locale,
                    if queue.new_installs {
                        "install_queue.installed"
                    } else {
                        "queue.updated"
                    },
                )
                .into(),
                QueueItemStatus::AlreadyCurrent => t(locale, "queue.current").into(),
                QueueItemStatus::OfferChanged => t(locale, "queue.offer_changed").into(),
                QueueItemStatus::Failed(OpErrorKind::AppRunning) => {
                    t(locale, "queue.close_app").into()
                }
                QueueItemStatus::Failed(kind) => {
                    message_for(&OpError::new(kind, ""), Some(&title), locale)
                }
                QueueItemStatus::Stopped => t(locale, "queue.not_started").into(),
            };
            QueueRow {
                id: row.update.id.clone(),
                title: format!("{title} {}", row.update.version),
                status,
                failed: matches!(
                    row.status,
                    QueueItemStatus::Failed(_) | QueueItemStatus::OfferChanged
                ),
            }
        })
        .collect();
    QueueView {
        progress: progress_label,
        rows,
        can_stop: queue.active
            && !queue.stopping
            && queue
                .items
                .iter()
                .any(|row| row.status == QueueItemStatus::Waiting),
        can_retry: !queue.active && queue.items.iter().any(|row| row.status.can_retry()),
    }
}
