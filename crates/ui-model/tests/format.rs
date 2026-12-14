use std::time::Duration;

use hedgerow_ui_model::{format, Locale};

#[test]
fn sizes_are_written_in_the_unit_that_fits() {
    assert_eq!(format::bytes_label(512 * 1024, Locale::En), "512 KB");
    assert_eq!(format::bytes_label(29 * 1024 * 1024, Locale::En), "29 MB");
    assert_eq!(format::bytes_label(8_800_000, Locale::En), "8.4 MB");
    assert_eq!(format::bytes_label(8_800_000, Locale::Nb), "8,4 MB");
    assert_eq!(
        format::bytes_label(3 * 1024 * 1024 * 1024, Locale::En),
        "3.0 GB"
    );
}

#[test]
fn two_sizes_in_the_same_unit_share_it() {
    let mb = 1024 * 1024;
    assert_eq!(
        format::progress_sizes(18 * mb, Some(29 * mb), Locale::En),
        "18 of 29 MB"
    );
    assert_eq!(
        format::progress_sizes(18 * mb, Some(29 * mb), Locale::Nb),
        "18 av 29 MB"
    );
    assert_eq!(
        format::progress_sizes(512, Some(29 * mb), Locale::En),
        "1 KB of 29 MB"
    );
    assert_eq!(format::progress_sizes(18 * mb, None, Locale::En), "18 MB");
}

#[test]
fn percent_and_fraction() {
    assert_eq!(format::fraction(50, Some(100)), Some(0.5));
    assert_eq!(format::percent(62, Some(100)), Some(62));
    assert_eq!(format::percent(1, Some(3)), Some(33));
    assert_eq!(format::fraction(5, None), None);
    assert_eq!(format::fraction(5, Some(0)), None);
    assert_eq!(format::fraction(200, Some(100)), Some(1.0));
}

#[test]
fn time_left_needs_a_second_of_data() {
    assert_eq!(format::eta(0, Some(100), Duration::from_secs(5)), None);
    assert_eq!(format::eta(10, Some(100), Duration::from_millis(500)), None);
    assert_eq!(format::eta(10, None, Duration::from_secs(5)), None);
    assert_eq!(format::eta(100, Some(100), Duration::from_secs(5)), None);
    // 10 % in 5 s: 45 s more.
    assert_eq!(
        format::eta(10, Some(100), Duration::from_secs(5)),
        Some(Duration::from_secs(45))
    );
}

#[test]
fn durations_are_short() {
    assert_eq!(
        format::duration_label(Duration::from_secs(12), Locale::En),
        "12 s"
    );
    assert_eq!(
        format::duration_label(Duration::from_secs(61), Locale::En),
        "2 min"
    );
    assert_eq!(
        format::duration_label(Duration::from_secs(7200), Locale::Nb),
        "2 t"
    );
    assert_eq!(
        format::duration_label(Duration::from_secs(7200), Locale::En),
        "2 h"
    );
    assert_eq!(
        format::time_left_label(Duration::from_secs(12), Locale::En),
        "12 s left"
    );
    assert_eq!(
        format::time_left_label(Duration::from_secs(12), Locale::Nb),
        "12 s igjen"
    );
}

#[test]
fn greetings_follow_the_hour() {
    assert_eq!(format::greeting(7, Locale::Nb), "God morgen");
    assert_eq!(format::greeting(12, Locale::Nb), "God dag");
    assert_eq!(format::greeting(20, Locale::Nb), "God kveld");
    assert_eq!(format::greeting(2, Locale::En), "Good night");
    assert_eq!(format::greeting(23, Locale::En), "Good night");
}

#[test]
fn a_date_is_written_with_the_year_first() {
    let ts: jiff::Timestamp = "2026-12-13T23:59:00Z".parse().unwrap();
    assert_eq!(format::date_label(ts), "2026-12-13");
}
