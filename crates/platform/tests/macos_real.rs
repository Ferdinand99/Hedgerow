//! A real release of a real app, installed and removed on a Mac.
//!
//! It downloads Nimble Newt from GitHub, checks it against the key of the app, installs it into a
//! folder of its own (never `/Applications`), and exercises install or same-release repair.
//! These cases use a published artifact and run explicitly on a disposable macOS runner.

#![cfg(target_os = "macos")]

mod support;

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use hedgerow_core::{
    parse_latest, select_asset, verify_artifact, ArtifactKind, Net, NetPolicy, Target,
    VerifiedArtifact, MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES,
};
use hedgerow_platform::macos::{read_bundle_info, MacPlatform};
use hedgerow_platform::{InstallKind, Managed, Platform, PlatformError, RepairDisposition};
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

struct PublishedApp {
    file: PathBuf,
    signature: String,
    version: semver::Version,
}

impl PublishedApp {
    fn verify(&self) -> VerifiedArtifact {
        verify_artifact(
            &self.file,
            &self.signature,
            NN_PUBKEY,
            &self.version,
            ArtifactKind::AppTarGz,
        )
        .expect("the real file verifies against the key of the app")
    }
}

async fn load_published_app(work: &Path) -> PublishedApp {
    let net = Net::new(NetPolicy::releases()).unwrap();
    let latest = match std::env::var_os("HEDGEROW_REAL_NN_MANIFEST") {
        Some(path) => std::fs::read(path).unwrap(),
        None => net
            .get_small(&LATEST_URL.parse::<Url>().unwrap(), MAX_LATEST_BYTES)
            .await
            .unwrap(),
    };
    let manifest = parse_latest(&latest).unwrap();
    let asset = select_asset(&manifest, Target::MacUniversal).unwrap();
    // CI supplies the archive paired with its manifest, so both tests verify the same release.
    let file = match std::env::var_os("HEDGEROW_REAL_NN_ARTIFACT") {
        Some(path) => PathBuf::from(path),
        None => {
            let file = work.join("download");
            net.download_to(&asset.url, &file, MAX_ARTIFACT_BYTES, &mut |_, _| {})
                .await
                .unwrap();
            file
        }
    };
    PublishedApp {
        file,
        signature: asset.signature.clone(),
        version: manifest.version,
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the real Nimble Newt release on a disposable macOS runner"]
async fn real_nimble_newt_installs_is_found_and_goes_to_the_trash() {
    let work = tempfile::tempdir().unwrap();
    let fixture = load_published_app(work.path()).await;
    // The platform looks and installs only in a folder of the test.
    let apps = work.path().join("Applications");
    let platform = MacPlatform {
        search_dirs: vec![apps.clone()],
    };
    let app = support::mac_app("Nimble Newt.app", "com.ferdinand99.nimblenewt");
    assert_eq!(platform.detect(&app).unwrap(), None);

    // A new install.
    let installed = platform.install(&app, fixture.verify(), None).unwrap();
    assert_eq!(installed.kind, InstallKind::MacApp);
    assert_eq!(installed.managed, Managed::ByLauncher);
    assert_eq!(installed.version.as_ref(), Some(&fixture.version));
    assert_eq!(installed.location, apps.join("Nimble Newt.app"));
    let info = read_bundle_info(&installed.location).unwrap();
    assert_eq!(info.bundle_id, "com.ferdinand99.nimblenewt");
    assert_eq!(info.version, fixture.version);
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
    let again = platform
        .install(&app, fixture.verify(), Some(&installed))
        .unwrap();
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the real Nimble Newt release on a disposable APFS runner"]
async fn real_same_release_repair_on_apfs_survives_restart_and_retries() {
    let work = tempfile::tempdir().unwrap();
    let fixture = load_published_app(work.path()).await;
    let apps = work.path().join("Applications");
    std::fs::create_dir(&apps).unwrap();
    assert_apfs(&apps);
    let platform = MacPlatform {
        search_dirs: vec![apps.clone()],
    };
    let app = support::nn_app();
    let installed = platform.install(&app, fixture.verify(), None).unwrap();

    let original = bundle_identity(&installed.location);
    platform.prepare_repair(&app, &installed).unwrap();
    assert_eq!(
        platform.repair(&app, fixture.verify(), &installed).unwrap(),
        installed
    );
    let notice = platform.repair_notice(&app, None).unwrap().unwrap();
    assert_eq!(notice.disposition, RepairDisposition::OriginalRetained);
    let holder = notice.location.unwrap();
    assert_eq!(holder.parent(), Some(apps.as_path()));
    assert_eq!(bundle_identity(&holder.join("bundle")), original);
    assert_ne!(bundle_identity(&installed.location), original);
    assert_eq!(
        platform.repair(&app, fixture.verify(), &installed),
        Err(PlatformError::RepairCopyPresent)
    );
    assert_restart_rediscovers_repair(&apps, &holder);
    std::fs::rename(&holder, work.path().join("reviewed-recovery")).unwrap();
    assert!(platform.repair_notice(&app, None).unwrap().is_none());
    platform.prepare_repair(&app, &installed).unwrap();
    assert_eq!(
        platform.repair(&app, fixture.verify(), &installed).unwrap(),
        installed
    );
    let second = platform.repair_notice(&app, None).unwrap().unwrap();
    assert_eq!(second.disposition, RepairDisposition::OriginalRetained);
    std::fs::rename(second.location.unwrap(), work.path().join("reviewed-retry")).unwrap();
}

fn bundle_identity(path: &Path) -> (u64, u64) {
    let metadata = std::fs::symlink_metadata(path).unwrap();
    assert!(metadata.is_dir());
    (metadata.dev(), metadata.ino())
}

fn assert_apfs(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // The path is NUL terminated and statfs fills the buffer on success.
    assert_eq!(unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) }, 0);
    let info = unsafe { info.assume_init() };
    let filesystem = unsafe { std::ffi::CStr::from_ptr(info.f_fstypename.as_ptr()) };
    assert_eq!(filesystem.to_bytes(), b"apfs");
}

fn assert_restart_rediscovers_repair(apps: &Path, holder: &Path) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "macos_repair_restart_probe",
            "--nocapture",
        ])
        .env("HEDGEROW_REPAIR_PROBE_APPS", apps)
        .env("HEDGEROW_REPAIR_PROBE_HOLDER", holder)
        .output()
        .unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("verified recovery after restart"),
        "{output:?}"
    );
}

#[test]
#[ignore = "child of the isolated published-app test"]
fn macos_repair_restart_probe() {
    let apps = PathBuf::from(std::env::var_os("HEDGEROW_REPAIR_PROBE_APPS").unwrap());
    let holder = PathBuf::from(std::env::var_os("HEDGEROW_REPAIR_PROBE_HOLDER").unwrap());
    let canonical = apps.canonicalize().unwrap();
    assert!(canonical.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert_eq!(holder.parent(), Some(apps.as_path()));
    let platform = MacPlatform {
        search_dirs: vec![apps],
    };
    let app = support::nn_app();
    let installed = platform.detect(&app).unwrap().unwrap();
    let notice = platform
        .repair_notice(&app, Some(&installed))
        .unwrap()
        .unwrap();
    assert_eq!(notice.disposition, RepairDisposition::OriginalRetained);
    assert_eq!(notice.location, Some(holder));
    assert_eq!(
        platform.prepare_repair(&app, &installed),
        Err(PlatformError::RepairCopyPresent)
    );
    println!("verified recovery after restart");
}
