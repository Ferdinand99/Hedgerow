//! The logic of the macOS install. It does not need a Mac: it works on folders, so it is tested
//! on every system, and the parts that need a Mac (the Trash, `open`) are in `macos_real.rs`.

mod support;

use std::path::{Path, PathBuf};

use hedgerow_core::ArtifactKind;
use hedgerow_platform::macos::{
    choose_install_dir, find_bundle, install_bundle, read_bundle_info, replace_bundle_atomically,
    sweep_leftovers, MacPlatform, SweepReport,
};
use hedgerow_platform::{InstallKind, Installation, Managed, PlatformError};
use support::*;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// A folder inside `root` that does not exist.
fn missing(root: &Path) -> PathBuf {
    root.join("does-not-exist")
}

// ---- Info.plist ------------------------------------------------------------------------------

#[test]
fn reads_bundle_id_and_version() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.2.3");
    let info = read_bundle_info(&app).unwrap();
    assert_eq!(info.bundle_id, "com.ferdinand99.nimblenewt");
    assert_eq!(info.version, ver("1.2.3"));
}

#[test]
fn version_comes_from_the_short_version_and_may_be_short() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.2");
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.2.0"));
    let app = make_bundle(d.path(), "B.app", NN_ID, "3");
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("3.0.0"));
    let app = make_bundle(d.path(), "C.app", NN_ID, "0.5.0-rc.1");
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("0.5.0-rc.1"));
}

#[test]
fn version_falls_back_to_the_bundle_version() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "ignored");
    let text = info_plist(NN_ID, "ignored").replace(
        "<key>CFBundleShortVersionString</key><string>ignored</string>",
        "",
    );
    std::fs::write(
        app.join("Contents/Info.plist"),
        text.replace(">1<", ">4.5.6<"),
    )
    .unwrap();
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("4.5.6"));
}

#[test]
fn a_binary_plist_is_read_too() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    let mut dict = plist::Dictionary::new();
    dict.insert("CFBundleIdentifier".into(), NN_ID.into());
    dict.insert("CFBundleShortVersionString".into(), "7.8.9".into());
    plist::to_file_binary(
        app.join("Contents/Info.plist"),
        &plist::Value::Dictionary(dict),
    )
    .unwrap();
    let info = read_bundle_info(&app).unwrap();
    assert_eq!(info.bundle_id, NN_ID);
    assert_eq!(info.version, ver("7.8.9"));
}

#[test]
fn a_broken_or_missing_info_plist_is_an_error() {
    let d = tmp();
    assert!(read_bundle_info(&d.path().join("nothing.app")).is_err());
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    std::fs::write(app.join("Contents/Info.plist"), b"not a plist").unwrap();
    assert!(read_bundle_info(&app).is_err());
    // No identifier.
    std::fs::write(
        app.join("Contents/Info.plist"),
        info_plist(NN_ID, "1.0.0").replace("CFBundleIdentifier", "Other"),
    )
    .unwrap();
    assert!(read_bundle_info(&app).is_err());
    // A version that is not one.
    std::fs::write(
        app.join("Contents/Info.plist"),
        info_plist(NN_ID, "one point oh"),
    )
    .unwrap();
    assert!(read_bundle_info(&app).is_err());
}

#[test]
fn an_oversized_info_plist_is_refused() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    let mut big = info_plist(NN_ID, "1.0.0");
    big.push_str(&" ".repeat(2 << 20));
    std::fs::write(app.join("Contents/Info.plist"), big).unwrap();
    assert!(read_bundle_info(&app).is_err());
}

// ---- finding an installed app ----------------------------------------------------------------

#[test]
fn detect_prefers_system_dir_then_user_dir() {
    let d = tmp();
    let (sys, user) = (d.path().join("sys"), d.path().join("user"));
    make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    make_bundle(&user, NN_APP, NN_ID, "2.0.0");
    let (path, info) = find_bundle(&[sys.clone(), user.clone()], &nn_target()).unwrap();
    assert_eq!(path, sys.join(NN_APP));
    assert_eq!(info.version, ver("1.0.0"));
    // Without it in the first folder, the second is used.
    std::fs::remove_dir_all(sys.join(NN_APP)).unwrap();
    assert_eq!(
        find_bundle(&[sys, user.clone()], &nn_target()).unwrap().0,
        user.join(NN_APP)
    );
}

#[test]
fn detect_ignores_bundle_with_other_id() {
    let d = tmp();
    let (sys, user) = (d.path().join("sys"), d.path().join("user"));
    make_bundle(&sys, NN_APP, "com.someone.else", "9.9.9");
    assert!(find_bundle(std::slice::from_ref(&sys), &nn_target()).is_none());
    // The right one in the next folder is found.
    make_bundle(&user, NN_APP, NN_ID, "1.0.0");
    assert_eq!(
        find_bundle(&[sys, user.clone()], &nn_target()).unwrap().0,
        user.join(NN_APP)
    );
}

