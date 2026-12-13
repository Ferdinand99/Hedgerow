mod support;

use hedgerow_catalog::{
    freshness, load_verified, parse_and_validate, CatalogError, Freshness, SeenState,
};
use jiff::{SignedDuration, Timestamp};
use support::*;

fn d() -> SeenState {
    SeenState::default()
}

fn fixture_catalog() -> hedgerow_catalog::Catalog {
    parse_and_validate(&fixture_bytes()).unwrap()
}

fn cat_expiring(at: Timestamp) -> hedgerow_catalog::Catalog {
    let mut c = fixture_catalog();
    c.expires_at = at;
    c
}

fn cat_generated(at: Timestamp) -> hedgerow_catalog::Catalog {
    let mut c = fixture_catalog();
    c.generated_at = at;
    c.expires_at = at + SignedDuration::from_hours(24 * 30);
    c
}

#[test]
fn fresh_catalog_is_fresh() {
    assert_eq!(freshness(&fixture_catalog(), now()), Freshness::Fresh);
}

#[test]
fn expired_catalog_is_marked_expired() {
    let c = cat_expiring(now() - SignedDuration::from_secs(1));
    assert_eq!(freshness(&c, now()), Freshness::Expired);
}

#[test]
fn catalog_expiring_exactly_now_is_still_fresh() {
    assert_eq!(freshness(&cat_expiring(now()), now()), Freshness::Fresh);
}

#[test]
fn catalog_from_the_future_is_clock_suspect() {
    let c = cat_generated(now() + SignedDuration::from_hours(25));
    assert_eq!(freshness(&c, now()), Freshness::ClockSuspect);
}

#[test]
fn catalog_generated_exactly_24_hours_ahead_is_fresh() {
    let c = cat_generated(now() + SignedDuration::from_hours(24));
    assert_eq!(freshness(&c, now()), Freshness::Fresh);
}

#[test]
fn clock_far_in_the_past_is_clock_suspect() {
    let c = fixture_catalog();
    let year_2000: Timestamp = "2000-01-01T00:00:00Z".parse().unwrap();
    assert_eq!(freshness(&c, year_2000), Freshness::ClockSuspect);
}

#[test]
fn clock_far_in_the_future_is_expired() {
    let c = fixture_catalog();
    let year_2100: Timestamp = "2100-01-01T00:00:00Z".parse().unwrap();
    assert_eq!(freshness(&c, year_2100), Freshness::Expired);
}

#[test]
fn extreme_timestamps_do_not_panic() {
    let c = fixture_catalog();
    assert_eq!(freshness(&c, Timestamp::MAX), Freshness::Expired);
    assert_eq!(freshness(&c, Timestamp::MIN), Freshness::ClockSuspect);
}

#[test]
fn load_verified_reports_expired_and_still_loads() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let late: Timestamp = "2027-02-01T00:00:00Z".parse().unwrap();
    let v = load_verified(&ok, &sig, &keys(), late, &d()).unwrap();
    assert_eq!(v.freshness(), Freshness::Expired);
}

#[test]
fn load_verified_reports_clock_suspect_and_still_loads() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let early: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
    let v = load_verified(&ok, &sig, &keys(), early, &d()).unwrap();
    assert_eq!(v.freshness(), Freshness::ClockSuspect);
}

fn with_seq(seq: u64) -> (Vec<u8>, String) {
    let bytes = with(|v| v["seq"] = seq.into());
    let sig = sign_with(primary(), &bytes);
    (bytes, sig)
}

#[test]
fn lower_seq_is_rollback() {
    let (bytes, sig) = with_seq(100);
    let seen = SeenState {
        highest_seq: Some(200),
        ..d()
    };
    assert!(matches!(
        load_verified(&bytes, &sig, &keys(), now(), &seen),
        Err(CatalogError::Rollback {
            seen: 200,
            got: 100
        })
    ));
}

#[test]
fn same_seq_is_accepted() {
    let (bytes, sig) = with_seq(200);
    let seen = SeenState {
        highest_seq: Some(200),
        ..d()
    };
    assert!(load_verified(&bytes, &sig, &keys(), now(), &seen).is_ok());
}

#[test]
fn higher_seq_and_first_run_are_accepted() {
    let (bytes, sig) = with_seq(300);
    let seen = SeenState {
        highest_seq: Some(200),
        ..d()
    };
    assert!(load_verified(&bytes, &sig, &keys(), now(), &seen).is_ok());
    assert!(load_verified(&bytes, &sig, &keys(), now(), &d()).is_ok());
}

#[test]
fn seq_zero_is_rollback_after_any_seq() {
    let (bytes, sig) = with_seq(0);
    let seen = SeenState {
        highest_seq: Some(1),
        ..d()
    };
    assert!(matches!(
        load_verified(&bytes, &sig, &keys(), now(), &seen),
        Err(CatalogError::Rollback { .. })
    ));
}

#[test]
fn rollback_is_judged_after_the_signature() {
    // A low seq with a bad signature is a signature error: the seq of an unverified file means
    // nothing.
    let (bytes, _) = with_seq(100);
    let wrong = sign_with(other(), &bytes);
    let seen = SeenState {
        highest_seq: Some(200),
        ..d()
    };
    assert!(matches!(
        load_verified(&bytes, &wrong, &keys(), now(), &seen),
        Err(CatalogError::UnknownKey)
    ));
}

#[test]
fn an_old_catalog_replayed_after_a_newer_one_is_refused() {
    // Replay: the old file and its genuine signature, offered after a newer catalog was seen.
    let (old, old_sig) = with_seq(10);
    let (new, new_sig) = with_seq(20);
    let mut seen = d();
    let loaded = load_verified(&new, &new_sig, &keys(), now(), &seen).unwrap();
    seen.observe(&loaded);
    assert!(matches!(
        load_verified(&old, &old_sig, &keys(), now(), &seen),
        Err(CatalogError::Rollback { seen: 20, got: 10 })
    ));
}
