//! `latest.json` in the format of the Tauri updater: reading it, choosing the file for this
//! system and deciding whether an offer is acceptable. The fixture is synthetic: it has the shape
//! of the file that tauri-action publishes (asset addresses on api.github.com, one entry per
//! system and kind of file), and its signatures are made-up text.

mod support;

use hedgerow_core::{
    check_offer, current_target, parse_latest, select_asset, select_asset_entry_for_arch,
    select_asset_for_arch, ArtifactError, LatestManifest, Offer, Target, MAX_LATEST_BYTES,
};
use serde_json::{json, Value};
use support::ver;

const FIXTURE: &[u8] = include_bytes!("fixtures/tauri-latest.json");

fn manifest() -> LatestManifest {
    parse_latest(FIXTURE).expect("the fixture is a valid latest.json")
}

fn fixture_json() -> Value {
    serde_json::from_slice(FIXTURE).unwrap()
}

fn manifest_with(platforms: &[&str]) -> LatestManifest {
    let mut v = fixture_json();
    let all = v["platforms"].as_object().unwrap().clone();
    let kept: serde_json::Map<String, Value> = all
        .into_iter()
        .filter(|(k, _)| platforms.contains(&k.as_str()))
        .collect();
    v["platforms"] = Value::Object(kept);
    parse_latest(&serde_json::to_vec(&v).unwrap()).unwrap()
}

fn offered(version: &str) -> LatestManifest {
    let mut v = fixture_json();
    v["version"] = json!(version);
    parse_latest(&serde_json::to_vec(&v).unwrap()).unwrap()
}

// ---- reading -------------------------------------------------------------------------------

#[test]
fn the_fixture_is_read() {
    let m = manifest();
    assert_eq!(m.version, ver("1.2.3"));
    assert!(m.notes.starts_with("## 1.2.3"));
    assert_eq!(m.pub_date.as_deref(), Some("2026-01-02T03:04:05.678Z"));
    assert_eq!(m.platforms.len(), 8);
}