#[test]
fn detect_finds_nothing_in_empty_or_missing_folders() {
    let d = tmp();
    assert!(find_bundle(&[d.path().to_path_buf(), missing(d.path())], &nn_target()).is_none());
    // A plain file with the name of the app.
    std::fs::write(d.path().join(NN_APP), b"x").unwrap();
    assert!(find_bundle(&[d.path().to_path_buf()], &nn_target()).is_none());
}

// ---- where to install ------------------------------------------------------------------------

#[test]
fn install_dir_falls_back_to_user_dir() {
    let d = tmp();
    let user = d.path().join("user");
    // A system folder that is not there is not writable.
    assert_eq!(choose_install_dir(None, &missing(d.path()), &user), user);
}

#[test]
fn install_dir_uses_the_system_dir_when_it_is_writable() {
    let d = tmp();
    let user = d.path().join("user");
    assert_eq!(choose_install_dir(None, d.path(), &user), d.path());
}

#[test]
fn install_dir_keeps_existing_location() {
    let d = tmp();
    let (custom, sys, user) = (
        d.path().join("custom"),
        d.path().join("sys"),
        d.path().join("user"),
    );
    for dir in [&custom, &sys] {
        std::fs::create_dir_all(dir).unwrap();
    }
    assert_eq!(choose_install_dir(Some(&custom), &sys, &user), custom);
    // An existing place that can not be written to is left for the next best.
    assert_eq!(
        choose_install_dir(Some(&missing(d.path())), &sys, &user),
        sys
    );
    assert_eq!(
        choose_install_dir(Some(&missing(d.path())), &missing(d.path()), &user),
        user
    );
}

#[test]
fn choosing_a_folder_leaves_nothing_behind() {
    let d = tmp();
    let user = d.path().join("user");
    choose_install_dir(None, d.path(), &user);
    choose_install_dir(None, &missing(d.path()), &user);
    assert!(names(d.path()).is_empty());
}

// ---- replacing a bundle ----------------------------------------------------------------------

fn no_leftovers(dir: &Path, expected: &[&str]) {
    assert_eq!(
        names(dir),
        expected,
        "nothing but the apps is left in the folder"
    );
}

#[test]
fn replace_bundle_swaps_in_new_version() {
    let d = tmp();
    let target = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    let staged = make_bundle(&d.path().join("stage"), NN_APP, NN_ID, "2.0.0");
    replace_bundle_atomically(&staged, &target).unwrap();
    assert_eq!(read_bundle_info(&target).unwrap().version, ver("2.0.0"));
    assert!(!staged.exists());
    // The old bundle is gone too: only the new one and the (empty) staging folder are left.
    no_leftovers(d.path(), &[NN_APP, "stage"]);
}

#[test]
fn replace_bundle_makes_a_new_install() {
    let d = tmp();
    let target = d.path().join(NN_APP);
    let staged = make_bundle(&d.path().join("stage"), NN_APP, NN_ID, "2.0.0");
    replace_bundle_atomically(&staged, &target).unwrap();
    assert_eq!(read_bundle_info(&target).unwrap().version, ver("2.0.0"));
    no_leftovers(d.path(), &[NN_APP, "stage"]);
}

#[test]
fn replace_failure_restores_old_bundle() {
    let d = tmp();
    let target = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    // The new bundle is not there, so the second move fails after the first one.
    let staged = d.path().join("stage").join(NN_APP);
    let err = replace_bundle_atomically(&staged, &target).unwrap_err();
    assert!(matches!(err, PlatformError::Io(_)), "{err:?}");
    assert_eq!(read_bundle_info(&target).unwrap().version, ver("1.0.0"));
    no_leftovers(d.path(), &[NN_APP]);
}

