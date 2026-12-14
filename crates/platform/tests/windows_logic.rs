//! The logic of the Windows install. It works on the text of the registry and on folders, so it is
//! tested on every system; the registry itself, the store and the real installer are in
//! `windows_real.rs` (an ignored test that CI runs on a Windows runner).

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hedgerow_catalog::WindowsTarget;
use hedgerow_core::ArtifactKind;
use hedgerow_platform::running::windows_path_is_under;
use hedgerow_platform::windows::{
    classify, downloads_dir_in, exe_path, install_location_is, nsis_install_args,
    nsis_uninstall_args, set_display_version, set_display_version_at, uninstall_tail,
    uninstaller_path, Hive, MsixSource, OpenTarget, RegistrySource, UninstallEntry,
    WindowsPlatform,
};
use hedgerow_platform::{InstallKind, Installation, Managed, PlatformError};
use support::*;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn t() -> WindowsTarget {
    windows_only_app().platforms.windows_x86_64.unwrap()
}

fn t_msix() -> WindowsTarget {
    WindowsTarget {
        msix_family: Some("OplandTech.NimbleNewt_8wekyb3d8bbwe".into()),
        ..t()
    }
}

// ---- entries of the registry, as Windows and the installers write them -----------------------

const USER_DIR: &str = r"C:\Users\u\AppData\Local\Nimble Newt";

fn hkcu(name: &str, version: &str) -> UninstallEntry {
    UninstallEntry {
        hive: Hive::CurrentUser,
        key_name: name.to_string(),
        display_name: name.to_string(),
        display_version: Some(version.to_string()),
        // The NSIS installer of Tauri writes both in quotes.
        install_location: Some(PathBuf::from(format!("\"{USER_DIR}\""))),
        uninstall_string: Some(format!("\"{USER_DIR}\\uninstall.exe\"")),
        windows_installer: false,
    }
}

