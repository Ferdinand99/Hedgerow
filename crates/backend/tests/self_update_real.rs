//! The self-update against real files, on the systems it is made for: a program that is running is
//! replaced by an update that was packed by `scripts/package-launcher.sh` (the script of the release
//! workflow), signed with a test key, served over HTTPS, downloaded, verified and put in place; and
//! the new program is started with `--relaunched` and cleans up after the update.
//!
//! The programs are two small binaries of this crate (`probe/`): `old` stands in for the running
//! launcher and `new` for the launcher of the release. These tests are ignored in a normal run: they
//! start programs and, on a Mac, use `open`. CI runs them on a Windows and a macOS runner:
//!
//!   cargo test -p hedgerow-backend --test self_update_real -- --ignored --test-threads 1

mod support;

#[path = "support/self_world.rs"]
mod self_world;

#[allow(unused_imports)]
use self_world::*;

#[cfg(any(windows, target_os = "macos"))]
mod real {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command as Process};
    use std::time::{Duration, Instant};

    use hedgerow_backend::{Command, SelfUpdateState};

    use crate::self_world::*;
    use crate::support::*;

    const PROBE_OLD: &str = env!("CARGO_BIN_EXE_self-update-probe-old");
    const PROBE_NEW: &str = env!("CARGO_BIN_EXE_self-update-probe-new");

    fn script() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/package-launcher.sh")
    }

    /// A path as the shell of the script wants it (forward slashes work on Windows too).
    fn sh(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    /// The bash of Git on Windows: `bash` alone can be the one of WSL, which is not installed on the
    /// runners and is not what the script is written for.
    fn bash() -> PathBuf {
        #[cfg(windows)]
        {
            let roots = [
                std::env::var_os("ProgramFiles"),
                Some("C:\\Program Files".into()),
            ];
            for root in roots.into_iter().flatten() {
                let candidate = Path::new(&root).join("Git").join("bin").join("bash.exe");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        PathBuf::from("bash")
    }

    /// Runs the packaging script and gives the path it prints.
    fn package(args: &[String]) -> PathBuf {
        let output = Process::new(bash())
            .env("ZIP_LEVEL", "1")
            .arg(sh(&script()))
            .args(args)
            .output()
            .expect("bash runs the script");
        assert!(
            output.status.success(),
            "package-launcher.sh failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let last = String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .expect("the script prints the path")
            .trim()
            .to_string();
        PathBuf::from(last)
    }

    fn wait_for(path: &Path, what: &str) {
        let start = Instant::now();
        while !path.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{what}: {} did not appear",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A running program that stays alive until the stop file is there; killed when dropped.
    struct Running {
        child: Child,
        stop: PathBuf,
    }

    impl Running {
        fn start(exe: &Path, stop: PathBuf) -> Running {
            let child = Process::new(exe)
                .arg("--wait")
                .arg(&stop)
                .spawn()
                .expect("the old program starts");
            wait_for(&stop.with_extension("started"), "the old program");
            Running { child, stop }
        }

        /// Lets the program end and waits for it.
        fn end(&mut self) {
            std::fs::write(&self.stop, b"stop").unwrap();
            let status = self.child.wait().expect("the program ends");
            assert!(status.success(), "{status}");
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn release_of(file: Vec<u8>, name: &str, windows: bool) -> Release {
        Release {
            version: "1.1.0",
            notes: "- the real thing",
            file,
            signed_name: name.to_string(),
            signed_version: "1.1.0",
            key: app_key(),
            windows,
            mac: !windows,
        }
    }

    #[cfg(windows)]
    #[ignore = "starts programs; run on a Windows runner"]
    #[tokio::test]
    async fn windows_update_replaces_a_running_program_and_the_new_one_cleans_up() {
        let work = tempfile::tempdir().unwrap();
        let out = work.path().join("out");
        let new_exe = work.path().join("new.exe");
        std::fs::copy(PROBE_NEW, &new_exe).unwrap();
        let license = work.path().join("LICENSE");
        let notices = work.path().join("THIRD-PARTY-NOTICES");
        std::fs::write(&license, LICENSE).unwrap();
        std::fs::write(&notices, NOTICES).unwrap();
        let zip = package(&[
            "windows-zip".into(),
            "1.1.0".into(),
            sh(&new_exe),
            sh(&license),
            sh(&notices),
            sh(&out),
        ]);
        let name = zip.file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!(name, "Hedgerow_1.1.0_windows_x86_64.zip");

        let w = SelfWorld::start(
            SelfOptions::windows(),
            Some(release_of(read(&zip), &name, true)),
        )
        .await;
        std::fs::copy(PROBE_OLD, &w.exe).unwrap();
        let mut old = Running::start(&w.exe, work.path().join("stop-old"));

        // The program is running while it is replaced.
        let states = w.install().await;
        assert_eq!(states.last(), Some(&SelfUpdateState::Ready), "{states:?}");
        assert_eq!(read(&w.exe), read(Path::new(PROBE_NEW)));
        assert_eq!(read(&old_of(&w.exe)), read(Path::new(PROBE_OLD)));
        let folder = w.exe.parent().unwrap();
        assert_eq!(read(&folder.join("LICENSE")), LICENSE);
        assert_eq!(read(&folder.join("THIRD-PARTY-NOTICES")), NOTICES);
        assert!(
            w.program_dir()
                .iter()
                .all(|n| !n.starts_with(".hedgerow-update-")),
            "{:?}",
            w.program_dir()
        );

        // The old program ends (it holds its file until it does), the new one is started.
        old.end();
        w.send(Command::Relaunch);
        let states = w
            .states_until(|s| {
                matches!(s, SelfUpdateState::Relaunching | SelfUpdateState::Failed(_))
            })
            .await;
        assert_eq!(states, [SelfUpdateState::Relaunching]);
        // A second command starts nothing and only says where things stand.
        w.send(Command::Relaunch);
        let events = w.quiet_events(std::time::Duration::from_millis(500)).await;
        assert_eq!(
            SelfWorld::self_events(&events),
            [SelfUpdateState::Relaunching]
        );
        let note = folder.join("started-by-new.txt");
        wait_for(&note, "the new program");
        assert_eq!(
            std::fs::read_to_string(&note).unwrap().trim(),
            "new --relaunched"
        );
        // The new program removed what the update left.
        assert!(!old_of(&w.exe).exists(), "the .old file is still there");
    }

    #[cfg(target_os = "macos")]
    fn make_app(dir: &Path, probe: &str, version: &str) -> PathBuf {
        let app = dir.join("Hedgerow.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), plist(version)).unwrap();
        std::fs::copy(probe, app.join("Contents/MacOS/hedgerow")).unwrap();
        app
    }

    #[cfg(target_os = "macos")]
    fn plist(version: &str) -> String {
        let id = hedgerow_backend::LAUNCHER_BUNDLE_ID;
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleName</key><string>Hedgerow</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleExecutable</key><string>hedgerow</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
</dict>
</plist>
"#
        )
    }

    #[cfg(target_os = "macos")]
    #[ignore = "starts programs and uses `open`; run on a macOS runner"]
    #[tokio::test]
    async fn macos_update_replaces_a_running_bundle_and_relaunches_it() {
        let work = tempfile::tempdir().unwrap();
        let new_app = make_app(&work.path().join("new"), PROBE_NEW, "1.1.0");
        let targz = package(&[
            "macos-targz".into(),
            sh(&new_app),
            sh(&work.path().join("out/Hedgerow.app.tar.gz")),
        ]);

        let w = SelfWorld::start(
            SelfOptions::mac(),
            Some(release_of(read(&targz), "Hedgerow.app.tar.gz", false)),
        )
        .await;
        // The running bundle, with a program that can run.
        let bundle = w.dir.path().join("apps/Hedgerow.app");
        std::fs::write(bundle.join("Contents/Info.plist"), plist("1.0.0")).unwrap();
        std::fs::copy(PROBE_OLD, &w.exe).unwrap();
        let mut old = Running::start(&w.exe, work.path().join("stop-old"));

        let states = w.install().await;
        assert_eq!(states.last(), Some(&SelfUpdateState::Ready), "{states:?}");
        assert_eq!(read(&w.exe), read(Path::new(PROBE_NEW)));
        assert!(std::fs::read_to_string(bundle.join("Contents/Info.plist"))
            .unwrap()
            .contains("<string>1.1.0</string>"));
        // Nothing of the update is left next to the bundle.
        assert_eq!(names(&w.dir.path().join("apps")), ["Hedgerow.app"]);

        old.end();
        w.send(Command::Relaunch);
        let states = w
            .states_until(|s| {
                matches!(s, SelfUpdateState::Relaunching | SelfUpdateState::Failed(_))
            })
            .await;
        assert_eq!(states, [SelfUpdateState::Relaunching]);
        // A second command starts nothing and only says where things stand.
        w.send(Command::Relaunch);
        let events = w.quiet_events(std::time::Duration::from_millis(500)).await;
        assert_eq!(
            SelfWorld::self_events(&events),
            [SelfUpdateState::Relaunching]
        );
        let note = w.dir.path().join("apps/started-by-new.txt");
        wait_for(&note, "the new program");
        assert_eq!(
            std::fs::read_to_string(&note).unwrap().trim(),
            "new --relaunched"
        );
    }
}