#[cfg(unix)]
#[test]
fn replace_bundle_does_not_follow_a_link_at_the_target() {
    let d = tmp();
    // The place of the app is a link to a folder with things in it that must stay.
    let precious = d.path().join("precious");
    std::fs::create_dir_all(&precious).unwrap();
    std::fs::write(precious.join("keep.txt"), b"keep").unwrap();
    let target = d.path().join(NN_APP);
    std::os::unix::fs::symlink(&precious, &target).unwrap();
    let staged = make_bundle(&d.path().join("stage"), NN_APP, NN_ID, "2.0.0");
    replace_bundle_atomically(&staged, &target).unwrap();
    assert_eq!(std::fs::read(precious.join("keep.txt")).unwrap(), b"keep");
    assert!(!std::fs::symlink_metadata(&target)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(read_bundle_info(&target).unwrap().version, ver("2.0.0"));
    no_leftovers(d.path(), &[NN_APP, "precious", "stage"]);
}

// ---- unpacking and installing a verified archive ---------------------------------------------

fn dirs(d: &Path) -> (PathBuf, PathBuf) {
    let downloads = d.join("downloads");
    let apps = d.join("Applications");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::create_dir_all(&apps).unwrap();
    (downloads, apps)
}

#[test]
fn install_bundle_installs_a_new_app() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let info = install_bundle(artifact, &apps.join(NN_APP), NN_ID).unwrap();
    assert_eq!(info.bundle_id, NN_ID);
    assert_eq!(info.version, ver("2.0.0"));
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("2.0.0")
    );
    // No staging folder is left, and the download is left to the caller.
    no_leftovers(&apps, &[NN_APP]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(apps.join(NN_APP).join("Contents/MacOS/fake"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }
}

#[test]
fn install_bundle_updates_an_older_version() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    make_bundle(&apps, NN_APP, NN_ID, "1.0.0");
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    install_bundle(artifact, &apps.join(NN_APP), NN_ID).unwrap();
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("2.0.0")
    );
    no_leftovers(&apps, &[NN_APP]);
}

#[test]
fn identity_mismatch_aborts_and_cleans_staging() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    make_bundle(&apps, NN_APP, NN_ID, "1.0.0");
    // The archive holds another app than the catalog says.
    let artifact = verified_app(&dl, NN_APP, "com.someone.else", "2.0.0");
    let r = install_bundle(artifact, &apps.join(NN_APP), NN_ID);
    match r {
        Err(PlatformError::IdentityMismatch { expected, found }) => {
            assert_eq!(expected, NN_ID);
            assert_eq!(found, "com.someone.else");
        }
        other => panic!("{other:?}"),
    }
    // The old app is as it was, and no staging folder is left.
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("1.0.0")
    );
    no_leftovers(&apps, &[NN_APP]);
}

#[test]
fn a_version_other_than_the_signed_one_aborts() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    // Signed as 2.0.0, but the app inside says 1.0.0 (an old bundle passed off as the new one).
    let bytes = app_tar_gz(NN_APP, NN_ID, "1.0.0");
    let artifact = verified(&dl, "Nimble Newt.app.tar.gz", "2.0.0", &bytes);
    let r = install_bundle(artifact, &apps.join(NN_APP), NN_ID);
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
    no_leftovers(&apps, &[]);
}

#[test]
fn install_bundle_does_not_replace_another_app_of_the_same_name() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    make_bundle(&apps, NN_APP, "com.someone.else", "9.0.0");
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let r = install_bundle(artifact, &apps.join(NN_APP), NN_ID);
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().bundle_id,
        "com.someone.else"
    );
    no_leftovers(&apps, &[NN_APP]);
    // Nor something that is not an app at all.
    std::fs::remove_dir_all(apps.join(NN_APP)).unwrap();
    std::fs::write(apps.join(NN_APP), b"my notes").unwrap();
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert!(install_bundle(artifact, &apps.join(NN_APP), NN_ID).is_err());
    assert_eq!(std::fs::read(apps.join(NN_APP)).unwrap(), b"my notes");
}

#[test]
fn a_bad_archive_leaves_the_old_app_and_no_staging() {
    let d = tmp();
    let (dl, apps) = dirs(d.path());
    make_bundle(&apps, NN_APP, NN_ID, "1.0.0");
    // The bundle in the archive has another folder name than the place it is installed in.
    let artifact = verified_app(&dl, "Other.app", NN_ID, "2.0.0");
    let r = install_bundle(artifact, &apps.join(NN_APP), NN_ID);
    assert!(matches!(r, Err(PlatformError::Archive(_))), "{r:?}");
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("1.0.0")
    );
    no_leftovers(&apps, &[NN_APP]);

    // Garbage in a file that is correctly signed: signed does not mean it is an archive.
    let artifact = verified(&dl, "Nimble Newt.app.tar.gz", "2.0.0", b"not a gzip file");
    let r = install_bundle(artifact, &apps.join(NN_APP), NN_ID);
    assert!(matches!(r, Err(PlatformError::Archive(_))), "{r:?}");
    no_leftovers(&apps, &[NN_APP]);
}

#[test]
fn install_bundle_makes_the_folder_it_installs_in() {
    let d = tmp();
    let (dl, _) = dirs(d.path());
    let apps = d.path().join("home").join("Applications");
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    install_bundle(artifact, &apps.join(NN_APP), NN_ID).unwrap();
    assert!(apps.join(NN_APP).join("Contents/Info.plist").is_file());
}