fn hklm_nsis(name: &str) -> UninstallEntry {
    UninstallEntry {
        hive: Hive::LocalMachine,
        install_location: Some(PathBuf::from(r"C:\Program Files\Nimble Newt")),
        uninstall_string: Some(r#""C:\Program Files\Nimble Newt\uninstall.exe""#.to_string()),
        ..hkcu(name, "0.5.0")
    }
}

fn hklm_msi(name: &str) -> UninstallEntry {
    UninstallEntry {
        hive: Hive::LocalMachine,
        key_name: "{8F5D2B1C-0000-4000-8000-000000000001}".to_string(),
        display_name: name.to_string(),
        display_version: Some("0.5.0".to_string()),
        install_location: Some(PathBuf::from(r"C:\Program Files\Nimble Newt\")),
        uninstall_string: Some("MsiExec.exe /X{8F5D2B1C-0000-4000-8000-000000000001}".to_string()),
        windows_installer: true,
    }
}

/// An entry whose uninstaller is `uninstall_string` and whose folder is the user's.
fn e(uninstall_string: &str) -> UninstallEntry {
    UninstallEntry {
        uninstall_string: Some(uninstall_string.to_string()),
        ..hkcu("Nimble Newt", "0.5.0")
    }
}

// ---- finding: who looks after what ------------------------------------------------------------

#[test]
fn hkcu_nsis_is_managed_by_launcher() {
    let i = classify(&[hkcu("Nimble Newt", "0.5.0")], &t(), None).unwrap();
    assert_eq!(
        (i.kind, i.managed),
        (InstallKind::NsisUser, Managed::ByLauncher)
    );
    assert_eq!(i.version, Some(ver("0.5.0")));
    // The quotes of the registry value are not part of the path.
    assert_eq!(i.location, PathBuf::from(USER_DIR));
}

#[test]
fn msi_is_managed_by_app() {
    let i = classify(&[hklm_msi("Nimble Newt")], &t(), None).unwrap();
    assert_eq!((i.kind, i.managed), (InstallKind::Msi, Managed::ByApp));
    assert_eq!(i.version, Some(ver("0.5.0")));
    assert_eq!(i.location, PathBuf::from(r"C:\Program Files\Nimble Newt"));
}

#[test]
fn msi_wins_over_nsis() {
    let both = [hkcu("Nimble Newt", "0.5.0"), hklm_msi("Nimble Newt")];
    assert_eq!(classify(&both, &t(), None).unwrap().kind, InstallKind::Msi);
    // Whatever the order of the registry.
    let both = [hklm_msi("Nimble Newt"), hkcu("Nimble Newt", "0.5.0")];
    assert_eq!(classify(&both, &t(), None).unwrap().kind, InstallKind::Msi);
}

#[test]
fn an_msi_is_not_located_by_its_uninstall_command() {
    // "MsiExec.exe /X{...}" says nothing about where the app is.
    let mut msi = hklm_msi("Nimble Newt");
    msi.install_location = None;
    msi.uninstall_string = Some(r"C:\Windows\System32\msiexec.exe /X{AB}".to_string());
    let i = classify(&[msi], &t(), None).unwrap();
    assert_eq!(i.kind, InstallKind::Msi);
    assert_eq!(i.location, PathBuf::new());
}

#[test]
fn machine_nsis_is_managed_by_app() {
    let i = classify(&[hklm_nsis("Nimble Newt")], &t(), None).unwrap();
    assert_eq!(
        (i.kind, i.managed),
        (InstallKind::NsisMachine, Managed::ByApp)
    );
    // An install for all users wins over one for the user.
    let both = [hkcu("Nimble Newt", "0.4.0"), hklm_nsis("Nimble Newt")];
    assert_eq!(
        classify(&both, &t(), None).unwrap().kind,
        InstallKind::NsisMachine
    );
}

#[test]
fn msix_is_managed_by_store() {
    let i = classify(&[], &t_msix(), Some(ver("0.5.0"))).unwrap();
    assert_eq!((i.kind, i.managed), (InstallKind::Msix, Managed::ByStore));
    assert_eq!(i.version, Some(ver("0.5.0")));
    // A package that is not looked for is not found: only a catalog that names the family counts.
    assert_eq!(classify(&[], &t(), Some(ver("0.5.0"))), None);
    // The store wins over what else is on the disk.
    let with_nsis = [hkcu("Nimble Newt", "0.4.0")];
    assert_eq!(
        classify(&with_nsis, &t_msix(), Some(ver("0.5.0")))
            .unwrap()
            .kind,
        InstallKind::Msix
    );
}

#[test]
fn similar_name_does_not_match() {
    assert!(classify(&[hkcu("Nimble Newt Beta", "1.0.0")], &t(), None).is_none());
    assert!(classify(&[hkcu("nimble newt", "1.0.0")], &t(), None).is_none());
    assert!(classify(&[hkcu("Nimble Newt ", "1.0.0")], &t(), None).is_none());
}

#[test]
fn the_install_of_the_user_is_located_by_install_location_only() {
    // Finding and removing agree: without `InstallLocation` the launcher can not remove the
    // install (the uninstaller must be in that folder), so it is not the launcher's either.
    let mut entry = hkcu("Nimble Newt", "0.5.0");
    entry.install_location = None;
    assert!(classify(&[entry.clone()], &t(), None).is_none());
    entry.install_location = Some(PathBuf::from(" "));
    assert!(classify(&[entry], &t(), None).is_none());
    // An install for all users is only looked at and opened, so the folder of its uninstaller
    // will do.
    let mut machine = hklm_nsis("Nimble Newt");
    machine.install_location = None;
    let i = classify(&[machine], &t(), None).unwrap();
    assert_eq!(i.kind, InstallKind::NsisMachine);
    assert_eq!(i.location, PathBuf::from(r"C:\Program Files\Nimble Newt"));
}

#[test]
fn a_percent_sign_is_an_ordinary_character_in_a_path() {
    // A user name may have one (the registry reader only passes on REG_SZ values).
    let dir = r"C:\Users\50%\AppData\Local\Nimble Newt";
    let mut entry = hkcu("Nimble Newt", "0.5.0");
    entry.install_location = Some(PathBuf::from(format!("\"{dir}\"")));
    entry.uninstall_string = Some(format!("\"{dir}\\uninstall.exe\""));
    let i = classify(&[entry.clone()], &t(), None).unwrap();
    assert_eq!(i.kind, InstallKind::NsisUser);
    assert_eq!(i.location, PathBuf::from(dir));
    assert!(uninstaller_path(&entry).is_ok());
    assert_eq!(uninstall_tail(Path::new(dir)).unwrap(), format!("_?={dir}"));
}

#[test]
fn an_install_for_the_user_must_say_where_it_is() {
    // Without a place the launcher could not change or remove it, so it is not "its" install.
    let mut entry = hkcu("Nimble Newt", "0.5.0");
    entry.install_location = Some(PathBuf::from(r"..\..\Windows"));
    entry.uninstall_string = Some("cmd.exe /c evil".into());
    assert!(classify(&[entry], &t(), None).is_none());
}

#[test]
fn versions_are_read_leniently() {
    let v = |text: &str| {
        classify(&[hkcu("Nimble Newt", text)], &t(), None)
            .unwrap()
            .version
    };
    assert_eq!(v("0.5"), Some(ver("0.5.0")));
    assert_eq!(v("1"), Some(ver("1.0.0")));
    assert_eq!(v("0.5.0.0"), Some(ver("0.5.0")));
    assert_eq!(v("0.6.0-rc.1"), Some(ver("0.6.0-rc.1")));
    assert_eq!(v("two"), None);
    assert_eq!(v(""), None);
}

// ---- the uninstaller and the program ----------------------------------------------------------

#[test]
fn uninstaller_must_live_in_install_dir() {
    assert!(uninstaller_path(&e(
        r#""C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe""#
    ))
    .is_ok());
    assert!(uninstaller_path(&e(r"C:\Windows\System32\cmd.exe /c evil")).is_err());
    assert!(uninstaller_path(&e(r#""C:\Other\uninstall.exe""#)).is_err());
}

#[test]
fn uninstaller_path_is_read_as_a_plain_path() {
    // With or without quotes, in any case.
    assert!(uninstaller_path(&e(r"C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe")).is_ok());
    assert!(uninstaller_path(&e(r"c:\users\U\appdata\local\NIMBLE newt\Uninstall.EXE")).is_ok());
    let path = uninstaller_path(&e(&format!("\"{USER_DIR}\\uninstall.exe\""))).unwrap();
    assert!(path.to_string_lossy().ends_with("uninstall.exe"));
    // Anything else on the line: arguments, another file, more quotes, a relative or odd path.
    for bad in [
        r#""C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe" /S"#,
        r#""C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe" & calc"#,
        r"C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe /S",
        r#""C:\Users\u\AppData\Local\Nimble Newt\setup.exe""#,
        r#""C:\Users\u\AppData\Local\Nimble Newt\sub\uninstall.exe""#,
        r#""C:\Users\u\AppData\Local\Nimble Newt\..\Nimble Newt\uninstall.exe""#,
        r#""C:\Users\u\AppData\Local\Nimble Newt\\uninstall.exe""#,
        r#"""C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe"""#,
        r#""C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe"#,
        r"uninstall.exe",
        r"\\server\share\Nimble Newt\uninstall.exe",
        r"\\?\C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe",
        r"C:\Users\u\AppData\Local\Nimble Newt\uninstall.exe:stream",
        r"%LOCALAPPDATA%\Nimble Newt\uninstall.exe",
        "",
    ] {
        assert_eq!(
            uninstaller_path(&e(bad)),
            Err(PlatformError::NotManagedByLauncher),
            "{bad:?}"
        );
    }
    // No uninstall command, no install folder, or an MSI.
    let mut none = hkcu("Nimble Newt", "0.5.0");
    none.uninstall_string = None;
    assert!(uninstaller_path(&none).is_err());
    let mut no_dir = hkcu("Nimble Newt", "0.5.0");
    no_dir.install_location = None;
    assert!(uninstaller_path(&no_dir).is_err());
    assert!(uninstaller_path(&hklm_msi("Nimble Newt")).is_err());
}

#[test]
fn install_folders_that_are_not_plain_are_refused() {
    // The folder in the entry must be a plain absolute path, or the uninstaller is not accepted.
    for bad in [
        r"C:\Users\u\AppData\Local\..\Local\Nimble Newt",
        r"C:\Users\u\AppData\Local\.\Nimble Newt",
        r"C:\Users\u\AppData\Local\Nimble Newt.",
        r"C:\Users\u\AppData\Local\Nimble Newt ",
        r"C:\Users\u\AppData\Local\Nimble|Newt",
        r"C:\Users\u\AppData\Local\Nimble*Newt",
        r"C:\Users\u\AppData\Local\Nimble:Newt",
        r"C:\\Users\u\AppData\Local\Nimble Newt",
        r"C:\",
        r"C:",
        r"Local\Nimble Newt",
        r"\Nimble Newt",
        r"\\server\share\Nimble Newt",
        r"\\?\C:\Nimble Newt",
        r"\\.\C:\Nimble Newt",
    ] {
        let mut entry = hkcu("Nimble Newt", "0.5.0");
        entry.install_location = Some(PathBuf::from(bad));
        entry.uninstall_string = Some(format!("{bad}\\uninstall.exe"));
        assert!(uninstaller_path(&entry).is_err(), "{bad:?}");
        assert!(classify(&[entry], &t(), None).is_none(), "{bad:?}");
    }
}

#[test]
fn silent_args_are_exact() {
    assert_eq!(nsis_install_args(), ["/S"]);
    assert_eq!(nsis_uninstall_args(), ["/S"]);
}

#[test]
fn uninstall_tail_names_the_folder_without_quotes() {
    assert_eq!(
        uninstall_tail(Path::new(USER_DIR)).unwrap(),
        format!("_?={USER_DIR}")
    );
    // Only a plain folder is handed over.
    assert_eq!(uninstall_tail(Path::new(r"C:\a\..\b")), None);
    assert_eq!(uninstall_tail(Path::new(r#"C:\a"b"#)), None);
    assert_eq!(uninstall_tail(Path::new("")), None);
}

#[test]
fn the_program_must_be_in_the_install_folder() {
    let d = tmp();
    let inst = |loc: &Path| Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: Some(ver("1.0.0")),
        location: loc.to_path_buf(),
    };
    // Not there.
    assert!(exe_path(&inst(d.path()), &t()).is_err());
    std::fs::write(d.path().join("nimble-newt.exe"), b"MZ").unwrap();
    assert_eq!(
        exe_path(&inst(d.path()), &t()).unwrap(),
        d.path().join("nimble-newt.exe")
    );
    // A catalog name that is a path is not a name.
    for name in ["..\\x.exe", "a/b.exe", "C:\\x.exe", "x.exe:s", ""] {
        let target = WindowsTarget {
            exe_name: name.to_string(),
            ..t()
        };
        assert!(exe_path(&inst(d.path()), &target).is_err(), "{name:?}");
    }
    // No place, or a relative one.
    assert!(exe_path(&inst(Path::new("")), &t()).is_err());
    assert!(exe_path(&inst(Path::new("Nimble Newt")), &t()).is_err());
    // A folder with that name is not a program.
    let dir_exe = tmp();
    std::fs::create_dir(dir_exe.path().join("nimble-newt.exe")).unwrap();
    assert!(exe_path(&inst(dir_exe.path()), &t()).is_err());
}

#[cfg(unix)]
#[test]
fn a_linked_program_or_folder_is_refused() {
    let d = tmp();
    let real = d.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("nimble-newt.exe"), b"MZ").unwrap();
    let inst = |loc: &Path| Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: None,
        location: loc.to_path_buf(),
    };
    // The folder is a link.
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(exe_path(&inst(&link), &t()).is_err());
    // The program is a link.
    let folder = d.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    std::os::unix::fs::symlink(real.join("nimble-newt.exe"), folder.join("nimble-newt.exe"))
        .unwrap();
    assert!(exe_path(&inst(&folder), &t()).is_err());
}

#[test]
fn downloads_go_below_the_app_folder_in_local_app_data() {
    assert_eq!(
        downloads_dir_in(Path::new(r"C:\Users\u\AppData\Local")),
        Path::new(r"C:\Users\u\AppData\Local")
            .join("net.opland.hedgerow.desktop")
            .join("downloads")
    );
}

#[test]
fn display_version_of_the_launcher_needs_a_plain_key_name() {
    for bad in ["", "a\\b", "a/b", "a\nb"] {
        assert!(set_display_version(bad, &ver("1.0.0")).is_err(), "{bad:?}");
    }
    #[cfg(not(windows))]
    assert_eq!(
        set_display_version("Hedgerow", &ver("1.0.0")),
        Err(PlatformError::NotSupported)
    );
}

#[test]
fn windows_paths_are_compared_the_way_windows_does() {
    let under = windows_path_is_under;
    assert!(under(r"C:\Apps\X\x.exe", r"C:\Apps\X"));
    assert!(under(r"c:\apps\x\sub\x.exe", r"C:\APPS\x\"));
    assert!(under(r"C:/Apps/X/x.exe", r"C:\Apps\X"));
    assert!(under(r"\\?\C:\Apps\X\x.exe", r"C:\Apps\X"));
    assert!(under(r"C:\Apps\X\x.exe", r"\\?\C:\Apps\X"));
    assert!(under(r"C:\Apps\X", r"C:\Apps\X"));
    // A folder with a longer name is another folder.
    assert!(!under(r"C:\Apps\X2\x.exe", r"C:\Apps\X"));
    assert!(!under(r"C:\Apps\Y\x.exe", r"C:\Apps\X"));
    assert!(!under(r"C:\Apps\x.exe", r"C:\Apps\X"));
    assert!(!under(r"C:\Apps\X\x.exe", ""));
}

// ---- the platform, with a registry and installers of the test ---------------------------------

type Registry = Arc<Mutex<Vec<UninstallEntry>>>;

struct FakeRegistry(Registry);

impl RegistrySource for FakeRegistry {
    fn uninstall_entries(&self) -> Vec<UninstallEntry> {
        self.0.lock().unwrap().clone()
    }
}

struct FakeMsix(Option<semver::Version>);

impl MsixSource for FakeMsix {
    fn installed_version(&self, _family: &str) -> Option<semver::Version> {
        self.0.clone()
    }
}

fn platform_with(registry: &Registry, msix: Option<semver::Version>) -> WindowsPlatform {
    WindowsPlatform {
        registry: Box::new(FakeRegistry(registry.clone())),
        msix: Box::new(FakeMsix(msix)),
    }
}

fn platform(registry: &Registry) -> WindowsPlatform {
    platform_with(registry, None)
}

fn new_registry() -> Registry {
    Arc::new(Mutex::new(Vec::new()))
}

/// The entry that an NSIS installer of the user writes for an install in `location`.
fn user_entry(location: &Path, version: &str) -> UninstallEntry {
    UninstallEntry {
        hive: Hive::CurrentUser,
        key_name: "Nimble Newt".into(),
        display_name: "Nimble Newt".into(),
        display_version: Some(version.into()),
        install_location: Some(PathBuf::from(format!("\"{}\"", location.display()))),
        uninstall_string: Some(format!("\"{}\"", location.join("uninstall.exe").display())),
        windows_installer: false,
    }
}

/// An installed app: the folder, the program and the uninstaller, and the registry entry.
fn make_install(registry: &Registry, location: &Path, version: &str) {
    std::fs::create_dir_all(location).unwrap();
    std::fs::write(location.join("nimble-newt.exe"), b"MZ old").unwrap();
    std::fs::write(location.join("uninstall.exe"), b"MZ uninstall").unwrap();
    let mut entries = registry.lock().unwrap();
    entries.retain(|e| e.key_name != "Nimble Newt");
    entries.push(user_entry(location, version));
}

fn installation(location: &Path, version: &str) -> Installation {
    Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: Some(ver(version)),
        location: location.to_path_buf(),
    }
}

/// What the runner of a test was asked to start.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    program: PathBuf,
    args: Vec<String>,
    tail: Option<String>,
}

type Calls = Arc<Mutex<Vec<Call>>>;

/// A runner that records the calls and plays the installer (for a program called `...setup.exe`)
/// or the uninstaller (`uninstall.exe`): the installer makes the app in `location` in `version`;
/// the uninstaller removes it, except itself, as an NSIS uninstaller does in place. `code` is what
/// it ends with; `effect` says whether it does its work.
fn runner(
    registry: &Registry,
    location: &Path,
    version: &str,
    code: i32,
    effect: bool,
    calls: &Calls,
) -> impl Fn(&Path, &[&str], Option<&str>) -> Result<i32, PlatformError> {
    let registry = registry.clone();
    let location = location.to_path_buf();
    let version = version.to_string();
    let calls = calls.clone();
    move |program: &Path, args: &[&str], tail: Option<&str>| {
        calls.lock().unwrap().push(Call {
            program: program.to_path_buf(),
            args: args.iter().map(|a| a.to_string()).collect(),
            tail: tail.map(str::to_string),
        });
        if effect {
            let name = program
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_lowercase();
            if name.ends_with("setup.exe") {
                make_install(&registry, &location, &version);
            } else if name == "uninstall.exe" {
                let _ = std::fs::remove_file(location.join("nimble-newt.exe"));
                registry.lock().unwrap().clear();
            }
        }
        Ok(code)
    }
}

fn new_calls() -> Calls {
    Arc::new(Mutex::new(Vec::new()))
}

/// A verified installer of `version`, in a folder of its own.
fn setup(dir: &Path, version: &str) -> hedgerow_core::VerifiedArtifact {
    std::fs::create_dir_all(dir).unwrap();
    verified_as(
        dir,
        &format!("Nimble Newt_{version}_x64-setup.exe"),
        version,
        b"an installer",
        ArtifactKind::NsisSetup,
    )
}

#[test]
fn detect_reports_a_launcher_managed_install() {
    let d = tmp();
    let reg = new_registry();
    let p = platform(&reg);
    assert_eq!(p.detect_impl(&windows_only_app()).unwrap(), None);
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.2.3");
    assert_eq!(
        p.detect_impl(&windows_only_app()).unwrap(),
        Some(installation(&loc, "1.2.3"))
    );
}

#[test]
fn detect_ignores_an_entry_whose_folder_is_gone() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.2.3");
    std::fs::remove_dir_all(&loc).unwrap();
    assert_eq!(
        platform(&reg).detect_impl(&windows_only_app()).unwrap(),
        None
    );
}

#[test]
fn detect_on_a_system_without_a_windows_build_is_not_supported() {
    let reg = new_registry();
    assert_eq!(
        platform(&reg).detect_impl(&nn_app()),
        Err(PlatformError::NotSupported)
    );
}

#[test]
fn install_runs_the_verified_file_with_the_silent_flag_only() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    let artifact = setup(&d.path().join("downloads"), "2.0.0");
    let file = artifact.path().to_path_buf();
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    let inst = platform(&reg)
        .install_impl(&windows_only_app(), artifact, None, &run)
        .unwrap();
    assert_eq!(inst, installation(&loc, "2.0.0"));
    // Exactly one program was started: the file that was verified, with `/S` and nothing else.
    assert_eq!(
        *calls.lock().unwrap(),
        [Call {
            program: file.clone(),
            args: vec!["/S".into()],
            tail: None
        }]
    );
    // The download is the caller's to remove.
    assert!(file.exists());
}

#[test]
fn install_updates_the_app_that_is_there() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let existing = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    let artifact = setup(&d.path().join("downloads"), "2.0.0");
    let inst = p
        .install_impl(&windows_only_app(), artifact, Some(&existing), &run)
        .unwrap();
    assert_eq!(inst.version, Some(ver("2.0.0")));
    assert_eq!(inst.location, loc);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn install_refuses_what_something_else_looks_after() {
    let d = tmp();
    let loc = d.path().join("Local").join("Nimble Newt");
    for (what, entries, msix) in [
        ("msi", vec![hklm_msi("Nimble Newt")], None),
        ("all users", vec![hklm_nsis("Nimble Newt")], None),
        ("store", vec![], Some(ver("1.0.0"))),
    ] {
        let reg = new_registry();
        reg.lock().unwrap().extend(entries);
        let p = platform_with(&reg, msix);
        let app = {
            // A catalog entry that names the store family.
            let mut v = serde_json::to_value(windows_only_app()).unwrap();
            v["platforms"]["windows_x86_64"]["msix_family"] =
                serde_json::json!("OplandTech.NimbleNewt_8wekyb3d8bbwe");
            serde_json::from_value::<hedgerow_catalog::AppEntry>(v).unwrap()
        };
        let calls = new_calls();
        let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
        let r = p.install_impl(&app, setup(&d.path().join(what), "2.0.0"), None, &run);
        assert_eq!(r, Err(PlatformError::NotManagedByLauncher), "{what}");
        assert!(
            calls.lock().unwrap().is_empty(),
            "{what}: nothing is started"
        );
    }
}

#[test]
fn install_goes_by_the_registry_and_not_by_what_the_caller_says() {
    let d = tmp();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&new_registry(), &loc, "1.0.0");
    let calls = new_calls();

    // The caller thinks the app is the user's, the registry says an MSI looks after it.
    let reg = new_registry();
    reg.lock().unwrap().push(hklm_msi("Nimble Newt"));
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    let said = installation(&loc, "1.0.0");
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("a"), "2.0.0"),
        Some(&said),
        &run,
    );
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));

    // The caller says another place than the registry does.
    let reg = new_registry();
    make_install(&reg, &loc, "1.0.0");
    let elsewhere = installation(&d.path().join("Other").join("Nimble Newt"), "1.0.0");
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("b"), "2.0.0"),
        Some(&elsewhere),
        &run,
    );
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));

    // The caller says it is an install that the launcher does not look after.
    let mut by_app = installation(&loc, "1.0.0");
    by_app.managed = Managed::ByApp;
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("c"), "2.0.0"),
        Some(&by_app),
        &run,
    );
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    by_app.managed = Managed::ByLauncher;
    by_app.kind = InstallKind::NsisMachine;
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("d"), "2.0.0"),
        Some(&by_app),
        &run,
    );
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn install_takes_only_an_installer_for_windows() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    // A verified archive of a Mac app is not an installer.
    let wrong = verified_as(
        d.path(),
        "Nimble Newt.app.tar.gz",
        "2.0.0",
        b"x",
        ArtifactKind::AppTarGz,
    );
    assert_eq!(
        platform(&reg).install_impl(&windows_only_app(), wrong, None, &run),
        Err(PlatformError::NotSupported)
    );
    // And the entry of an app that has no Windows build.
    assert_eq!(
        platform(&reg).install_impl(&nn_app(), setup(&d.path().join("s"), "2.0.0"), None, &run),
        Err(PlatformError::NotSupported)
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_failed_installer_is_reported_and_the_old_app_is_left() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let existing = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 2, false, &calls);
    let r = p.install_impl(
        &windows_only_app(),
        setup(&d.path().join("downloads"), "2.0.0"),
        Some(&existing),
        &run,
    );
    assert_eq!(r, Err(PlatformError::InstallerFailed(2)));
    assert_eq!(p.detect_impl(&windows_only_app()).unwrap(), Some(existing));
    assert!(loc.join("nimble-newt.exe").exists());
}

