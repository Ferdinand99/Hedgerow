//! Tracks the one native authorization prompt, even if the worker stops waiting for it.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use super::{CheckId, Delivery};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Granted,
    Denied,
    Failed,
}

#[derive(Default)]
pub(super) struct Prompt {
    pending: Option<Receiver<Decision>>,
    asked_on: Option<CheckId>,
    declined: bool,
}

impl Prompt {
    pub(super) fn request(
        &mut self,
        check: CheckId,
        delivery: &Delivery,
        timeout: Duration,
        start: impl FnOnce(SyncSender<Decision>),
    ) -> bool {
        if !delivery.eligible() || self.declined {
            return false;
        }
        if self.pending.is_none() {
            if self.asked_on == Some(check) {
                return false;
            }
            let (send, receive) = mpsc::sync_channel(1);
            if !delivery.eligible() {
                return false;
            }
            self.asked_on = Some(check);
            start(send);
            self.pending = Some(receive);
        }

        let deadline = Instant::now() + timeout;
        while delivery.eligible() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let receive = self
                .pending
                .as_ref()
                .expect("start or reuse the authorization prompt");
            match receive.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(decision) => {
                    self.pending = None;
                    self.declined = decision == Decision::Denied;
                    return decision == Decision::Granted && delivery.eligible();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.pending = None;
                    return false;
                }
                Err(mpsc::RecvTimeoutError::Timeout) if remaining.is_zero() => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        // The platform may still be waiting for the user. Retain its reply channel and
        // never start another prompt just because this specific offer was cancelled.
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::OPEN;
    use jiff::Timestamp;
    use std::sync::atomic::AtomicU8;

    fn ticket() -> Delivery {
        Delivery {
            state: AtomicU8::new(OPEN),
            expires_at: Timestamp::MAX,
            clock: Timestamp::now,
        }
    }

    fn check(generation: u64) -> CheckId {
        CheckId {
            generation,
            checked_at: "2026-12-14T12:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn a_transient_prompt_error_retries_on_a_new_generation_at_the_same_time() {
        let delivery = ticket();
        let mut prompt = Prompt::default();
        let first = check(1);
        let second = check(2);
        let third = check(3);
        let mut starts = 0;
        assert!(!prompt.request(first, &delivery, Duration::ZERO, |send| {
            starts += 1;
            send.send(Decision::Failed).unwrap();
        }));
        assert_eq!(starts, 1);
        assert!(!prompt.request(first, &delivery, Duration::ZERO, |_| panic!("same check")));
        assert!(!prompt.request(second, &delivery, Duration::ZERO, |send| {
            starts += 1;
            send.send(Decision::Denied).unwrap();
        }));
        assert!(!prompt.request(third, &delivery, Duration::ZERO, |_| panic!("denied")));
        assert_eq!(starts, 2);
    }

    #[test]
    fn opt_out_before_prompt_start_and_a_late_permission_reply_never_start_duplicate_prompts() {
        let cancelled = ticket();
        cancelled.cancel();
        let mut prompt = Prompt::default();
        let first = check(1);
        let second = check(2);
        assert!(!prompt.request(first, &cancelled, Duration::ZERO, |_| panic!("opted out")));
        let delivery = ticket();
        let mut reply = None;
        assert!(!prompt.request(first, &delivery, Duration::ZERO, |send| reply = Some(send)));
        assert!(
            !prompt.request(second, &delivery, Duration::ZERO, |_| panic!(
                "duplicate outstanding prompt"
            ))
        );
        reply.unwrap().send(Decision::Granted).unwrap();
        assert!(
            prompt.request(second, &delivery, Duration::ZERO, |_| panic!(
                "duplicate prompt"
            ))
        );
    }
}