// ---- the platform ----------------------------------------------------------------------------

fn platform(d: &Path) -> (MacPlatform, PathBuf, PathBuf) {
    let sys = d.join("sys");
    let user = d.join("user");
    std::fs::create_dir_all(&sys).unwrap();
    (
        MacPlatform {
            search_dirs: vec![sys.clone(), user.clone()],
        },
        sys,
        user,
    )
}

#[test]
fn detect_reports_a_launcher_managed_app() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    assert_eq!(p.detect_impl(&nn_app()).unwrap(), None);
    make_bundle(&sys, NN_APP, NN_ID, "1.2.3");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert_eq!(inst.kind, InstallKind::MacApp);
    assert_eq!(inst.managed, Managed::ByLauncher);
    assert_eq!(inst.version, Some(ver("1.2.3")));
    assert_eq!(inst.location, sys.join(NN_APP));
}

#[test]
fn an_app_store_app_is_not_managed_by_the_launcher() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert_eq!(inst.managed, Managed::ByStore);
    // So the launcher does not install over it.
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, Some(&inst)),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
}

#[test]
fn an_app_without_a_mac_build_is_not_supported() {
    let d = tmp();
    let (p, _, _) = platform(d.path());
    assert_eq!(
        p.detect_impl(&windows_only_app()),
        Err(PlatformError::NotSupported)
    );
}

#[test]
fn install_goes_to_the_system_folder_when_it_can() {
    let d = tmp();
    let (p, sys, user) = platform(d.path());
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let inst = p.install_impl(&nn_app(), artifact, None).unwrap();
    assert_eq!(inst.location, sys.join(NN_APP));
    assert_eq!(inst.version, Some(ver("2.0.0")));
    assert_eq!(inst.kind, InstallKind::MacApp);
    assert_eq!(inst.managed, Managed::ByLauncher);
    assert!(!user.exists());
    // And detect finds what was installed.
    assert_eq!(p.detect_impl(&nn_app()).unwrap(), Some(inst));
}

#[test]
fn install_falls_back_to_the_user_folder_and_makes_it() {
    let d = tmp();
    let (_, _, user) = platform(d.path());
    let p = MacPlatform {
        search_dirs: vec![missing(d.path()), user.clone()],
    };
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let inst = p.install_impl(&nn_app(), artifact, None).unwrap();
    assert_eq!(inst.location, user.join(NN_APP));
    assert!(user.join(NN_APP).join("Contents/Info.plist").is_file());
}

#[test]
fn install_goes_to_the_user_folder_when_the_system_folder_holds_another_app_of_that_name() {
    let d = tmp();
    let (p, sys, user) = platform(d.path());
    // Another program with the same name (another bundle id) is in the system folder.
    let other = make_bundle(&sys, NN_APP, "com.example.other", "9.9.9");
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let inst = p.install_impl(&nn_app(), artifact, None).unwrap();
    assert_eq!(inst.location, user.join(NN_APP));
    assert_eq!(
        read_bundle_info(&other).unwrap().bundle_id,
        "com.example.other"
    );
    assert_eq!(p.detect_impl(&nn_app()).unwrap(), Some(inst));
}

#[test]
fn install_is_refused_when_both_folders_hold_another_app_of_that_name() {
    let d = tmp();
    let (p, sys, user) = platform(d.path());
    make_bundle(&sys, NN_APP, "com.example.other", "9.9.9");
    make_bundle(&user, NN_APP, "com.example.other", "9.9.9");
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let r = p.install_impl(&nn_app(), artifact, None);
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
}

#[test]
fn install_updates_in_place_where_the_app_is() {
    let d = tmp();
    let (p, sys, user) = platform(d.path());
    make_bundle(&user, NN_APP, NN_ID, "1.0.0");
    let existing = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert_eq!(existing.location, user.join(NN_APP));
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let inst = p
        .install_impl(&nn_app(), artifact, Some(&existing))
        .unwrap();
    // It stays where it was, even though the system folder is writable.
    assert_eq!(inst.location, user.join(NN_APP));
    assert_eq!(inst.version, Some(ver("2.0.0")));
    assert!(names(&sys).is_empty());
    no_leftovers(&user, &[NN_APP]);
}