#[test]
fn an_installer_that_leaves_another_version_is_a_mismatch() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    let calls = new_calls();
    // The installer ends well but the app that is registered afterwards is 1.0.0, not 2.0.0.
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("downloads"), "2.0.0"),
        None,
        &run,
    );
    assert!(
        matches!(&r, Err(PlatformError::IdentityMismatch { expected, found })
            if expected == "2.0.0" && found == "1.0.0"),
        "{r:?}"
    );
    // And one that registers nothing at all.
    let reg = new_registry();
    let run = runner(&reg, &loc, "2.0.0", 0, false, &calls);
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("downloads2"), "2.0.0"),
        None,
        &run,
    );
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
}

#[test]
fn an_install_without_the_program_is_refused() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    let calls = new_calls();
    // Registered at the right version, but the program is not in the folder.
    let reg2 = reg.clone();
    let loc2 = loc.clone();
    let run = move |_: &Path, _: &[&str], _: Option<&str>| {
        std::fs::create_dir_all(&loc2).unwrap();
        reg2.lock().unwrap().push(user_entry(&loc2, "2.0.0"));
        Ok(0)
    };
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("downloads"), "2.0.0"),
        None,
        &run,
    );
    assert!(r.is_err(), "{r:?}");
    assert!(calls.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn install_never_goes_through_a_linked_install_folder() {
    let d = tmp();
    let reg = new_registry();
    let real = d.path().join("real");
    make_install(&new_registry(), &real, "1.0.0");
    let link = d.path().join("Local").join("Nimble Newt");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    reg.lock().unwrap().push(user_entry(&link, "1.0.0"));
    let calls = new_calls();
    let run = runner(&reg, &link, "2.0.0", 0, true, &calls);
    let r = platform(&reg).install_impl(
        &windows_only_app(),
        setup(&d.path().join("downloads"), "2.0.0"),
        None,
        &run,
    );
    assert!(matches!(r, Err(PlatformError::Io(_))), "{r:?}");
    assert!(calls.lock().unwrap().is_empty());
}

// ---- a running app ---------------------------------------------------------------------------

/// The running app of these tests: started, and killed when the guard is dropped.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The stand-in for the running app is this test program itself, copied to the place of the app's
/// program and started so that it only waits. The test does nothing in a normal run.
#[test]
fn stand_in_for_a_running_app() {
    if std::env::var_os("HEDGEROW_STAND_IN").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
}

fn start_app(location: &Path) -> Running {
    let exe = location.join("nimble-newt.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let child = std::process::Command::new(&exe)
        .args(["--exact", "stand_in_for_a_running_app", "--nocapture"])
        .env("HEDGEROW_STAND_IN", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let running = Running(child);
    // The process shows up in the list a moment after it starts (longer on a busy runner).
    for _ in 0..200 {
        if !hedgerow_platform::running::processes_under(location).is_empty() {
            return running;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!(
        "the stand-in for the running app is not found under {}",
        location.display()
    );
}

#[test]
fn install_refused_while_the_app_runs() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let existing = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    assert!(!p.is_running_impl(&existing));
    let running = start_app(&loc);
    assert!(p.is_running_impl(&existing));
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    // Whatever the caller says (even that nothing is installed), the process list is asked.
    for said in [Some(&existing), None] {
        let r = p.install_impl(
            &windows_only_app(),
            setup(&d.path().join("downloads"), "2.0.0"),
            said,
            &run,
        );
        assert_eq!(r, Err(PlatformError::AppRunning));
    }
    assert!(calls.lock().unwrap().is_empty());
    // Removing is refused too.
    assert_eq!(
        p.uninstall_impl(&windows_only_app(), &existing, &run),
        Err(PlatformError::AppRunning)
    );
    assert!(calls.lock().unwrap().is_empty());
    // And when it is closed, it goes.
    drop(running);
    for _ in 0..200 {
        if !p.is_running_impl(&existing) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!p.is_running_impl(&existing));
}

// ---- removing ---------------------------------------------------------------------------------

#[test]
fn uninstall_runs_the_uninstaller_in_place_and_keeps_the_user_data() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    // What the app keeps for the user, in the places an app keeps it.
    let roaming = d.path().join("Roaming").join("com.ferdinand99.nimblenewt");
    let local_data = d.path().join("Local").join("com.ferdinand99.nimblenewt");
    for dir in [&roaming, &local_data] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("settings.json"), b"{}").unwrap();
    }
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    p.uninstall_impl(&windows_only_app(), &inst, &run).unwrap();

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, loc.join("uninstall.exe"));
    assert_eq!(calls[0].args, ["/S"]);
    // The last argument is `_?=<folder>` so that the call waits for the work to be done.
    assert_eq!(calls[0].tail, Some(format!("_?={}", loc.display())));
    // The uninstaller itself and the empty folder are gone, and nothing else was touched.
    assert!(!loc.exists());
    assert_eq!(p.detect_impl(&windows_only_app()).unwrap(), None);
    for dir in [&roaming, &local_data] {
        assert_eq!(std::fs::read(dir.join("settings.json")).unwrap(), b"{}");
    }
}

