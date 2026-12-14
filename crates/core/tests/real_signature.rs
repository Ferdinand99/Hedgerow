//! A real release of a Hedgerow app: Nimble Newt 0.5.0.
//!
//! The fixture is the `latest.json` of that release, as GitHub serves it, and the key is the
//! public key from the app's `tauri.conf.json`. Both are public, and signatures and public keys
//! are fine to keep in the repository. The installer itself is not here (it is tens of megabytes),
//! so the file is not hashed; what this checks is that the real encodings are what the code
//! expects: the signature and the key decode, the key id in the signature is the id of the key,
//! and the signed `file:` and `version:` can be read.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_core::{
    parse_latest, select_asset_for_arch, verify_artifact, ArtifactError, ArtifactKind, Target,
};
use minisign_verify::Signature;

/// `plugins.updater.pubkey` of Nimble Newt (src-tauri/tauri.conf.json).
const NN_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEExMTA5OEI0NjQyRTNDMkIKUldRclBDNWt0SmdRb1N0R01tTzVxcUk1ZUxzMDJRdnM1K0RGVDg2Yi9xbXUzS2lJUDhMYi9nWEwK";
const LATEST: &[u8] = include_bytes!("fixtures/nimble-newt-v0.5.0/latest.json");

fn text_of(b64: &str) -> String {
    String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap()
}

/// The 8 bytes of the key id in a minisign file line, as the 16 hex digits minisign writes
/// (the bytes are stored in the reverse order).
fn key_id_of_line(line: &str) -> String {
    let bytes = STANDARD.decode(line.trim()).unwrap();
    bytes[2..10]
        .iter()
        .rev()
        .map(|b| format!("{b:02X}"))
        .collect()
}

#[test]
fn real_nn_signature_matches_the_key_and_names_file_and_version() {
    let manifest = parse_latest(LATEST).expect("the real latest.json is read");
    assert_eq!(manifest.version.to_string(), "0.5.0");
    let asset = select_asset_for_arch(&manifest, Target::WindowsX64, "").unwrap();
    assert_eq!(
        asset.url.as_str(),
        "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/846185330"
    );

    // The signature file: comment, signature line, trusted comment, global signature.
    let sig_text = text_of(&asset.signature);
    let signature = Signature::decode(&sig_text).expect("the real signature decodes");
    let sig_key_id = key_id_of_line(sig_text.lines().nth(1).unwrap());

    // The key file: comment (which also names the key), key line.
    let key_text = text_of(NN_PUBKEY);
    let key_line = key_text.lines().nth(1).unwrap();
    assert_eq!(
        key_id_of_line(key_line),
        sig_key_id,
        "the signature is by this key"
    );
    assert!(
        key_text.lines().next().unwrap().ends_with(&sig_key_id),
        "the comment of the key file names the same id"
    );

    // What the signed comment says about the file.
    let fields: Vec<&str> = signature.trusted_comment().split('\t').collect();
    assert_eq!(fields.len(), 3, "{fields:?}");
    assert!(fields[0].starts_with("timestamp:"));
    assert_eq!(fields[1], "file:Nimble Newt_0.5.0_x64-setup.exe");
    assert_eq!(fields[2], "version:0.5.0");
    assert!(fields[1].ends_with(ArtifactKind::NsisSetup.file_suffix()));
}

#[test]
fn real_nn_signature_is_checked_against_the_file_and_not_refused_as_malformed() {
    // Some other bytes under the real signature: the key and the signature are accepted as what
    // they are, and the answer is that the file is not the one that was signed.
    let manifest = parse_latest(LATEST).unwrap();
    let asset = select_asset_for_arch(&manifest, Target::WindowsX64, "").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("download");
    std::fs::write(&path, b"not the installer").unwrap();
    let result = verify_artifact(
        &path,
        &asset.signature,
        NN_PUBKEY,
        &manifest.version,
        ArtifactKind::NsisSetup,
    );
    assert!(
        matches!(result, Err(ArtifactError::SignatureMismatch)),
        "{result:?}"
    );
}

#[test]
fn real_mac_entries_name_the_app_archive() {
    let manifest = parse_latest(LATEST).unwrap();
    let asset = select_asset_for_arch(&manifest, Target::MacUniversal, "").unwrap();
    let sig_text = text_of(&asset.signature);
    let signature = Signature::decode(&sig_text).unwrap();
    assert!(signature
        .trusted_comment()
        .split('\t')
        .any(|f| f == "file:Nimble Newt.app.tar.gz"));
    assert_eq!(
        key_id_of_line(sig_text.lines().nth(1).unwrap()),
        key_id_of_line(text_of(NN_PUBKEY).lines().nth(1).unwrap())
    );
}

// Public prehashed "test" vector from minisign-verify's verify_prehashed test.
// It authenticates the bytes but deliberately lacks a launcher filename and version.
#[test]
fn launcher_reserve_only_changes_which_key_can_authenticate_the_file() {
    use hedgerow_core::artifact::verify_artifact_with_reserve;

    let key = STANDARD.encode(
        "untrusted comment: minisign public key E7620F1842B4E81F\n\
         RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
    );
    let sig = STANDARD.encode(
        "untrusted comment: signature from minisign secret key\n\
         RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/\
         z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\n\
         trusted comment: timestamp:1556193335\tfile:test\n\
         y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==",
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("download");
    std::fs::write(&path, b"test").unwrap();
    let verify = |primary: &str, reserve: Option<&str>, signature: &str| {
        verify_artifact_with_reserve(
            &path,
            signature,
            primary,
            reserve,
            &semver::Version::new(1, 0, 0),
            ArtifactKind::LauncherZip,
        )
        .unwrap_err()
    };
    use ArtifactError::*;
    assert!(matches!(verify(NN_PUBKEY, None, &sig), SignatureMismatch));
    assert!(matches!(
        verify(NN_PUBKEY, Some(NN_PUBKEY), &sig),
        SignatureMismatch
    ));
    assert!(matches!(verify("!", Some(&key), &sig), BadPublicKey));
    assert!(matches!(verify(NN_PUBKEY, Some("!"), &sig), BadPublicKey));
    assert!(matches!(
        verify(NN_PUBKEY, Some(&key), "!"),
        BadSignatureEncoding
    ));
    assert!(matches!(verify(&key, Some("!"), &sig), WrongFileKind(_)));
    assert!(matches!(
        verify(NN_PUBKEY, Some(&key), &sig),
        WrongFileKind(_)
    ));
    std::fs::write(&path, b"Test").unwrap();
    assert!(matches!(
        verify(NN_PUBKEY, Some(&key), &sig),
        SignatureMismatch
    ));
    assert!(matches!(verify(&key, Some("!"), &sig), SignatureMismatch));
}