#[test]
fn install_over_an_app_in_a_folder_that_can_not_be_written_is_refused() {
    let d = tmp();
    let (_, sys, _) = platform(d.path());
    let p = MacPlatform {
        search_dirs: vec![missing(d.path()), sys.clone()],
    };
    let (dl, _) = dirs(d.path());
    // The folder of the installation is gone, as a stand-in for one that can not be written to:
    // the app is not installed a second time somewhere else.
    let existing = Installation {
        kind: InstallKind::MacApp,
        managed: Managed::ByLauncher,
        version: Some(ver("1.0.0")),
        location: missing(d.path()).join(NN_APP),
    };
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let r = p.install_impl(&nn_app(), artifact, Some(&existing));
    assert!(
        matches!(r, Err(PlatformError::PermissionDenied(_))),
        "{r:?}"
    );
    assert!(names(&sys).is_empty());
}

#[test]
fn install_takes_only_a_mac_app_archive() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let (dl, _) = dirs(d.path());
    let artifact = verified_as(
        &dl,
        "Nimble Newt_1.0.0_x64-setup.exe",
        "1.0.0",
        b"MZ",
        ArtifactKind::NsisSetup,
    );
    assert_eq!(
        p.install_impl(&nn_app(), artifact, None),
        Err(PlatformError::NotSupported)
    );
    assert!(names(&sys).is_empty());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&windows_only_app(), artifact, None),
        Err(PlatformError::NotSupported)
    );
}

#[test]
fn install_checks_the_identity_that_the_catalog_gives() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let (dl, _) = dirs(d.path());
    // The catalog says another bundle id than the archive has.
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let other = mac_app(NN_APP, "com.ferdinand99.other");
    let r = p.install_impl(&other, artifact, None);
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
    assert!(names(&sys).is_empty());
}

// ---- a running app ---------------------------------------------------------------------------

/// The running app of these tests: started, and killed when the guard is dropped.
#[cfg(unix)]
struct Running(std::process::Child);

#[cfg(unix)]
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The stand-in for the running app is this test program itself, copied to the place of the app's
/// executable and started so that it only waits (a system program such as `sleep` will not do:
/// on some systems it is one program that looks at its own name). The test does nothing in a
/// normal run.
#[cfg(unix)]
#[test]
fn stand_in_for_a_running_app() {
    if std::env::var_os("HEDGEROW_STAND_IN").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
}

#[cfg(unix)]
fn start_app(app: &Path) -> Running {
    let exe = app.join("Contents/MacOS/fake");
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
    let dir = app.join("Contents/MacOS");
    for _ in 0..200 {
        if !hedgerow_platform::running::processes_under(&dir).is_empty() {
            return running;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!(
        "the stand-in for the running app is not found under {}",
        dir.display()
    );
}

#[cfg(unix)]
#[test]
fn install_refused_while_the_app_runs() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let existing = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert!(!p.is_running_impl(&existing));
    let _running = start_app(&app);
    assert!(p.is_running_impl(&existing));
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, Some(&existing)),
        Err(PlatformError::AppRunning)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
    no_leftovers(&sys, &[NN_APP]);
}

// ---- removing --------------------------------------------------------------------------------

#[test]
fn uninstall_moves_only_the_bundle() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    // What the app keeps for the user, in the places an app keeps it.
    let library = d.path().join("Library/Application Support/Nimble Newt");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::write(library.join("notes.db"), b"mine").unwrap();
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    let mut removed = Vec::new();
    p.uninstall_impl(&nn_app(), &inst, |path| {
        removed.push(path.to_path_buf());
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(removed, std::slice::from_ref(&app));
    assert!(!app.exists());
    assert_eq!(std::fs::read(library.join("notes.db")).unwrap(), b"mine");
}

#[test]
fn uninstall_is_refused_for_apps_the_launcher_does_not_manage() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let mut inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    inst.managed = Managed::ByApp;
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    assert!(app.exists());
}

#[test]
fn uninstall_is_refused_for_another_app_in_the_place() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    // Changed after it was found: it is another app now.
    std::fs::write(
        app.join("Contents/Info.plist"),
        info_plist("com.someone.else", "1.0.0"),
    )
    .unwrap();
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert!(
        matches!(r, Err(PlatformError::IdentityMismatch { .. })),
        "{r:?}"
    );
    assert!(app.exists());
}

#[cfg(unix)]
#[test]
fn uninstall_is_refused_while_the_app_runs() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    let _running = start_app(&app);
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert_eq!(r, Err(PlatformError::AppRunning));
    assert!(app.exists());
}

#[test]
fn a_failing_removal_is_reported() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    let r = p.uninstall_impl(&nn_app(), &inst, |_| Err("the Trash is full".into()));
    assert_eq!(r, Err(PlatformError::Io("the Trash is full".into())));
}

// ---- what is on the disk, not what the caller says -------------------------------------------

#[test]
fn install_does_not_replace_an_undetected_store_copy() {
    // `existing: None`, as when the detect result was never asked for or is old.
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, None),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
    assert!(app.join("Contents/_MASReceipt").exists());
    no_leftovers(&sys, &[NN_APP]);
}