#[test]
fn uninstall_leaves_what_it_did_not_make() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    std::fs::write(loc.join("my-notes.txt"), b"mine").unwrap();
    std::fs::create_dir(loc.join("plugins")).unwrap();
    std::fs::write(loc.join("plugins").join("p.dll"), b"p").unwrap();
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    p.uninstall_impl(&windows_only_app(), &inst, &run).unwrap();
    assert!(!loc.join("uninstall.exe").exists());
    assert_eq!(std::fs::read(loc.join("my-notes.txt")).unwrap(), b"mine");
    assert!(loc.join("plugins").join("p.dll").exists());
}

#[test]
fn uninstall_only_removes_what_the_launcher_looks_after() {
    let d = tmp();
    let loc = d.path().join("Local").join("Nimble Newt");
    let calls = new_calls();
    let by_app = Installation {
        kind: InstallKind::Msi,
        managed: Managed::ByApp,
        version: Some(ver("1.0.0")),
        location: PathBuf::from(r"C:\Program Files\Nimble Newt"),
    };
    // An MSI, an install for all users: said by the caller, and found in the registry.
    for entries in [
        vec![hklm_msi("Nimble Newt")],
        vec![hklm_nsis("Nimble Newt")],
    ] {
        let reg = new_registry();
        reg.lock().unwrap().extend(entries);
        let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
        let p = platform(&reg);
        assert_eq!(
            p.uninstall_impl(&windows_only_app(), &by_app, &run),
            Err(PlatformError::NotManagedByLauncher)
        );
        // Even when the caller claims it is the user's own install.
        let claim = installation(Path::new(r"C:\Program Files\Nimble Newt"), "1.0.0");
        assert_eq!(
            p.uninstall_impl(&windows_only_app(), &claim, &run),
            Err(PlatformError::NotManagedByLauncher)
        );
    }
    // Nothing installed at all.
    let reg = new_registry();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    assert_eq!(
        platform(&reg).uninstall_impl(&windows_only_app(), &installation(&loc, "1.0.0"), &run),
        Err(PlatformError::NotManagedByLauncher)
    );
    // A store package.
    let reg = new_registry();
    let p = platform_with(&reg, Some(ver("1.0.0")));
    let store = Installation {
        kind: InstallKind::Msix,
        managed: Managed::ByStore,
        version: Some(ver("1.0.0")),
        location: PathBuf::new(),
    };
    assert_eq!(
        p.uninstall_impl(&windows_only_app(), &store, &run),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn uninstall_goes_by_the_registry_not_by_the_place_the_caller_names() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    // Another folder with a program of the same name (a copy somewhere else).
    let other = d.path().join("Elsewhere");
    make_install(&new_registry(), &other, "1.0.0");
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    let r =
        platform(&reg).uninstall_impl(&windows_only_app(), &installation(&other, "1.0.0"), &run);
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    assert!(calls.lock().unwrap().is_empty());
    assert!(other.join("uninstall.exe").exists());
}

#[test]
fn uninstall_runs_only_an_uninstaller_that_lives_in_the_install_folder() {
    let d = tmp();
    let loc = d.path().join("Local").join("Nimble Newt");
    for command in [
        "cmd.exe /c evil".to_string(),
        r#""C:\Windows\System32\cmd.exe""#.to_string(),
        format!("\"{}\" /S", loc.join("uninstall.exe").display()),
        format!("\"{}\"", loc.join("other.exe").display()),
        format!("\"{}\"", d.path().join("uninstall.exe").display()),
    ] {
        let reg = new_registry();
        make_install(&reg, &loc, "1.0.0");
        reg.lock().unwrap()[0].uninstall_string = Some(command.clone());
        let p = platform(&reg);
        let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
        let calls = new_calls();
        let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
        assert_eq!(
            p.uninstall_impl(&windows_only_app(), &inst, &run),
            Err(PlatformError::NotManagedByLauncher),
            "{command}"
        );
        assert!(calls.lock().unwrap().is_empty(), "{command}");
        assert!(loc.join("nimble-newt.exe").exists());
    }
}

#[test]
fn uninstall_wants_the_program_of_the_app_in_the_folder() {
    // An entry of the right name that points at a folder that is not the app's.
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    std::fs::remove_file(loc.join("nimble-newt.exe")).unwrap();
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    assert!(p.uninstall_impl(&windows_only_app(), &inst, &run).is_err());
    assert!(calls.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn uninstall_never_runs_a_linked_uninstaller() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let elsewhere = d.path().join("evil.exe");
    std::fs::write(&elsewhere, b"MZ").unwrap();
    std::fs::remove_file(loc.join("uninstall.exe")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, loc.join("uninstall.exe")).unwrap();
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    assert!(matches!(
        p.uninstall_impl(&windows_only_app(), &inst, &run),
        Err(PlatformError::Io(_))
    ));
    assert!(calls.lock().unwrap().is_empty());
    assert!(elsewhere.exists());
}

#[test]
fn a_failed_uninstaller_leaves_the_app_as_it_was() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 5, false, &calls);
    assert_eq!(
        p.uninstall_impl(&windows_only_app(), &inst, &run),
        Err(PlatformError::InstallerFailed(5))
    );
    assert!(loc.join("uninstall.exe").exists());
    assert_eq!(p.detect_impl(&windows_only_app()).unwrap(), Some(inst));
}

