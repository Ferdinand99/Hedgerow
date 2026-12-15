//! The check of a downloaded file against its signature, version and file type.

mod support;

use std::io::Read;
use std::path::PathBuf;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_core::{verify_artifact, ArtifactError, ArtifactKind};
use support::{key, other_key, sign_with, ver, TestKey};

const SETUP_NAME: &str = "Fake App_1.2.3_x64-setup.exe";

fn comment(file: &str, version: &str) -> String {
    format!("timestamp:1\tfile:{file}\tversion:{version}")
}

struct Case {
    _dir: tempfile::TempDir,
    path: PathBuf,
    bytes: Vec<u8>,
}

fn case(bytes: &[u8]) -> Case {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("download");
    std::fs::write(&path, bytes).unwrap();
    Case {
        _dir: dir,
        path,
        bytes: bytes.to_vec(),
    }
}

fn payload() -> Vec<u8> {
    (0..300_000u32)
        .map(|i| (i.wrapping_mul(31) % 253) as u8)
        .collect()
}

fn check(
    c: &Case,
    sig: &str,
    kind: ArtifactKind,
) -> Result<hedgerow_core::VerifiedArtifact, ArtifactError> {
    verify_artifact(&c.path, sig, &key().public, &ver("1.2.3"), kind)
}

fn signed(c: &Case, k: &TestKey, trusted_comment: &str) -> String {
    sign_with(k, &c.bytes, trusted_comment)
}

#[test]
fn good_artifact_verifies() {
    let c = case(&payload());
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let a = check(&c, &sig, ArtifactKind::NsisSetup).unwrap();
    assert_eq!(a.file_name(), SETUP_NAME);
    assert_eq!(a.version(), &ver("1.2.3"));
    assert_eq!(a.kind(), ArtifactKind::NsisSetup);
    assert_eq!(a.path(), c.path.as_path());
}

#[test]
fn every_kind_of_file_has_its_own_ending() {
    for (file, kind) in [
        ("Fake App_1.2.3_x64-setup.exe", ArtifactKind::NsisSetup),
        ("Fake App.app.tar.gz", ArtifactKind::AppTarGz),
        (
            "Hedgerow_1.2.3_windows_x86_64.zip",
            ArtifactKind::LauncherZip,
        ),
    ] {
        let c = case(b"some bytes");
        let sig = signed(&c, key(), &comment(file, "1.2.3"));
        assert_eq!(check(&c, &sig, kind).unwrap().file_name(), file);
    }
}

#[test]
fn the_verified_file_is_read_from_the_start() {
    let c = case(&payload());
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let mut a = check(&c, &sig, ArtifactKind::NsisSetup).unwrap();
    for _ in 0..2 {
        let mut got = Vec::new();
        a.reader().unwrap().read_to_end(&mut got).unwrap();
        assert_eq!(got, c.bytes);
    }
}

#[test]
fn artifact_signature_mismatch_is_rejected() {
    let c = case(&payload());
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let mut changed = c.bytes.clone();
    changed[200_000] ^= 1;
    std::fs::write(&c.path, &changed).unwrap();
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::SignatureMismatch)
    ));
}

#[test]
fn a_file_that_is_longer_or_shorter_is_rejected() {
    let c = case(&payload());
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    for bytes in [
        &c.bytes[..c.bytes.len() - 1],
        &[&c.bytes[..], b"x"].concat()[..],
        b"",
    ] {
        std::fs::write(&c.path, bytes).unwrap();
        assert!(matches!(
            check(&c, &sig, ArtifactKind::NsisSetup),
            Err(ArtifactError::SignatureMismatch)
        ));
    }
}

#[test]
fn artifact_signed_by_other_key_is_rejected() {
    let c = case(&payload());
    let sig = signed(&c, other_key(), &comment(SETUP_NAME, "1.2.3"));
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::SignatureMismatch)
    ));
}

#[test]
fn a_key_of_another_app_does_not_verify_this_one() {
    // The public key is the only thing that says whose file it is; a valid signature of another
    // key is as good as none.
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    assert!(matches!(
        verify_artifact(
            &c.path,
            &sig,
            &other_key().public,
            &ver("1.2.3"),
            ArtifactKind::NsisSetup
        ),
        Err(ArtifactError::SignatureMismatch)
    ));
}

