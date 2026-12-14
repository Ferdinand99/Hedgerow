//! Numbers, sizes and times as the window writes them.

use std::time::Duration;

use crate::i18n::{t, tf, Locale};

/// A size in bytes as `512 KB`, `8,4 MB` or `29 MB` (1024 based, the way the systems show it).
/// Norwegian uses a comma for the decimal point.
pub fn bytes_label(bytes: u64, locale: Locale) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    let (number, unit) = if value >= GB {
        (value / GB, "GB")
    } else if value >= MB {
        (value / MB, "MB")
    } else {
        (value / KB, "KB")
    };
    let text = if number >= 10.0 || unit == "KB" {
        format!("{}", number.round() as u64)
    } else {
        format!("{number:.1}")
    };
    let text = match locale {
        Locale::Nb => text.replace('.', ","),
        Locale::En => text,
    };
    format!("{text} {unit}")
}

/// The part of a size that is written before the unit when two sizes in the same unit are shown
/// (`18` in `18 of 29 MB`). Falls back to two full labels when the units differ.
pub fn progress_sizes(received: u64, total: Option<u64>, locale: Locale) -> String {
    match total {
        None => bytes_label(received, locale),
        Some(total) => {
            let (done, all) = (bytes_label(received, locale), bytes_label(total, locale));
            let (done_number, done_unit) = split_unit(&done);
            let (_, all_unit) = split_unit(&all);
            let done_text = if done_unit == all_unit {
                done_number
            } else {
                &done
            };
            tf(locale, "dl.of", &[("done", done_text), ("total", &all)])
        }
    }
}

fn split_unit(label: &str) -> (&str, &str) {
    label.rsplit_once(' ').unwrap_or((label, ""))
}

/// The share that is done, from 0 to 1. `None` when the total is not known (or is zero).
pub fn fraction(received: u64, total: Option<u64>) -> Option<f32> {
    let total = total.filter(|total| *total > 0)?;
    Some((received as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// The share that is done in whole percent, from 0 to 100.
pub fn percent(received: u64, total: Option<u64>) -> Option<u8> {
    fraction(received, total).map(|f| (f * 100.0).floor() as u8)
}

/// How long the rest of a download takes at the speed so far. `None` while it is too early to
/// say (nothing received, or less than a second gone) or when the total is not known.
pub fn eta(received: u64, total: Option<u64>, elapsed: Duration) -> Option<Duration> {
    let total = total?;
    if received == 0 || elapsed < Duration::from_secs(1) || received >= total {
        return None;
    }
    let seconds = elapsed.as_secs_f64() * (total - received) as f64 / received as f64;
    Some(Duration::from_secs_f64(seconds.ceil().min(99.0 * 3600.0)))
}

/// `12 s`, `3 min` or `2 t` (hours), the way the time left is written.
pub fn duration_label(d: Duration, locale: Locale) -> String {
    let seconds = d.as_secs();
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        format!("{} min", seconds.div_ceil(60))
    } else {
        let hours = seconds.div_ceil(3600);
        match locale {
            Locale::Nb => format!("{hours} t"),
            Locale::En => format!("{hours} h"),
        }
    }
}

/// `12 s left` / `12 s igjen`.
pub fn time_left_label(d: Duration, locale: Locale) -> String {
    tf(locale, "dl.left", &[("time", &duration_label(d, locale))])
}

/// The greeting of the home page for an hour of the day (0 to 23, local time).
pub fn greeting(hour: u8, locale: Locale) -> &'static str {
    let key = match hour {
        5..=9 => "greeting.morning",
        10..=16 => "greeting.day",
        17..=22 => "greeting.evening",
        _ => "greeting.night",
    };
    t(locale, key)
}

/// The date of a catalog as `2026-12-14` (UTC; the catalog has no time zone of its own).
pub fn date_label(ts: jiff::Timestamp) -> String {
    ts.strftime("%Y-%m-%d").to_string()
}
