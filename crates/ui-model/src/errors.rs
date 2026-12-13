//! What a failure says to the user: one text per kind of failure, in both languages, with the
//! name of the app in it. The technical detail of an error (`OpError::detail`) is for the log and
//! for a bug report; it is never the message.

use hedgerow_backend::{OpError, OpErrorKind};

use crate::i18n::{tf, Locale};

/// The i18n key of the message of a kind of failure.
pub fn message_key(kind: OpErrorKind) -> &'static str {
    match kind {
        OpErrorKind::Offline => "error.offline",
        OpErrorKind::CatalogInvalid => "error.catalog_invalid",
        OpErrorKind::CatalogOutdated => "error.catalog_outdated",
        OpErrorKind::SignatureInvalid => "error.signature_invalid",
        OpErrorKind::VersionRejected => "error.version_rejected",
        OpErrorKind::HostNotAllowed => "error.host_not_allowed",
        OpErrorKind::AppRunning => "error.app_running",
        OpErrorKind::PermissionDenied => "error.permission_denied",
        OpErrorKind::ManagedElsewhere => "error.managed_elsewhere",
        OpErrorKind::NotAvailable => "error.not_available",
        OpErrorKind::LauncherTooOld => "error.launcher_too_old",
        OpErrorKind::LicenseRequired => "error.license_required",
        OpErrorKind::DiskFull => "error.disk_full",
        OpErrorKind::RateLimited => "error.rate_limited",
        OpErrorKind::Cancelled => "error.cancelled",
        OpErrorKind::NameTaken => "error.name_taken",
        OpErrorKind::Busy => "error.busy",
        OpErrorKind::NotWritable => "error.not_writable",
        OpErrorKind::Other => "error.other",
    }
}

/// The message for a failure. `app_name` is the display name of the app it is about (`""` for a
/// failure that is not about one app; the texts then read without it).
pub fn message_for(err: &OpError, app_name: &str, locale: Locale) -> String {
    let name = if app_name.is_empty() {
        crate::i18n::t(locale, "error.this_app")
    } else {
        app_name
    };
    let text = tf(locale, message_key(err.kind), &[("app", name)]);
    // "the app was not installed" starts a sentence.
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}
