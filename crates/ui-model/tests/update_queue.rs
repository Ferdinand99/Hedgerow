use hedgerow_backend::{
    AppId, AppUpdate, OpErrorKind, OpEvent, QueueItem, QueueItemStatus, UpdateQueue,
};
use hedgerow_ui_model::{queue_view, Locale};

fn row(app: &str, status: QueueItemStatus) -> QueueItem {
    QueueItem {
        update: AppUpdate {
            id: AppId::new(app).unwrap(),
            version: "1.2.3".parse().unwrap(),
        },
        status,
    }
}

#[test]
fn active_queue_shows_progress_and_offers_stop_only_when_work_is_waiting() {
    let mut queue = UpdateQueue {
        items: vec![
            row("nimble-newt", QueueItemStatus::Running),
            row("patient-partridge", QueueItemStatus::Waiting),
        ],
        active: true,
        stopping: false,
        new_installs: false,
    };
    let view = queue_view(
        &queue,
        ToString::to_string,
        Some(&OpEvent::Installing),
        Locale::Nb,
    );
    assert!(view.can_stop);
    assert!(!view.can_retry);
    assert_eq!(view.progress, "0 av 2 behandlet");
    assert_eq!(view.rows.len(), 2);
    assert_ne!(view.rows[0].status, view.rows[1].status);

    queue.items[1].status = QueueItemStatus::Stopped;
    queue.stopping = true;
    let view = queue_view(&queue, ToString::to_string, None, Locale::En);
    assert!(!view.can_stop);
    assert!(!view.can_retry);
}

#[test]
fn a_terminal_queue_preserves_results_and_only_retries_remaining_eligible_items() {
    let mut queue = UpdateQueue {
        items: vec![
            row("nimble-newt", QueueItemStatus::Updated),
            row(
                "patient-partridge",
                QueueItemStatus::Failed(OpErrorKind::AppRunning),
            ),
        ],
        active: false,
        stopping: false,
        new_installs: false,
    };
    let view = queue_view(&queue, ToString::to_string, None, Locale::Nb);
    assert!(!view.can_stop);
    assert!(view.can_retry);
    assert_eq!(view.rows[0].status, "Oppdatert");
    assert_eq!(view.rows[1].status, "Lukk appen og prøv igjen.");
    assert!(view.rows[1].failed);

    queue.items[1].status = QueueItemStatus::OfferChanged;
    assert!(!queue_view(&queue, ToString::to_string, None, Locale::En).can_retry);
    queue.items[1].status = QueueItemStatus::Stopped;
    let stopped = queue_view(&queue, ToString::to_string, None, Locale::En);
    assert!(stopped.can_retry);
    assert_eq!(stopped.progress, "Finished · 1 of 2 processed");
}
