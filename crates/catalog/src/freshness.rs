//! Whether the catalog is current, judged against the clock of the machine.

use jiff::{SignedDuration, Timestamp};

use crate::Catalog;

/// How far ahead of the clock a catalog may have been generated before the clock is suspected:
/// the generation time of a catalog is always in the past on a machine with a right clock, so a
/// little slack covers clocks that are a few hours off.
pub const CLOCK_SKEW_TOLERANCE: SignedDuration = SignedDuration::from_hours(24);

/// What the clock says about a catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    /// Past `expires_at`. The installed apps can still be opened; installing is blocked.
    Expired,
    /// The catalog was generated in the future of the clock, which means the clock is wrong (or,
    /// less likely, the catalog is). Treated like an expired catalog, with a hint about the clock.
    ClockSuspect,
}

/// The state of `c` at `now`. Never fails and never panics, whatever the two times are.
pub fn freshness(c: &Catalog, now: Timestamp) -> Freshness {
    if now > c.expires_at {
        return Freshness::Expired;
    }
    match now.checked_add(CLOCK_SKEW_TOLERANCE) {
        Ok(ahead) if ahead < c.generated_at => Freshness::ClockSuspect,
        _ => Freshness::Fresh,
    }
}
