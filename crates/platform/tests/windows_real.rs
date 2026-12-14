//! A real release of a real app, installed, started, updated and removed on Windows.
//!
//! It takes Nimble Newt from GitHub, checks it against the key of the app, installs it for the
//! current user (the installer runs silently and asks for no rights), finds it in the registry,
//! starts and closes it, updates it from the release before to the newest, and removes it with
//! its own uninstaller. What the app keeps for the user (`%APPDATA%`, `%LOCALAPPDATA%`) must be
//! there afterwards. It needs the network and Windows, and it changes the registry and the
//! disk, so it does not run with the other tests: CI runs it on a Windows runner with
//! `--ignored`, and it refuses to run on a computer that has the app installed already.
//!
//! The files come from the job: CI fetches them with the token of the job, since the address in
//! `latest.json` is limited to 60 requests an hour for callers without one, and names them in
//! `HEDGEROW_REAL_NN_NEW_FILE` (the newest installer), `HEDGEROW_REAL_NN_OLD_FILE`,
//! `HEDGEROW_REAL_NN_OLD_SIG` (the signature file of the release before) and
//! `HEDGEROW_REAL_NN_OLD_VERSION`. Without them the newest is downloaded as the launcher does,
//! and the update is a new install over the same version.

#![cfg(windows)]

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hedgerow_core::{
    parse_latest, select_asset, verify_artifact, ArtifactKind, Net, NetPolicy, Target,
    VerifiedArtifact, MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES,
};
use hedgerow_platform::running::processes_under;
use hedgerow_platform::windows::{
    downloads_dir, exe_path, set_display_version, set_display_version_at, Hive, RegistrySource,
    WindowsPlatform,
};
use hedgerow_platform::windows_registry::RealRegistry;
use hedgerow_platform::{InstallKind, Managed, Platform, PlatformError};
use semver::Version;
use url::Url;

/// `plugins.updater.pubkey` of Nimble Newt (the same as in the catalog of the hub).
const NN_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEExMTA5OEI0NjQyRTNDMkIKUldRclBDNWt0SmdRb1N0R01tTzVxcUk1ZUxzMDJRdnM1K0RGVDg2Yi9xbXUzS2lJUDhMYi9nWEwK";
const LATEST_URL: &str =
    "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json";
/// What Tauri uses for the folders of the app's data.
const NN_IDENTIFIER: &str = "com.ferdinand99.nimblenewt";

fn env_path(name: &str) -> Option<PathBuf> {
    // The same path with the separators of Windows only.
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(|v| Path::new(&v).components().collect())
}

