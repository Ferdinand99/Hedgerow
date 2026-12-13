//! Helpers of the tests: fake app bundles, signed archives of them, and catalog entries.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use flate2::write::GzEncoder;
use flate2::Compression;
use hedgerow_catalog::{generate_keypair, sign, AppEntry};
use hedgerow_core::{verify_artifact, ArtifactKind, VerifiedArtifact};
use semver::Version;

pub const NN_ID: &str = "com.ferdinand99.nimblenewt";
pub const NN_APP: &str = "Nimble Newt.app";
const PASSWORD: &str = "test";

pub fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

/// The `Info.plist` text of an app.
pub fn info_plist(id: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleExecutable</key><string>fake</string>
</dict>
</plist>
"#
    )
}

/// Makes `<dir>/<name>` as an app bundle and gives its path.
pub fn make_bundle(dir: &Path, name: &str, id: &str, version: &str) -> PathBuf {
    let app = dir.join(name);
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), info_plist(id, version)).unwrap();
    std::fs::write(app.join("Contents/MacOS/fake"), b"#!/bin/sh\nexit 0\n").unwrap();
    app
}

/// A `.app.tar.gz` of a bundle named `name`, as the Tauri tooling makes it.
pub fn app_tar_gz(name: &str, id: &str, version: &str) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut add = |path: String, data: &[u8], mode: u32, dir: bool| {
        let mut h = tar::Header::new_gnu();
        h.set_path(&path).unwrap();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_entry_type(if dir {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        h.set_cksum();
        b.append(&h, data).unwrap();
    };
    add(format!("{name}/"), b"", 0o755, true);
    add(format!("{name}/Contents/"), b"", 0o755, true);
    add(
        format!("{name}/Contents/Info.plist"),
        info_plist(id, version).as_bytes(),
        0o644,
        false,
    );
    add(format!("{name}/Contents/MacOS/"), b"", 0o755, true);
    add(
        format!("{name}/Contents/MacOS/fake"),
        b"#!/bin/sh\nexit 0\n",
        0o755,
        false,
    );
    let tar = b.into_inner().unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

struct TestKey {
    secret: String,
    public: String,
}

fn key() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(|| {
        let (secret, public) = generate_keypair(PASSWORD).unwrap();
        TestKey { secret, public }
    })
}

/// Signs `bytes` as the file `file_name` of version `version` with the test key, writes them to
/// `<dir>/<file_name>` and verifies them: a [`VerifiedArtifact`] as the launcher gets one.
pub fn verified(dir: &Path, file_name: &str, version: &str, bytes: &[u8]) -> VerifiedArtifact {
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).unwrap();
    let comment = format!("timestamp:1\tfile:{file_name}\tversion:{version}");
    let sig = sign(bytes, &key().secret, PASSWORD, &comment).unwrap();
    verify_artifact(
        &path,
        &sig,
        &key().public,
        &ver(version),
        ArtifactKind::AppTarGz,
    )
    .expect("the test file verifies")
}

/// A verified `.app.tar.gz` of the app `name`.
pub fn verified_app(dir: &Path, name: &str, id: &str, version: &str) -> VerifiedArtifact {
    let bytes = app_tar_gz(name, id, version);
    let stem = name.trim_end_matches(".app");
    verified(dir, &format!("{stem}.app.tar.gz"), version, &bytes)
}

/// A catalog entry for an app that is only installed on macOS.
pub fn mac_app(app_name: &str, bundle_id: &str) -> AppEntry {
    serde_json::from_value(serde_json::json!({
        "id": "nimble-newt",
        "name": "Nimble Newt",
        "summary": { "en": "a", "nb": "a" },
        "description": { "en": "a", "nb": "a" },
        "icon_url": "https://hedgerow.tools/catalog/v1/icons/nimble-newt.png",
        "homepage": "https://hedgerow.tools/nimble-newt/",
        "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        "update_pubkey": key().public,
        "latest_version": "2.0.0",
        "min_version": "0.1.0",
        "min_launcher_version": "0.1.0",
        "platforms": { "darwin_universal": { "bundle_id": bundle_id, "app_name": app_name } },
        "license": "free",
        "features": [],
    }))
    .unwrap()
}

pub fn nn_app() -> AppEntry {
    mac_app(NN_APP, NN_ID)
}

pub fn nn_target() -> hedgerow_catalog::MacTarget {
    nn_app().platforms.darwin_universal.unwrap()
}

/// The entries of a folder, by name.
pub fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// A catalog entry for an app that is only built for Windows.
pub fn windows_only_app() -> AppEntry {
    let mut v = serde_json::to_value(nn_app()).unwrap();
    v["platforms"] = serde_json::json!({
        "windows_x86_64": { "display_name": "Nimble Newt", "exe_name": "nimble-newt.exe" }
    });
    serde_json::from_value(v).unwrap()
}

/// Like [`verified`], for another kind of file (the kind is checked against the signed name).
pub fn verified_as(
    dir: &Path,
    file_name: &str,
    version: &str,
    bytes: &[u8],
    kind: ArtifactKind,
) -> VerifiedArtifact {
    let path = dir.join(file_name);
    std::fs::write(&path, bytes).unwrap();
    let comment = format!("timestamp:1\tfile:{file_name}\tversion:{version}");
    let sig = sign(bytes, &key().secret, PASSWORD, &comment).unwrap();
    verify_artifact(&path, &sig, &key().public, &ver(version), kind).expect("the file verifies")
}

/// Signs `bytes` as the file `signed_name` and writes them to `path`, which may be named
/// otherwise: a verified file as the launcher could be handed one at a path of its own choice.
pub fn verified_at(
    path: &Path,
    signed_name: &str,
    version: &str,
    bytes: &[u8],
    kind: ArtifactKind,
) -> VerifiedArtifact {
    std::fs::write(path, bytes).unwrap();
    let comment = format!("timestamp:1\tfile:{signed_name}\tversion:{version}");
    let sig = sign(bytes, &key().secret, PASSWORD, &comment).unwrap();
    verify_artifact(path, &sig, &key().public, &ver(version), kind).expect("the file verifies")
}
