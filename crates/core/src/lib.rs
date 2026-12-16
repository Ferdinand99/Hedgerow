//! What the launcher does with the network and with the files it downloads.
//!
//! The launcher installs and runs nothing that is not verified against a Hedgerow key. This crate
//! holds the steps that lead up to that, and the type that proves they were taken:
//!
//! - [`net`]: HTTPS only, to a short list of hosts, with a size limit on every download. A
//!   redirect is checked against the same list at every hop. TLS is rustls with the Mozilla
//!   roots that are built into the program; there is no native-tls, no OpenSSL and no way to add
//!   a root (except in tests, behind the feature `test-support`).
//! - [`latest`]: the `latest.json` that the apps publish (the format of the Tauri updater), the
//!   choice of the file for this system and the decision whether an offer may be taken.
//! - [`artifact`]: [`verify_artifact`] checks a downloaded file against the minisign signature
//!   and the public key that the catalog gives for the app, and against what the signed trusted
//!   comment says about the file: the name must end as the kind of file requires and the version
//!   must be the one that was offered. It is the only way to make a [`VerifiedArtifact`], and the
//!   installation code takes nothing else.
//! - [`archive`]: [`extract_app_bundle`] unpacks a verified `.app.tar.gz` into a staging folder and
//!   refuses paths and links that lead out of the bundle, special files, setuid bits and archives
//!   that are too big.
//!
//! - [`status`]: what the launcher shows and allows for an app ([`app_view`]), from the catalog
//!   entry, what is installed and what `latest.json` offers. Also the words for an installed app
//!   ([`Installation`], [`Managed`], [`InstallKind`]), which the platform code fills in.
//! - [`license`]: the place for licences, which version 1 does not support (the store is empty).
//!
//! Only [`status`] looks at catalog entries (to say what may be done with an app). What is
//! verified and downloaded does not read the catalog: [`verify_artifact`] is given the public key
//! and the version as plain values, so that what is verified is exactly what the caller chose to
//! trust.

// The test hooks (a client that trusts a test root, a policy for a local server) must never be
// in a program that is shipped.
#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!("test-support must never be in a release build");

pub mod archive;
pub mod artifact;
pub mod latest;
pub mod license;
pub mod net;
pub mod status;

pub use archive::{app_bundle_space, extract_app_bundle, ArchiveError, ExtractLimits};
pub use artifact::{
    check_artifact_metadata, signed_file_name_hint, verify_artifact, ArtifactError, ArtifactKind,
    VerifiedArtifact, MAX_ARTIFACT_BYTES,
};
pub use latest::{
    check_offer, current_target, parse_latest, select_asset, select_asset_entry_for_arch,
    select_asset_for_arch, LatestManifest, Offer, PlatformAsset, Target, MAX_LATEST_BYTES,
};
pub use license::{verify_license, LicenseError, LicenseStore, VerifiedLicense};
pub use net::{net_error_from_io, Net, NetError, NetPolicy, MAX_SIGNATURE_BYTES};
pub use status::{
    app_view, Actions, AppStatus, AppView, InstallKind, Installation, Managed, UnavailableReason,
};