#[test]
fn an_uninstaller_that_leaves_the_app_registered_is_an_error() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    // Ends well but removes nothing from the registry.
    let run = move |_: &Path, _: &[&str], _: Option<&str>| Ok(0);
    assert!(matches!(
        p.uninstall_impl(&windows_only_app(), &inst, &run),
        Err(PlatformError::Io(_))
    ));
    // Nothing is deleted: the entry still points at the uninstaller, and the app can be removed
    // again.
    assert!(loc.join("uninstall.exe").exists());
    assert!(loc.join("nimble-newt.exe").exists());
    assert_eq!(
        p.detect_impl(&windows_only_app()).unwrap(),
        Some(inst.clone())
    );
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    p.uninstall_impl(&windows_only_app(), &inst, &run).unwrap();
    assert!(!loc.exists());
}

#[test]
fn an_uninstaller_that_leaves_the_program_keeps_its_own_file() {
    // The entry is gone but the program is still there: the uninstaller is left with it.
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let reg2 = reg.clone();
    let run = move |_: &Path, _: &[&str], _: Option<&str>| {
        reg2.lock().unwrap().clear();
        Ok(0)
    };
    p.uninstall_impl(&windows_only_app(), &inst, &run).unwrap();
    assert!(loc.join("uninstall.exe").exists());
    assert!(loc.join("nimble-newt.exe").exists());
}