#[test]
fn the_public_key_of_a_real_tauri_app_is_read_as_a_key() {
    // The format of `plugins.updater.pubkey` in tauri.conf.json (this one is a public key that
    // is published in the repository of a Hedgerow app). The signature is from another key, so
    // the answer is a mismatch, and not a complaint about the key.
    const APP_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEExMTA5OEI0NjQyRTNDMkIKUldRclBDNWt0SmdRb1N0R01tTzVxcUk1ZUxzMDJRdnM1K0RGVDg2Yi9xbXUzS2lJUDhMYi9nWEwK";
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    assert!(matches!(
        verify_artifact(
            &c.path,
            &sig,
            APP_PUBKEY,
            &ver("1.2.3"),
            ArtifactKind::NsisSetup
        ),
        Err(ArtifactError::SignatureMismatch)
    ));
}

#[test]
fn trusted_comment_version_must_match() {
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.2"));
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::VersionMismatch { signed: Some(s), expected })
            if s == "1.2.2" && expected == ver("1.2.3")
    ));
}

#[test]
fn missing_version_in_comment_is_rejected() {
    let c = case(b"payload");
    let sig = signed(&c, key(), &format!("timestamp:1\tfile:{SETUP_NAME}"));
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::VersionMismatch { signed: None, .. })
    ));
}

#[test]
fn a_version_that_is_not_a_version_is_rejected() {
    for bad in ["", "latest", "1.2", "1.2.3 ", "01.2.3", "1.2.3.4"] {
        let c = case(b"payload");
        let sig = signed(&c, key(), &comment(SETUP_NAME, bad));
        assert!(
            matches!(
                check(&c, &sig, ArtifactKind::NsisSetup),
                Err(ArtifactError::VersionMismatch { .. })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn two_versions_in_one_comment_are_rejected() {
    let c = case(b"payload");
    let sig = signed(
        &c,
        key(),
        &format!("timestamp:1\tfile:{SETUP_NAME}\tversion:1.2.3\tversion:1.2.3"),
    );
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::VersionMismatch { .. })
    ));
}

#[test]
fn the_expected_version_is_compared_as_a_version_not_as_text() {
    // Written differently, the same version is still not accepted: the comment says what it
    // says. A prerelease is another version than its release.
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3-rc.1"));
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::VersionMismatch { .. })
    ));
    let a = verify_artifact(
        &c.path,
        &sig,
        &key().public,
        &ver("1.2.3-rc.1"),
        ArtifactKind::NsisSetup,
    );
    assert!(a.is_ok());
}

#[test]
fn wrong_file_kind_is_rejected() {
    let cases = [
        ("Fake_1.2.3_x64_en-US.msi", ArtifactKind::NsisSetup),
        ("Fake.dmg", ArtifactKind::AppTarGz),
        ("Fake_1.2.3_x64-setup.exe", ArtifactKind::AppTarGz),
        ("Fake.app.tar.gz", ArtifactKind::NsisSetup),
        ("Fake_1.2.3_x64-setup.exe", ArtifactKind::LauncherZip),
        ("Fake.exe", ArtifactKind::NsisSetup),
        ("-setup.exe", ArtifactKind::NsisSetup),
        ("Fake_1.2.3_x64-SETUP.EXE", ArtifactKind::NsisSetup),
        ("Fake-setup.exe.zip", ArtifactKind::NsisSetup),
    ];
    for (file, kind) in cases {
        let c = case(b"payload");
        let sig = signed(&c, key(), &comment(file, "1.2.3"));
        assert!(
            matches!(check(&c, &sig, kind), Err(ArtifactError::WrongFileKind(_))),
            "{file} as {kind:?}"
        );
    }
}

#[test]
fn missing_file_name_in_comment_is_rejected() {
    let c = case(b"payload");
    let sig = signed(&c, key(), "timestamp:1\tversion:1.2.3");
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::WrongFileKind(_))
    ));
}

#[test]
fn two_file_names_in_one_comment_are_rejected() {
    let c = case(b"payload");
    let sig = signed(
        &c,
        key(),
        &format!("timestamp:1\tfile:{SETUP_NAME}\tfile:{SETUP_NAME}\tversion:1.2.3"),
    );
    assert!(matches!(
        check(&c, &sig, ArtifactKind::NsisSetup),
        Err(ArtifactError::WrongFileKind(_))
    ));
}

#[test]
fn a_file_name_with_a_path_in_it_is_rejected() {
    for file in [
        "../Fake-setup.exe",
        "dir/Fake-setup.exe",
        "..\\Fake-setup.exe",
        "C:Fake-setup.exe",
    ] {
        let c = case(b"payload");
        let sig = signed(&c, key(), &comment(file, "1.2.3"));
        assert!(
            matches!(
                check(&c, &sig, ArtifactKind::NsisSetup),
                Err(ArtifactError::WrongFileKind(_))
            ),
            "{file:?}"
        );
    }
}