#[test]
fn install_over_a_bundle_that_gained_a_receipt_is_refused() {
    // Detected as the launcher's, then the store took over.
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let existing = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert_eq!(existing.managed, Managed::ByLauncher);
    std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, Some(&existing)),
        Err(PlatformError::NotManagedByLauncher)
    );
    // And the lower level refuses it as well.
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        install_bundle(artifact, &app, NN_ID).map(|_| ()),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
}

#[test]
fn install_without_existing_updates_the_copy_that_is_on_the_disk() {
    // The app is in the user's folder, the system folder is writable, and the caller did not
    // say where the app is: the update goes where the app is, no second copy is made.
    let d = tmp();
    let (p, sys, user) = platform(d.path());
    make_bundle(&user, NN_APP, NN_ID, "1.0.0");
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    let inst = p.install_impl(&nn_app(), artifact, None).unwrap();
    assert_eq!(inst.location, user.join(NN_APP));
    assert_eq!(
        read_bundle_info(&user.join(NN_APP)).unwrap().version,
        ver("2.0.0")
    );
    assert!(names(&sys).is_empty());
}

#[cfg(unix)]
#[test]
fn install_without_existing_is_refused_while_the_app_runs() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let _running = start_app(&app);
    let (dl, _) = dirs(d.path());
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, None),
        Err(PlatformError::AppRunning)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
}

#[test]
fn uninstall_outside_the_search_folders_is_refused() {
    // The same app under another name on the desktop is not the launcher's to remove.
    let d = tmp();
    let (p, _, _) = platform(d.path());
    let desktop = d.path().join("Desktop");
    let app = make_bundle(&desktop, "Renamed.app", NN_ID, "1.0.0");
    let inst = Installation {
        kind: InstallKind::MacApp,
        managed: Managed::ByLauncher,
        version: None,
        location: app.clone(),
    };
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    // Nor the same name in a folder that is not searched.
    let app = make_bundle(&desktop, NN_APP, NN_ID, "1.0.0");
    let inst = Installation {
        location: app.clone(),
        ..inst
    };
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    assert!(app.exists());
}

#[test]
fn uninstall_of_a_bundle_that_gained_a_receipt_is_refused() {
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let app = make_bundle(&sys, NN_APP, NN_ID, "1.0.0");
    let inst = p.detect_impl(&nn_app()).unwrap().unwrap();
    assert_eq!(inst.managed, Managed::ByLauncher);
    std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
    let r = p.uninstall_impl(&nn_app(), &inst, |_| panic!("must not remove"));
    assert_eq!(r, Err(PlatformError::NotManagedByLauncher));
    assert!(app.exists());
}

// ---- Info.plist that is not a plain file -----------------------------------------------------

#[cfg(unix)]
#[test]
fn info_plist_that_is_a_pipe_does_not_hang() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    let plist = app.join("Contents/Info.plist");
    std::fs::remove_file(&plist).unwrap();
    let ok = std::process::Command::new("mkfifo")
        .arg(&plist)
        .status()
        .unwrap()
        .success();
    assert!(ok, "mkfifo");
    // Opening a pipe for reading waits for a writer for ever: the test would not end.
    assert!(read_bundle_info(&app).is_err());
    assert!(find_bundle(&[d.path().to_path_buf()], &nn_target()).is_none());
}

#[cfg(unix)]
#[test]
fn info_plist_that_is_a_link_is_refused() {
    let d = tmp();
    let app = make_bundle(d.path(), NN_APP, NN_ID, "1.0.0");
    let real = d.path().join("elsewhere.plist");
    std::fs::write(&real, info_plist(NN_ID, "1.0.0")).unwrap();
    let plist = app.join("Contents/Info.plist");
    std::fs::remove_file(&plist).unwrap();
    std::os::unix::fs::symlink(&real, &plist).unwrap();
    assert!(read_bundle_info(&app).is_err());
}

#[test]
fn install_over_an_app_outside_the_search_folders_is_refused() {
    // The caller says the app is somewhere the launcher does not install: the same rule as for
    // uninstall.
    let d = tmp();
    let (p, sys, _) = platform(d.path());
    let (dl, _) = dirs(d.path());
    let desktop = d.path().join("Desktop");
    let app = make_bundle(&desktop, NN_APP, NN_ID, "1.0.0");
    let existing = Installation {
        kind: InstallKind::MacApp,
        managed: Managed::ByLauncher,
        version: Some(ver("1.0.0")),
        location: app.clone(),
    };
    let artifact = verified_app(&dl, NN_APP, NN_ID, "2.0.0");
    assert_eq!(
        p.install_impl(&nn_app(), artifact, Some(&existing)),
        Err(PlatformError::NotManagedByLauncher)
    );
    assert_eq!(read_bundle_info(&app).unwrap().version, ver("1.0.0"));
    assert!(names(&sys).is_empty());
}