// ---- opening ----------------------------------------------------------------------------------

#[test]
fn open_starts_the_program_of_the_install_without_a_shell() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    let mut started = Vec::new();
    p.open_impl(&windows_only_app(), &inst, |target| {
        started.push(target);
        Ok(())
    })
    .unwrap();
    assert_eq!(started, [OpenTarget::Program(loc.join("nimble-newt.exe"))]);
}

#[test]
fn open_works_for_installs_that_something_else_looks_after() {
    let d = tmp();
    // An install for all users, in a folder of the test.
    let reg = new_registry();
    let loc = d.path().join("Program Files").join("Nimble Newt");
    std::fs::create_dir_all(&loc).unwrap();
    std::fs::write(loc.join("nimble-newt.exe"), b"MZ").unwrap();
    reg.lock().unwrap().push(UninstallEntry {
        hive: Hive::LocalMachine,
        install_location: Some(loc.clone()),
        uninstall_string: Some(format!("\"{}\"", loc.join("uninstall.exe").display())),
        ..hkcu("Nimble Newt", "1.0.0")
    });
    let p = platform(&reg);
    let inst = p.detect_impl(&windows_only_app()).unwrap().unwrap();
    assert_eq!(inst.kind, InstallKind::NsisMachine);
    let mut started = Vec::new();
    p.open_impl(&windows_only_app(), &inst, |t| {
        started.push(t);
        Ok(())
    })
    .unwrap();
    assert_eq!(started, [OpenTarget::Program(loc.join("nimble-newt.exe"))]);
}