#[test]
fn notes_and_date_may_be_missing() {
    let m = parse_latest(br#"{"version":"1.0.0","platforms":{}}"#).unwrap();
    assert_eq!(m.notes, "");
    assert_eq!(m.pub_date, None);
    assert!(m.platforms.is_empty());
}

#[test]
fn a_leading_v_in_the_version_is_accepted() {
    let m = parse_latest(br#"{"version":"v2.0.1","platforms":{}}"#).unwrap();
    assert_eq!(m.version, ver("2.0.1"));
}

#[test]
fn unknown_fields_are_ignored() {
    let mut v = fixture_json();
    v["future"] = json!({"a": 1});
    v["platforms"]["windows-x86_64-nsis"]["size"] = json!(12345);
    assert!(parse_latest(&serde_json::to_vec(&v).unwrap()).is_ok());
}

#[test]
fn broken_manifests_are_refused() {
    for (what, bytes) in [
        ("not json", b"<html>".to_vec()),
        ("empty", Vec::new()),
        ("no version", br#"{"platforms":{}}"#.to_vec()),
        (
            "version not semver",
            br#"{"version":"latest","platforms":{}}"#.to_vec(),
        ),
        (
            "version a number",
            br#"{"version":3,"platforms":{}}"#.to_vec(),
        ),
        ("no platforms", br#"{"version":"1.0.0"}"#.to_vec()),
        (
            "platforms a list",
            br#"{"version":"1.0.0","platforms":[]}"#.to_vec(),
        ),
        ("array at the top", b"[]".to_vec()),
    ] {
        assert!(
            matches!(parse_latest(&bytes), Err(ArtifactError::BadManifest(_))),
            "{what}"
        );
    }
}

#[test]
fn an_oversized_manifest_is_refused() {
    let mut bytes = br#"{"version":"1.0.0","notes":""#.to_vec();
    bytes.extend(std::iter::repeat_n(b'a', MAX_LATEST_BYTES));
    bytes.extend_from_slice(br#"","platforms":{}}"#);
    assert!(matches!(
        parse_latest(&bytes),
        Err(ArtifactError::BadManifest(_))
    ));
}

#[test]
fn entries_that_cannot_be_used_are_dropped_and_do_not_spoil_the_rest() {
    let mut v = fixture_json();
    v["platforms"]["windows-x86_64-nsis"]["url"] = json!("http://api.github.com/x");
    v["platforms"]["linux-x86_64"]["url"] = json!("not a url");
    v["platforms"]["darwin-universal"]["signature"] = json!("a".repeat(5000));
    v["platforms"]["darwin-aarch64"] = json!({"url": "https://api.github.com/x"});
    v["platforms"]["darwin-x86_64"] = json!("nonsense");
    v["platforms"]["windows-x86_64-msi"]["url"] = json!("ftp://api.github.com/x");
    let m = parse_latest(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(!m.platforms.contains_key("windows-x86_64-nsis"));
    assert!(!m.platforms.contains_key("linux-x86_64"));
    assert!(!m.platforms.contains_key("darwin-universal"));
    assert!(!m.platforms.contains_key("darwin-aarch64"));
    assert!(!m.platforms.contains_key("darwin-x86_64"));
    assert!(!m.platforms.contains_key("windows-x86_64-msi"));
    assert!(select_asset(&m, Target::WindowsX64).is_ok());
    assert!(matches!(
        select_asset(&m, Target::MacUniversal),
        Err(ArtifactError::BadSignatureEncoding)
    ));
}

// ---- choosing the file ---------------------------------------------------------------------

#[test]
fn picks_nsis_on_windows() {
    let m = manifest();
    let asset = select_asset(&m, Target::WindowsX64).unwrap();
    assert_eq!(
        asset.url.as_str(),
        "https://api.github.com/repos/Ferdinand99/Example-App/releases/assets/1002"
    );
}

#[test]
fn windows_falls_back_to_the_plain_key() {
    let m = manifest_with(&["windows-x86_64", "windows-x86_64-msi"]);
    let asset = select_asset(&m, Target::WindowsX64).unwrap();
    assert!(asset.url.as_str().ends_with("/assets/1003"));
    // The MSI key alone is never taken for the installer.
    let m = manifest_with(&["windows-x86_64-msi"]);
    assert!(matches!(
        select_asset(&m, Target::WindowsX64),
        Err(ArtifactError::NoAssetForPlatform)
    ));
}

#[test]
fn picks_universal_on_mac() {
    let m = manifest();
    let asset = select_asset(&m, Target::MacUniversal).unwrap();
    assert!(asset.url.as_str().ends_with("/assets/2001"));
}

#[test]
fn mac_falls_back_to_the_key_of_this_architecture() {
    let m = manifest_with(&["darwin-aarch64"]);
    assert_eq!(
        select_asset_entry_for_arch(&m, Target::MacUniversal, "aarch64")
            .unwrap()
            .0,
        "darwin-aarch64",
    );
    assert!(matches!(
        select_asset_for_arch(&m, Target::MacUniversal, "x86_64"),
        Err(ArtifactError::NoAssetForPlatform)
    ));
    let m = manifest_with(&["darwin-x86_64"]);
    assert_eq!(
        select_asset_entry_for_arch(&m, Target::MacUniversal, "x86_64")
            .unwrap()
            .0,
        "darwin-x86_64",
    );
    assert!(matches!(
        select_asset_for_arch(&m, Target::MacUniversal, "riscv64"),
        Err(ArtifactError::NoAssetForPlatform)
    ));
}

#[test]
fn universal_wins_over_the_architecture_keys_and_the_app_keys_are_not_used() {
    let m = manifest();
    for arch in ["aarch64", "x86_64"] {
        let (key, asset) = select_asset_entry_for_arch(&m, Target::MacUniversal, arch).unwrap();
        assert_eq!(key, "darwin-universal");
        assert!(asset.url.as_str().ends_with("/assets/2001"));
    }
    let m = manifest_with(&["darwin-universal-app"]);
    assert!(matches!(
        select_asset(&m, Target::MacUniversal),
        Err(ArtifactError::NoAssetForPlatform)
    ));
}

#[test]
fn missing_platform_is_reported() {
    let win_only = manifest_with(&["windows-x86_64-nsis"]);
    assert!(matches!(
        select_asset(&win_only, Target::MacUniversal),
        Err(ArtifactError::NoAssetForPlatform)
    ));
    let mac_only = manifest_with(&["darwin-universal"]);
    assert!(matches!(
        select_asset(&mac_only, Target::WindowsX64),
        Err(ArtifactError::NoAssetForPlatform)
    ));
}

#[test]
fn the_target_is_known_only_on_the_supported_systems() {
    #[cfg(all(windows, target_arch = "x86_64"))]
    assert_eq!(current_target(), Some(Target::WindowsX64));
    #[cfg(target_os = "macos")]
    assert_eq!(current_target(), Some(Target::MacUniversal));
    #[cfg(not(any(all(windows, target_arch = "x86_64"), target_os = "macos")))]
    assert_eq!(current_target(), None);
}

// ---- the offer -----------------------------------------------------------------------------

#[test]
fn offer_below_min_version_is_refused() {
    let r = check_offer(&offered("0.2.0"), &ver("0.3.0"), None);
    assert!(matches!(
        r,
        Err(ArtifactError::BelowMinVersion { offered, min })
            if offered == ver("0.2.0") && min == ver("0.3.0")
    ));
    // Even when the installed version is older still: the offer itself is below the minimum.
    assert!(matches!(
        check_offer(&offered("0.2.0"), &ver("0.3.0"), Some(&ver("0.1.0"))),
        Err(ArtifactError::BelowMinVersion { .. })
    ));
}

#[test]
fn offer_never_downgrades() {
    let r = check_offer(&offered("0.3.0"), &ver("0.1.0"), Some(&ver("0.4.0")));
    assert!(matches!(
        r,
        Err(ArtifactError::Downgrade { offered, installed })
            if offered == ver("0.3.0") && installed == ver("0.4.0")
    ));
}

#[test]
fn equal_version_is_up_to_date() {
    assert_eq!(
        check_offer(&offered("0.3.0"), &ver("0.1.0"), Some(&ver("0.3.0"))).unwrap(),
        Offer::UpToDate
    );
}

#[test]
fn a_newer_offer_is_available() {
    assert_eq!(
        check_offer(&offered("0.3.0"), &ver("0.1.0"), Some(&ver("0.2.9"))).unwrap(),
        Offer::Available(ver("0.3.0"))
    );
    assert_eq!(
        check_offer(&offered("0.3.0"), &ver("0.3.0"), None).unwrap(),
        Offer::Available(ver("0.3.0"))
    );
}

#[test]
fn a_prerelease_is_older_than_its_release() {
    assert!(matches!(
        check_offer(&offered("1.0.0-rc.1"), &ver("0.1.0"), Some(&ver("1.0.0"))),
        Err(ArtifactError::Downgrade { .. })
    ));
    assert_eq!(
        check_offer(&offered("1.0.0"), &ver("0.1.0"), Some(&ver("1.0.0-rc.1"))).unwrap(),
        Offer::Available(ver("1.0.0"))
    );
}

#[test]
fn build_metadata_does_not_make_a_version_newer() {
    assert_eq!(
        check_offer(&offered("1.0.0+b2"), &ver("0.1.0"), Some(&ver("1.0.0+b1"))).unwrap(),
        Offer::UpToDate
    );
}