#[test]
fn a_changed_trusted_comment_is_rejected() {
    // The comment is part of what is signed: a signature of version 1.2.2 with the text changed
    // to 1.2.3 does not verify.
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.2"));
    let text = String::from_utf8(STANDARD.decode(&sig).unwrap()).unwrap();
    let forged = text.replace("version:1.2.2", "version:1.2.3");
    assert_ne!(forged, text);
    let forged = STANDARD.encode(forged);
    assert!(matches!(
        check(&c, &forged, ArtifactKind::NsisSetup),
        Err(ArtifactError::SignatureMismatch)
    ));
}

#[test]
fn garbage_signature_is_rejected() {
    let c = case(b"payload");
    for bad in ["bm9wZQ==", "", "%%%%", "dW50cnVzdGVkIGNvbW1lbnQ6IHg="] {
        assert!(
            matches!(
                check(&c, bad, ArtifactKind::NsisSetup),
                Err(ArtifactError::BadSignatureEncoding)
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn an_oversized_signature_is_rejected_without_being_read() {
    let c = case(b"payload");
    let huge = "A".repeat(5000);
    assert!(matches!(
        check(&c, &huge, ArtifactKind::NsisSetup),
        Err(ArtifactError::BadSignatureEncoding)
    ));
}

#[test]
fn bad_public_key_is_rejected() {
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    for bad in [
        "",
        "not base64 !!!",
        "bm9wZQ==",
        // The bare key line is not the form that catalogs carry.
        "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
    ] {
        assert!(
            matches!(
                verify_artifact(&c.path, &sig, bad, &ver("1.2.3"), ArtifactKind::NsisSetup),
                Err(ArtifactError::BadPublicKey)
            ),
            "{bad:?}"
        );
    }
    let huge = "A".repeat(5000);
    assert!(matches!(
        verify_artifact(&c.path, &sig, &huge, &ver("1.2.3"), ArtifactKind::NsisSetup),
        Err(ArtifactError::BadPublicKey)
    ));
}

#[test]
fn a_missing_file_or_a_folder_is_an_io_error() {
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let missing = c.path.with_file_name("nothing-here");
    assert!(matches!(
        verify_artifact(
            &missing,
            &sig,
            &key().public,
            &ver("1.2.3"),
            ArtifactKind::NsisSetup
        ),
        Err(ArtifactError::Io(_))
    ));
    let folder = c.path.parent().unwrap();
    assert!(matches!(
        verify_artifact(
            folder,
            &sig,
            &key().public,
            &ver("1.2.3"),
            ArtifactKind::NsisSetup
        ),
        Err(ArtifactError::Io(_))
    ));
}

#[test]
fn nothing_is_accepted_without_all_three_checks() {
    // One of signature, version and file kind wrong at a time, and then all right.
    let c = case(b"payload");
    let good = comment(SETUP_NAME, "1.2.3");
    assert!(check(&c, &signed(&c, key(), &good), ArtifactKind::NsisSetup).is_ok());
    assert!(check(&c, &signed(&c, other_key(), &good), ArtifactKind::NsisSetup).is_err());
    assert!(check(
        &c,
        &signed(&c, key(), &comment(SETUP_NAME, "9.9.9")),
        ArtifactKind::NsisSetup
    )
    .is_err());
    assert!(check(
        &c,
        &signed(&c, key(), &comment("x.msi", "1.2.3")),
        ArtifactKind::NsisSetup
    )
    .is_err());
}

#[test]
fn a_verified_artifact_cannot_be_made_by_hand() {
    // Documented as a compile-fail test on the type itself (see the doc test of VerifiedArtifact);
    // here only that the one way in is the function.
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let _: hedgerow_core::VerifiedArtifact = check(&c, &sig, ArtifactKind::NsisSetup).unwrap();
}

#[cfg(windows)]
#[test]
fn verified_file_cannot_be_rewritten_while_held() {
    use std::fs::OpenOptions;
    let c = case(b"payload");
    let sig = signed(&c, key(), &comment(SETUP_NAME, "1.2.3"));
    let a = check(&c, &sig, ArtifactKind::NsisSetup).unwrap();
    assert!(OpenOptions::new().write(true).open(&c.path).is_err());
    assert!(OpenOptions::new().append(true).open(&c.path).is_err());
    assert!(std::fs::remove_file(&c.path).is_err());
    assert!(std::fs::write(&c.path, b"changed").is_err());
    // Reading is still allowed, so the installer can start the file.
    assert!(OpenOptions::new().read(true).open(&c.path).is_ok());
    drop(a);
    assert!(std::fs::remove_file(&c.path).is_ok());
}

// ---- the file name in the signature, before the file is checked -----------------------------

#[test]
fn the_signed_file_name_can_be_read_before_the_file_is_checked() {
    use hedgerow_core::signed_file_name_hint;
    let sig = sign_with(key(), b"x", &comment(SETUP_NAME, "1.2.3"));
    assert_eq!(
        signed_file_name_hint(&sig, ArtifactKind::NsisSetup).as_deref(),
        Some(SETUP_NAME)
    );
    // The wrong kind of file.
    assert_eq!(signed_file_name_hint(&sig, ArtifactKind::AppTarGz), None);
    // Not a signature.
    assert_eq!(
        signed_file_name_hint("not base64!", ArtifactKind::NsisSetup),
        None
    );
}

#[test]
fn a_signed_file_name_that_is_not_a_plain_name_gives_no_hint() {
    use hedgerow_core::signed_file_name_hint;
    for name in [
        "../evil-setup.exe",
        "a/b-setup.exe",
        "a\\b-setup.exe",
        "C:evil-setup.exe",
        "bad?-setup.exe",
        "bad*-setup.exe",
        "bad\"-setup.exe",
        "bad|-setup.exe",
        "-setup.exe",
        // Names that Windows reserves for devices, in any case, with any extension.
        "NUL.-setup.exe",
        "con.-setup.exe",
        "COM1.-setup.exe",
        "LPT9 .-setup.exe",
        // Invisible format characters (a right-to-left override, a zero width space).
        "evil\u{202e}-setup.exe",
        "evil\u{200b}-setup.exe",
        "\u{feff}evil-setup.exe",
    ] {
        let sig = sign_with(key(), b"x", &comment(name, "1.2.3"));
        assert_eq!(
            signed_file_name_hint(&sig, ArtifactKind::NsisSetup),
            None,
            "{name}"
        );
    }
    // Two names are no name.
    let sig = sign_with(
        key(),
        b"x",
        &format!("timestamp:1\tfile:{SETUP_NAME}\tfile:other-setup.exe\tversion:1.2.3"),
    );
    assert_eq!(signed_file_name_hint(&sig, ArtifactKind::NsisSetup), None);
}

#[test]
fn a_signed_file_name_that_does_not_leave_room_for_partial_gives_no_hint() {
    use hedgerow_core::signed_file_name_hint;
    let long_enough = format!("{}-setup.exe", "a".repeat(237));
    assert_eq!(long_enough.len(), 247);
    let sig = sign_with(key(), b"x", &comment(&long_enough, "1.2.3"));
    assert_eq!(
        signed_file_name_hint(&sig, ArtifactKind::NsisSetup).as_deref(),
        Some(long_enough.as_str())
    );
    let too_long = format!("{}-setup.exe", "a".repeat(238));
    let sig = sign_with(key(), b"x", &comment(&too_long, "1.2.3"));
    assert_eq!(signed_file_name_hint(&sig, ArtifactKind::NsisSetup), None);
}

#[test]
fn repair_signature_matches_shared_draft_gate_vectors() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/windows-repair/signature-vectors.json"
    ))
    .unwrap();
    let file = vectors["asset"].as_str().unwrap();
    let version = ver(vectors["version"].as_str().unwrap());
    let kind = ArtifactKind::WindowsRepair;
    let c = case(b"synthetic fixture for authenticated metadata");
    for vector in vectors["comments"].as_array().unwrap() {
        let name = vector[0].as_str().unwrap();
        let trusted = vector[1].as_str().unwrap();
        let expected = vector[2].as_bool().unwrap();
        let signature = signed(&c, key(), trusted);
        let hinted = hedgerow_core::check_artifact_metadata(&signature, &version, kind).is_ok()
            && hedgerow_core::signed_file_name_hint(&signature, kind).as_deref() == Some(file);
        let verified = verify_artifact(&c.path, &signature, &key().public, &version, kind)
            .is_ok_and(|verified| verified.file_name() == file);
        assert_eq!(hinted, expected, "metadata: {name}");
        assert_eq!(verified, expected, "verified: {name}");
    }
    let overlong = "A".repeat(vectors["maxSignatureBase64"].as_u64().unwrap() as usize + 4);
    assert!(matches!(
        hedgerow_core::check_artifact_metadata(&overlong, &version, kind),
        Err(ArtifactError::BadSignatureEncoding)
    ));
}