#[test]
fn open_starts_a_store_app_by_its_family() {
    let reg = new_registry();
    let p = platform_with(&reg, Some(ver("1.0.0")));
    let mut v = serde_json::to_value(windows_only_app()).unwrap();
    v["platforms"]["windows_x86_64"]["msix_family"] =
        serde_json::json!("OplandTech.NimbleNewt_8wekyb3d8bbwe");
    let app: hedgerow_catalog::AppEntry = serde_json::from_value(v).unwrap();
    let inst = p.detect_impl(&app).unwrap().unwrap();
    assert_eq!(inst.kind, InstallKind::Msix);
    let mut started = Vec::new();
    p.open_impl(&app, &inst, |t| {
        started.push(t);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        started,
        [OpenTarget::StoreApp(
            "OplandTech.NimbleNewt_8wekyb3d8bbwe!App".into()
        )]
    );
}

#[test]
fn open_refuses_a_place_that_is_not_the_installed_app() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    let other = d.path().join("Other");
    make_install(&new_registry(), &other, "1.0.0");
    let p = platform(&reg);
    let mut started = Vec::new();
    let r = p.open_impl(&windows_only_app(), &installation(&other, "1.0.0"), |t| {
        started.push(t);
        Ok(())
    });
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
    // Nothing installed.
    let r = platform(&new_registry()).open_impl(
        &windows_only_app(),
        &installation(&loc, "1.0.0"),
        |t| {
            started.push(t);
            Ok(())
        },
    );
    assert!(r.is_err());
    // The program is gone.
    std::fs::remove_file(loc.join("nimble-newt.exe")).unwrap();
    let inst = installation(&loc, "1.0.0");
    let r = p.open_impl(&windows_only_app(), &inst, |t| {
        started.push(t);
        Ok(())
    });
    assert!(r.is_err());
    assert!(started.is_empty());
}

// ---- Windows only: junctions ------------------------------------------------------------------

/// A junction is not a symbolic link to the standard library's `is_symlink` on older systems, and
/// needs no right to make; the launcher must refuse it like a link.
#[cfg(windows)]
#[test]
fn a_junction_as_install_folder_is_refused() {
    let d = tmp();
    let real = d.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("nimble-newt.exe"), b"MZ").unwrap();
    std::fs::write(real.join("uninstall.exe"), b"MZ").unwrap();
    let junction = d.path().join("Nimble Newt");
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&real)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let inst = installation(&junction, "1.0.0");
    assert!(exe_path(&inst, &t()).is_err());

    let reg = new_registry();
    reg.lock().unwrap().push(user_entry(&junction, "1.0.0"));
    let calls = new_calls();
    let run = runner(&reg, &junction, "2.0.0", 0, true, &calls);
    let p = platform(&reg);
    assert!(p
        .install_impl(
            &windows_only_app(),
            setup(&d.path().join("downloads"), "2.0.0"),
            None,
            &run
        )
        .is_err());
    assert!(p.uninstall_impl(&windows_only_app(), &inst, &run).is_err());
    assert!(calls.lock().unwrap().is_empty());
    assert!(real.join("uninstall.exe").exists());
    // And the same for a program that is a junction... a file cannot be one, but a folder in
    // its place is not a program either.
}

