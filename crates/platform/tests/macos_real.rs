//! A real release of a real app, installed and removed on a Mac.
//!
//! It downloads Nimble Newt from GitHub, checks it against the key of the app, installs it into a
//! folder of its own (never `/Applications`), finds it again, installs over it, and moves it to
//! the Trash. It needs the network and a Mac, so it does not run with the other tests; CI runs it
//! on a macOS runner with `--ignored`.

#![cfg(target_os = "macos")]

mod support;

use std::path::Path;

use hedgerow_core::{
    parse_latest, select_asset, verify_artifact, ArtifactKind, Net, NetPolicy, Target,
    MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES,
};
use hedgerow_platform::macos::{read_bundle_info, MacPlatform};
use hedgerow_platform::{InstallKind, Managed, Platform};
use url::Url;

/// `plugins.updater.pubkey` of Nimble Newt (the same as in the catalog of the hub).
const NN_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEExMTA5OEI0NjQyRTNDMkIKUldRclBDNWt0SmdRb1N0R01tTzVxcUk1ZUxzMDJRdnM1K0RGVDg2Yi9xbXUzS2lJUDhMYi9nWEwK";
const LATEST_URL: &str =
    "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json";

fn run_tool(tool: &str, args: &[&Path]) -> (bool, String) {
    let out = std::process::Command::new(tool)
        .args(args)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the real Nimble Newt release; CI runs it on a macOS runner"]
async fn real_nimble_newt_installs_is_found_and_goes_to_the_trash() {
    // The release, as the launcher fetches it.
    let net = Net::new(NetPolicy::releases()).unwrap();
    let latest_url: Url = LATEST_URL.parse().unwrap();
    let latest = net.get_small(&latest_url, MAX_LATEST_BYTES).await.unwrap();
    let manifest = parse_latest(&latest).unwrap();
    let asset = select_asset(&manifest, Target::MacUniversal).unwrap();

    let work = tempfile::tempdir().unwrap();
    // The download goes through the API address that latest.json gives, which GitHub limits for
    // callers without a token (60 an hour for every runner behind the same address). CI fetches
    // the file with its own token and names it here; without that, it is downloaded as the
    // launcher does.
    let file = match std::env::var_os("HEDGEROW_REAL_NN_ARTIFACT") {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let file = work.path().join("download");
            net.download_to(&asset.url, &file, MAX_ARTIFACT_BYTES, &mut |_, _| {})
                .await
                .unwrap();
            file
        }
    };
    let verify = || {
        verify_artifact(
            &file,
            &asset.signature,
            NN_PUBKEY,
            &manifest.version,
            ArtifactKind::AppTarGz,
        )
        .expect("the real file verifies against the key of the app")
    };

    // The platform looks and installs only in a folder of the test.
    let apps = work.path().join("Applications");
    let platform = MacPlatform {
        search_dirs: vec![apps.clone()],
    };
    let app = support::mac_app("Nimble Newt.app", "com.ferdinand99.nimblenewt");
    assert_eq!(platform.detect(&app).unwrap(), None);

    // A new install.
    let installed = platform.install(&app, verify(), None).unwrap();
    assert_eq!(installed.kind, InstallKind::MacApp);
    assert_eq!(installed.managed, Managed::ByLauncher);
    assert_eq!(installed.version.as_ref(), Some(&manifest.version));
    assert_eq!(installed.location, apps.join("Nimble Newt.app"));
    let info = read_bundle_info(&installed.location).unwrap();
    assert_eq!(info.bundle_id, "com.ferdinand99.nimblenewt");
    assert_eq!(info.version, manifest.version);
    assert!(!platform.is_running(&installed));

    // detect gives the version of latest.json.
    assert_eq!(platform.detect(&app).unwrap().as_ref(), Some(&installed));

    // What the unpacking must keep for the system to accept the app. The releases of Nimble Newt
    // are signed and notarized, so the signature must be there and must hold for the folder as it
    // is on the disk (links, modes and all), and Gatekeeper must accept the app.
    let bundle = installed.location.as_path();
    assert!(
        bundle.join("Contents/_CodeSignature").exists(),
        "the unpacked app has lost its code signature"
    );
    let (ok, text) = run_tool(
        "/usr/bin/codesign",
        &[
            Path::new("--verify"),
            Path::new("--deep"),
            Path::new("--strict"),
            bundle,
        ],
    );
    assert!(ok, "codesign --verify: {text}");
    let (ok, text) = run_tool(
        "/usr/sbin/spctl",
        &[
            Path::new("--assess"),
            Path::new("--type"),
            Path::new("execute"),
            Path::new("--verbose=2"),
            bundle,
        ],
    );
    eprintln!("spctl: {text}");
    assert!(ok && text.contains("accepted"), "spctl --assess: {text}");

    // An update over the installed app, in place.
    let again = platform.install(&app, verify(), Some(&installed)).unwrap();
    assert_eq!(again.location, installed.location);
    let leftovers: Vec<_> = std::fs::read_dir(&apps)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(leftovers, ["Nimble Newt.app"], "nothing else is left");

    // Uninstall moves the bundle to the Trash and nothing else.
    platform.uninstall(&app, &again).unwrap();
    assert!(!again.location.exists());
    assert_eq!(platform.detect(&app).unwrap(), None);
    let trash = Path::new(&std::env::var("HOME").unwrap()).join(".Trash");
    let in_trash = std::fs::read_dir(trash)
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().starts_with("Nimble Newt"));
    assert!(in_trash, "the app is in the Trash");
}