// ---- leftovers of installs that did not finish -----------------------------------------------

const APPS: &[(&str, &str)] = &[(NN_APP, NN_ID)];

/// The name of a holder, as `replace_bundle_atomically` makes it.
fn holder_name(app: &str) -> String {
    format!(".{app}.old-Xy12Zz")
}

/// The name of a staging folder, as `install_bundle` makes it.
fn staging_name() -> String {
    format!(".hedgerow-staging-{NN_ID}-AbC123")
}

/// Everything in a folder, with the files in the folders, to see that nothing changed.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            out.push(p.strip_prefix(base).unwrap().display().to_string());
            if std::fs::symlink_metadata(&p).unwrap().is_dir() {
                walk(&p, base, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn sweep_removes_stale_staging_folders() {
    let d = tmp();
    let apps = d.path();
    make_bundle(apps, NN_APP, NN_ID, "1.0.0");
    // An unpacked app that never got to its place, and an empty one.
    make_bundle(&apps.join(staging_name()), NN_APP, NN_ID, "2.0.0");
    std::fs::create_dir_all(apps.join(format!(".hedgerow-staging-{NN_ID}-ZzZzZz"))).unwrap();
    let report = sweep_leftovers(apps, APPS);
    assert_eq!(
        report,
        SweepReport {
            staging_removed: 2,
            restored: vec![],
            old_removed: 0
        }
    );
    no_leftovers(apps, &[NN_APP]);
}

#[test]
fn sweep_leaves_staging_look_alikes_alone() {
    let d = tmp();
    let apps = d.path();
    // Another bundle id, a suffix of the wrong shape, other contents, a file, a user's folder.
    std::fs::create_dir_all(apps.join(".hedgerow-staging-com.other.app-AbC123")).unwrap();
    std::fs::create_dir_all(apps.join(format!(".hedgerow-staging-{NN_ID}-backup-1"))).unwrap();
    std::fs::create_dir_all(apps.join(format!(".hedgerow-staging-{NN_ID}-AbC12"))).unwrap();
    std::fs::create_dir_all(apps.join(".hedgerow-staging-")).unwrap();
    let mine = apps.join(format!(".hedgerow-staging-{NN_ID}-QqQqQq"));
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("notes.txt"), b"mine").unwrap();
    let other = apps.join(format!(".hedgerow-staging-{NN_ID}-RrRrRr"));
    std::fs::create_dir_all(other.join(NN_APP)).unwrap();
    std::fs::create_dir_all(other.join("Other.app")).unwrap();
    std::fs::write(
        apps.join(format!(".hedgerow-staging-{NN_ID}-FfFfFf")),
        b"file",
    )
    .unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
}

#[test]
fn sweep_puts_back_an_app_that_was_set_aside_when_the_install_was_cut_off() {
    let d = tmp();
    let apps = d.path();
    // The old app is only in the holder: the first move happened, the second did not.
    make_bundle(&apps.join(holder_name(NN_APP)), "bundle", NN_ID, "1.0.0");
    let report = sweep_leftovers(apps, APPS);
    assert_eq!(report.restored, [apps.join(NN_APP)]);
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("1.0.0")
    );
    no_leftovers(apps, &[NN_APP]);
}

#[test]
fn sweep_removes_the_old_app_of_an_update_that_finished() {
    let d = tmp();
    let apps = d.path();
    make_bundle(apps, NN_APP, NN_ID, "2.0.0");
    make_bundle(&apps.join(holder_name(NN_APP)), "bundle", NN_ID, "1.0.0");
    let report = sweep_leftovers(apps, APPS);
    assert_eq!(report.old_removed, 1);
    assert!(report.restored.is_empty());
    assert_eq!(
        read_bundle_info(&apps.join(NN_APP)).unwrap().version,
        ver("2.0.0")
    );
    no_leftovers(apps, &[NN_APP]);
}

#[test]
fn sweep_does_not_touch_a_users_folder_with_the_name_of_a_holder() {
    // s1: the app is there, and the user keeps a folder with a name like a holder.
    let d = tmp();
    let apps = d.path();
    make_bundle(apps, NN_APP, NN_ID, "1.0.0");
    let mine = apps.join(format!(".{NN_APP}.old-backup"));
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("notes.txt"), b"mine").unwrap();
    // The right shape of name, but with the user's files in it.
    let mine2 = apps.join(holder_name(NN_APP));
    std::fs::create_dir_all(&mine2).unwrap();
    std::fs::write(mine2.join("notes.txt"), b"mine").unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
}