// ---- what is started is the file that was verified --------------------------------------------

#[test]
fn only_a_verified_installer_with_its_signed_name_is_started() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    let calls = new_calls();
    let run = runner(&reg, &loc, "2.0.0", 0, true, &calls);
    let signed = "Nimble Newt_2.0.0_x64-setup.exe";
    let dir = d.path().join("dl");
    std::fs::create_dir_all(&dir).unwrap();
    // A file that is another file than the signature names, or not a program: the name that it
    // is saved under matters, since the system starts `<path>.exe` for a path without an ending
    // (when there is one) and runs `.bat` and `.cmd` files through the command interpreter.
    for (stored, signed_name) in [
        ("Nimble Newt_2.0.0_x64-setup.bat", signed),
        ("Nimble Newt_2.0.0_x64-setup.cmd", signed),
        ("Nimble Newt_2.0.0_x64-setup", signed),
        ("Nimble Newt_2.0.0_x64-setup.exe.download", signed),
        ("download.exe", signed),
        (
            "Nimble Newt_2.0.0_x64-setup.exe",
            "Nimble Newt_2.0.1_x64-setup.exe",
        ),
        // The signed name is another app's installer.
        (
            "Other App_2.0.0_x64-setup.exe",
            "Other App_2.0.0_x64-setup.exe",
        ),
        (
            "Nimble Newt Beta_2.0.0_x64-setup.exe",
            "Nimble Newt Beta_2.0.0_x64-setup.exe",
        ),
    ] {
        // A file `<path>.exe` that was never verified, next to the verified one.
        std::fs::write(dir.join(format!("{stored}.exe")), b"not verified").unwrap();
        let artifact = verified_at(
            &dir.join(stored),
            signed_name,
            "2.0.0",
            b"an installer",
            ArtifactKind::NsisSetup,
        );
        let r = platform(&reg).install_impl(&windows_only_app(), artifact, None, &run);
        assert!(
            matches!(r, Err(PlatformError::IdentityMismatch { .. })),
            "{stored} / {signed_name}: {r:?}"
        );
        assert!(
            calls.lock().unwrap().is_empty(),
            "{stored}: nothing is started"
        );
    }
    // The name is compared as Windows does, without regard to case.
    let artifact = verified_at(
        &dir.join("NIMBLE NEWT_2.0.0_X64-SETUP.EXE"),
        signed,
        "2.0.0",
        b"an installer",
        ArtifactKind::NsisSetup,
    );
    platform(&reg)
        .install_impl(&windows_only_app(), artifact, None, &run)
        .unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
}

// ---- several keys with the name of the app ----------------------------------------------------

#[test]
fn a_stale_key_does_not_hide_the_install() {
    let d = tmp();
    let reg = new_registry();
    let real = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &real, "1.0.0");
    let mut real_entry = reg.lock().unwrap()[0].clone();
    real_entry.key_name = "ZZZ real".into();
    // Another key of the user with the same name that is sorted first, for a folder that is gone.
    let stale = UninstallEntry {
        key_name: "AAA stale".into(),
        ..user_entry(&d.path().join("Gone").join("Nimble Newt"), "0.9.0")
    };
    *reg.lock().unwrap() = vec![stale, real_entry];
    let p = platform(&reg);
    assert_eq!(
        p.detect_impl(&windows_only_app()).unwrap(),
        Some(installation(&real, "1.0.0"))
    );
    // And an install goes on from there: update, with the stale key left as it was.
    let calls = new_calls();
    let run = runner(&reg, &real, "2.0.0", 0, true, &calls);
    let inst = p
        .install_impl(
            &windows_only_app(),
            setup(&d.path().join("dl"), "2.0.0"),
            None,
            &run,
        )
        .unwrap();
    assert_eq!(inst.location, real);
    assert_eq!(inst.version, Some(ver("2.0.0")));
}

#[test]
fn of_two_keys_the_one_that_holds_the_program_wins() {
    let d = tmp();
    let reg = new_registry();
    let with_program = d.path().join("A").join("Nimble Newt");
    make_install(&reg, &with_program, "1.0.0");
    let good = UninstallEntry {
        key_name: "ZZZ".into(),
        ..reg.lock().unwrap()[0].clone()
    };
    // A folder that exists but holds no program of the app.
    let empty = d.path().join("B").join("Nimble Newt");
    std::fs::create_dir_all(&empty).unwrap();
    let other = UninstallEntry {
        key_name: "AAA".into(),
        ..user_entry(&empty, "0.9.0")
    };
    *reg.lock().unwrap() = vec![other, good];
    assert_eq!(
        platform(&reg).detect_impl(&windows_only_app()).unwrap(),
        Some(installation(&with_program, "1.0.0"))
    );
}

#[test]
fn an_entry_without_install_location_is_neither_found_nor_removed() {
    let d = tmp();
    let reg = new_registry();
    let loc = d.path().join("Local").join("Nimble Newt");
    make_install(&reg, &loc, "1.0.0");
    reg.lock().unwrap()[0].install_location = None;
    let p = platform(&reg);
    assert_eq!(p.detect_impl(&windows_only_app()).unwrap(), None);
    let calls = new_calls();
    let run = runner(&reg, &loc, "1.0.0", 0, true, &calls);
    assert_eq!(
        p.uninstall_impl(&windows_only_app(), &installation(&loc, "1.0.0"), &run),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn the_display_version_is_written_only_for_the_entry_of_the_same_folder() {
    let dir = Path::new(r"C:\Users\u\AppData\Local\Hedgerow");
    // The installer writes the folder in quotes; case and a closing separator do not matter.
    assert!(install_location_is(
        r#""C:\Users\u\AppData\Local\Hedgerow""#,
        dir
    ));
    assert!(install_location_is(
        r"c:\users\U\appdata\local\hedgerow\",
        dir
    ));
    assert!(!install_location_is(
        r#""C:\Users\u\Downloads\Hedgerow""#,
        dir
    ));
    assert!(!install_location_is("", dir));
    assert!(!install_location_is(r"C:\Users\u\AppData\Local", dir));
    assert!(set_display_version_at("a\\b", &ver("1.0.0"), dir).is_err());
    #[cfg(not(windows))]
    assert_eq!(
        set_display_version_at("Hedgerow", &ver("1.0.0"), dir),
        Err(PlatformError::NotSupported)
    );
}