fn env_dir(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

fn hkcu_entries_of_the_app() -> Vec<String> {
    RealRegistry
        .uninstall_entries()
        .into_iter()
        .filter(|e| e.display_name == "Nimble Newt")
        .map(|e| format!("{e:?}"))
        .collect()
}

fn wait_for(what: &str, limit: Duration, mut ok: impl FnMut() -> bool) {
    let started = Instant::now();
    while started.elapsed() < limit {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("{what}: not true after {limit:?}");
}

/// Ends every program that runs from inside `location`, and waits until none does.
fn close_app(location: &Path) {
    for pid in processes_under(location) {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output();
    }
    wait_for("the app is closed", Duration::from_secs(30), || {
        processes_under(location).is_empty()
    });
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs the real Nimble Newt release; CI runs it on a Windows runner"]
async fn real_nimble_newt_installs_updates_opens_and_uninstalls() {
    let app = support::windows_only_app();
    let target = app.platforms.windows_x86_64.clone().unwrap();
    let platform = WindowsPlatform::system_default();

    // Not on a computer that has the app: the test removes what it installs.
    assert_eq!(
        platform.detect(&app).unwrap(),
        None,
        "Nimble Newt is installed on this computer; the test would remove it. Entries: {:?}",
        hkcu_entries_of_the_app()
    );

    // The newest release, as the launcher fetches it.
    let net = Net::new(NetPolicy::releases()).unwrap();
    let latest_url: Url = LATEST_URL.parse().unwrap();
    let latest = net.get_small(&latest_url, MAX_LATEST_BYTES).await.unwrap();
    let manifest = parse_latest(&latest).unwrap();
    let asset = select_asset(&manifest, Target::WindowsX64).unwrap();
    let work = tempfile::tempdir().unwrap();
    // The installer is kept under the name the signature gives it (`<product>_<version>_x64-setup.exe`),
    // as the launcher saves what it downloads: the platform runs only a file with that name.
    let new_file = match env_path("HEDGEROW_REAL_NN_NEW_FILE") {
        Some(path) => saved_as(&path, &work.path().join("new"), &manifest.version),
        None => {
            let file = work.path().join("download");
            net.download_to(&asset.url, &file, MAX_ARTIFACT_BYTES, &mut |_, _| {})
                .await
                .unwrap();
            saved_as(&file, &work.path().join("new"), &manifest.version)
        }
    };
    let verify_new = || -> VerifiedArtifact {
        verify_artifact(
            &new_file,
            &asset.signature,
            NN_PUBKEY,
            &manifest.version,
            ArtifactKind::NsisSetup,
        )
        .expect("the real installer verifies against the key of the app")
    };
    // The release before, when CI has fetched it: an update from a real older version.
    let old: Option<(PathBuf, String, Version)> =
        env_path("HEDGEROW_REAL_NN_OLD_FILE").map(|file| {
            let sig_file = env_path("HEDGEROW_REAL_NN_OLD_SIG").expect("HEDGEROW_REAL_NN_OLD_SIG");
            let version: Version = std::env::var("HEDGEROW_REAL_NN_OLD_VERSION")
                .expect("HEDGEROW_REAL_NN_OLD_VERSION")
                .parse()
                .unwrap();
            let sig = std::fs::read_to_string(sig_file)
                .unwrap()
                .trim()
                .to_string();
            (
                saved_as(&file, &work.path().join("old"), &version),
                sig,
                version,
            )
        });
    let verify_old = |file: &Path, sig: &str, version: &Version| -> VerifiedArtifact {
        verify_artifact(file, sig, NN_PUBKEY, version, ArtifactKind::NsisSetup)
            .expect("the older installer verifies against the key of the app")
    };

    // 1. A new install: the older release if there is one, else the newest.
    let (first, first_version) = match &old {
        Some((file, sig, version)) => (verify_old(file, sig, version), version.clone()),
        None => (verify_new(), manifest.version.clone()),
    };
    let installed = platform
        .install(&app, first, None)
        .unwrap_or_else(|e| panic!("install: {e} (entries: {:?})", hkcu_entries_of_the_app()));
    eprintln!("installed: {installed:?}");
    eprintln!("entries: {:?}", hkcu_entries_of_the_app());
    assert_eq!(installed.kind, InstallKind::NsisUser);
    assert_eq!(installed.managed, Managed::ByLauncher);
    assert_eq!(installed.version.as_ref(), Some(&first_version));
    // For the user, below %LOCALAPPDATA%, with no rights asked for.
    let local = env_dir("LOCALAPPDATA");
    assert!(
        installed
            .location
            .to_string_lossy()
            .to_lowercase()
            .starts_with(&local.to_string_lossy().to_lowercase()),
        "{} is not below {}",
        installed.location.display(),
        local.display()
    );
    let exe = exe_path(&installed, &target)
        .unwrap_or_else(|e| panic!("{e}; the folder holds {:?}", dir_names(&installed.location)));
    assert!(exe.exists());
    assert!(
        installed.location.join("uninstall.exe").exists(),
        "{:?}",
        dir_names(&installed.location)
    );
    let location = installed.location.clone();

    // The registry says what the installer made it say.
    assert_eq!(platform.detect(&app).unwrap().as_ref(), Some(&installed));
    assert!(!platform.is_running(&installed));
    let entries: Vec<_> = RealRegistry
        .uninstall_entries()
        .into_iter()
        .filter(|e| e.display_name == "Nimble Newt")
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].hive, Hive::CurrentUser);
    assert!(!entries[0].windows_installer);

    // 2. Open: the app starts (no shell), and while it runs the launcher changes nothing.
    platform.open(&app, &installed).unwrap();
    wait_for("the app runs", Duration::from_secs(60), || {
        platform.is_running(&installed)
    });
    assert_eq!(
        platform.install(&app, verify_new(), Some(&installed)),
        Err(PlatformError::AppRunning)
    );
    assert_eq!(
        platform.uninstall(&app, &installed),
        Err(PlatformError::AppRunning)
    );
    close_app(&location);
    assert!(!platform.is_running(&installed));

    // 3. Update to the newest release, over the install that is there.
    let found = platform.detect(&app).unwrap().unwrap();
    let updated = platform
        .install(&app, verify_new(), Some(&found))
        .unwrap_or_else(|e| panic!("update: {e} (entries: {:?})", hkcu_entries_of_the_app()));
    assert_eq!(updated.location, location, "updated in place");
    assert_eq!(updated.version.as_ref(), Some(&manifest.version));
    assert_eq!(platform.detect(&app).unwrap().as_ref(), Some(&updated));
    // The same release again is also fine (a repair), and the old one is not "newer" than it.
    let again = platform
        .install(&app, verify_new(), Some(&updated))
        .unwrap();
    assert_eq!(again.version.as_ref(), Some(&manifest.version));

    // 4. Remove: what the app keeps for the user stays.
    let roaming = env_dir("APPDATA").join(NN_IDENTIFIER);
    let local_data = local.join(NN_IDENTIFIER);
    let mut markers = Vec::new();
    for dir in [&roaming, &local_data] {
        std::fs::create_dir_all(dir).unwrap();
        let marker = dir.join("hedgerow-test-marker.txt");
        std::fs::write(&marker, b"the user's own file").unwrap();
        markers.push(marker);
    }
    platform.uninstall(&app, &again).unwrap_or_else(|e| {
        panic!(
            "uninstall: {e}; the folder holds {:?}",
            dir_names(&location)
        )
    });
    assert_eq!(platform.detect(&app).unwrap(), None);
    assert!(
        hkcu_entries_of_the_app().is_empty(),
        "{:?}",
        hkcu_entries_of_the_app()
    );
    assert!(!location.join("nimble-newt.exe").exists());
    assert!(!location.join("uninstall.exe").exists());
    for marker in &markers {
        assert_eq!(
            std::fs::read(marker).unwrap(),
            b"the user's own file",
            "{} was removed",
            marker.display()
        );
    }
    for marker in markers {
        let _ = std::fs::remove_file(marker);
    }
    // Where the launcher puts what it downloads.
    let downloads = downloads_dir().unwrap();
    assert!(downloads.starts_with(&local));
}

fn dir_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// The version of the launcher's own entry in the list of installed programs is written in place.
#[test]
#[ignore = "writes to the registry of the current user; CI runs it on a Windows runner"]
fn display_version_of_a_key_is_written() {
    use windows_registry::CURRENT_USER;
    let name = format!("HedgerowTest-{}", std::process::id());
    let path = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{name}");
    let key = CURRENT_USER.create(&path).unwrap();
    key.set_string("DisplayName", "Hedgerow test").unwrap();
    key.set_string("DisplayVersion", "0.1.0").unwrap();
    set_display_version(&name, &"0.2.0".parse().unwrap()).unwrap();
    assert_eq!(key.get_string("DisplayVersion").unwrap(), "0.2.0");
    // Only for the entry of the same folder (the installer writes it in quotes).
    key.set_string("InstallLocation", r#""C:\HedgerowTest\here""#)
        .unwrap();
    let v3 = "0.3.0".parse().unwrap();
    assert_eq!(
        set_display_version_at(&name, &v3, Path::new(r"C:\HedgerowTest\elsewhere")),
        Ok(false)
    );
    assert_eq!(key.get_string("DisplayVersion").unwrap(), "0.2.0");
    assert_eq!(
        set_display_version_at(&name, &v3, Path::new(r"c:\hedgerowtest\HERE")),
        Ok(true)
    );
    assert_eq!(key.get_string("DisplayVersion").unwrap(), "0.3.0");
    drop(key);
    // A key that is not there is not made.
    assert!(set_display_version(&format!("{name}-missing"), &"0.2.0".parse().unwrap()).is_err());
    let parent = CURRENT_USER
        .options()
        .read()
        .write()
        .open(r"Software\Microsoft\Windows\CurrentVersion\Uninstall")
        .unwrap();
    parent.remove_tree(&name).unwrap();
}

/// The store lookup works from a program that is not a store app: a family that is not installed is
/// not found (and nothing crashes), and a family of the system is looked up. Whether the system
/// has that package depends on the edition of Windows, so only the answer for the absent one is
/// checked.
#[test]
#[ignore = "asks the package manager of the system; CI runs it on a Windows runner"]
fn store_lookup_answers_for_packages_that_are_there_or_not() {
    use hedgerow_platform::windows::MsixSource;
    use hedgerow_platform::windows_msix::RealMsix;
    assert_eq!(
        RealMsix.installed_version("OplandTech.NoSuchApp_8wekyb3d8bbwe"),
        None
    );
    let shell = RealMsix.installed_version("Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy");
    eprintln!("ShellExperienceHost: {shell:?}");
}

/// A copy of the installer in `dir`, named as the signature names it.
fn saved_as(src: &Path, dir: &Path, version: &Version) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let dest = dir.join(format!("Nimble Newt_{version}_x64-setup.exe"));
    std::fs::copy(src, &dest).unwrap();
    dest
}
