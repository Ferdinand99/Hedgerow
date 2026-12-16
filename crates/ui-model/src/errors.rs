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
        OpErrorKind::RepairUnavailable => "repair.bundle_missing",
        OpErrorKind::NoInterruptedRepair => "repair.no_interruption",
        OpErrorKind::RepairCopyPresent => "repair.previous_copy",
    }
}

/// The i18n key of the message of a kind of failure that is not about one app (the catalog, the
/// launcher itself). Kinds whose text has no app in it share the key of the app version.
pub fn global_message_key(kind: OpErrorKind) -> &'static str {
    match kind {
        OpErrorKind::Offline => "error.offline",
        OpErrorKind::CatalogInvalid => "error.catalog_invalid",
        OpErrorKind::CatalogOutdated => "error.catalog_outdated",
        OpErrorKind::HostNotAllowed => "error.host_not_allowed",
        OpErrorKind::DiskFull => "error.disk_full",
        OpErrorKind::RateLimited => "error.rate_limited",
        OpErrorKind::NotWritable => "error.not_writable",
        OpErrorKind::SignatureInvalid => "error.global.signature_invalid",
        OpErrorKind::VersionRejected => "error.global.version_rejected",
        OpErrorKind::AppRunning => "error.global.app_running",
        OpErrorKind::PermissionDenied => "error.global.permission_denied",
        OpErrorKind::ManagedElsewhere => "error.global.managed_elsewhere",
        OpErrorKind::NotAvailable => "error.global.not_available",
        OpErrorKind::LauncherTooOld => "error.global.launcher_too_old",
        OpErrorKind::LicenseRequired => "error.global.license_required",
        OpErrorKind::Cancelled => "error.global.cancelled",
        OpErrorKind::NameTaken => "error.global.name_taken",
        OpErrorKind::Busy => "error.global.busy",
        OpErrorKind::Other => "error.global.other",
        OpErrorKind::RepairUnavailable => "repair.bundle_missing",
        OpErrorKind::NoInterruptedRepair => "repair.no_interruption",
        OpErrorKind::RepairCopyPresent => "repair.previous_copy",
    }
}

/// The message for a failure. `app_name` is the display name of the app it is about, or `None`
/// for a failure that is not about one app (the catalog, the folders of the launcher): those get
/// texts of their own, so that a catalog that fails its signature check is not reported as an app
/// that was not installed.
pub fn message_for(err: &OpError, app_name: Option<&str>, locale: Locale) -> String {
    let text = match app_name {
        Some(name) => tf(locale, message_key(err.kind), &[("app", name)]),
        None => crate::i18n::t(locale, global_message_key(err.kind)).to_string(),
    };
    // A name that starts a sentence may be written in lower case in the catalog.
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}