#[test]
fn sweep_does_not_remove_an_empty_holder_or_move_a_thing_that_is_not_an_app() {
    // s2: the app is missing and the holder has no `bundle`. s3: `bundle` is not an app, and
    // there is another file next to it.
    let d = tmp();
    let apps = d.path();
    std::fs::create_dir_all(apps.join(holder_name(NN_APP))).unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);

    std::fs::remove_dir_all(apps.join(holder_name(NN_APP))).unwrap();
    let holder = apps.join(holder_name(NN_APP));
    std::fs::create_dir_all(holder.join("bundle")).unwrap();
    std::fs::write(holder.join("bundle").join("data.txt"), b"x").unwrap();
    std::fs::write(holder.join("other.txt"), b"x").unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
    assert!(!apps.join(NN_APP).exists());

    // A lone `bundle` that is not an app is not restored either.
    std::fs::remove_file(holder.join("other.txt")).unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
}

#[test]
fn sweep_leaves_a_holder_of_another_app_or_an_unknown_app_alone() {
    let d = tmp();
    let apps = d.path();
    // The app in the holder has another bundle id than the catalog says for that name.
    make_bundle(
        &apps.join(holder_name(NN_APP)),
        "bundle",
        "com.someone.else",
        "1.0.0",
    );
    // An app that is not in the catalog.
    make_bundle(
        &apps.join(holder_name("Foo.app")),
        "bundle",
        "com.foo",
        "1.0.0",
    );
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
}

#[test]
fn sweep_keeps_the_holder_when_the_app_in_place_is_not_the_same_app() {
    let d = tmp();
    let apps = d.path();
    make_bundle(apps, NN_APP, "com.someone.else", "9.0.0");
    make_bundle(&apps.join(holder_name(NN_APP)), "bundle", NN_ID, "1.0.0");
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
    // Nor a file of that name.
    std::fs::remove_dir_all(apps.join(NN_APP)).unwrap();
    std::fs::write(apps.join(NN_APP), b"x").unwrap();
    let before = tree(apps);
    assert_eq!(sweep_leftovers(apps, APPS), SweepReport::default());
    assert_eq!(tree(apps), before);
}

#[cfg(unix)]
#[test]
fn sweep_does_not_follow_links() {
    let d = tmp();
    let precious = d.path().join("precious");
    make_bundle(&precious, "bundle", NN_ID, "1.0.0");
    std::fs::write(precious.join("keep"), b"x").unwrap();
    let apps = d.path().join("apps");
    std::fs::create_dir_all(&apps).unwrap();
    std::os::unix::fs::symlink(&precious, apps.join(staging_name())).unwrap();
    std::os::unix::fs::symlink(&precious, apps.join(holder_name(NN_APP))).unwrap();
    // A real holder with a link as `bundle`.
    let holder = apps.join(".Other.app.old-AbC123");
    std::fs::create_dir_all(&holder).unwrap();
    std::os::unix::fs::symlink(precious.join("bundle"), holder.join("bundle")).unwrap();
    let before = tree(d.path());
    let report = sweep_leftovers(&apps, &[(NN_APP, NN_ID), ("Other.app", NN_ID)]);
    assert_eq!(report, SweepReport::default());
    assert_eq!(tree(d.path()), before);
}

#[test]
fn sweep_of_a_missing_folder_does_nothing() {
    let d = tmp();
    assert_eq!(
        sweep_leftovers(&missing(d.path()), APPS),
        SweepReport::default()
    );
}

#[test]
fn sweep_cleans_up_what_the_installer_really_leaves() {
    // A real cut-off, made by the installer's own pieces: the old app moved into its holder as
    // `replace_bundle_atomically` does, and the install stopped there.
    let d = tmp();
    let apps = d.path();
    let target = make_bundle(apps, NN_APP, NN_ID, "1.0.0");
    let holder = tempfile::Builder::new()
        .prefix(&format!(".{NN_APP}.old-"))
        .tempdir_in(apps)
        .unwrap()
        .keep();
    std::fs::rename(&target, holder.join("bundle")).unwrap();
    let staging = tempfile::Builder::new()
        .prefix(&format!(".hedgerow-staging-{NN_ID}-"))
        .tempdir_in(apps)
        .unwrap()
        .keep();
    make_bundle(&staging, NN_APP, NN_ID, "2.0.0");
    let report = sweep_leftovers(apps, APPS);
    assert_eq!(report.restored, std::slice::from_ref(&target));
    assert_eq!(report.staging_removed, 1);
    assert_eq!(read_bundle_info(&target).unwrap().version, ver("1.0.0"));
    no_leftovers(apps, &[NN_APP]);
}
