//! The launcher updating itself, driven through the commands and events of the backend against a
//! local HTTPS server. The program that is replaced is a file in a temporary folder; the system it
//! stands in for (Windows or macOS) is chosen by the test, like in the other backend tests.

mod support;

use std::io::{Cursor, Write};
use std::path::Path;
use std::time::Duration;

use hedgerow_backend::{
    acquire_instance_lock, acquire_instance_lock_waiting, classify_location, cleanup_old,
    launcher_update_key, launcher_update_key_from, windows_swap, Command, Event, InstallLocation,
    OpErrorKind, SelfUpdateState,
};
use hedgerow_catalog::TrustedKeys;
use semver::Version;
use serde_json::json;
use support::tls_server::Reply;
use support::*;

#[path = "support/self_world.rs"]
mod self_world;

use self_world::*;

// ---- the pure parts --------------------------------------------------------------------------

#[test]
fn translocated_bundle_cannot_self_update() {
    assert!(matches!(
        classify_location(Path::new(
            "/private/var/folders/x/AppTranslocation/ABC/d/Hedgerow.app/Contents/MacOS/hedgerow"
        )),
        InstallLocation::Translocated
    ));
}

#[test]
fn bundle_in_a_writable_folder_is_replaced_as_a_whole() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("Hedgerow.app/Contents/MacOS/hedgerow");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"x").unwrap();
    assert_eq!(
        classify_location(&exe),
        InstallLocation::Writable(dir.path().join("Hedgerow.app"))
    );
}

#[test]
fn exe_in_a_writable_folder_is_replaced_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("hedgerow.exe");
    std::fs::write(&exe, OLD).unwrap();
    assert_eq!(classify_location(&exe), InstallLocation::Writable(exe));
}

#[test]
fn a_folder_that_is_not_there_is_not_writable() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("gone/hedgerow.exe");
    assert!(matches!(
        classify_location(&exe),
        InstallLocation::ReadOnly(_)
    ));
    let bundle_exe = dir.path().join("gone/Hedgerow.app/Contents/MacOS/hedgerow");
    assert_eq!(
        classify_location(&bundle_exe),
        InstallLocation::ReadOnly(dir.path().join("gone/Hedgerow.app"))
    );
}

#[test]
fn windows_swap_replaces_exe_and_keeps_old() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    std::fs::write(&cur, OLD).unwrap();
    std::fs::write(&new, NEW).unwrap();
    windows_swap(&cur, &new).unwrap();
    assert_eq!(read(&cur), NEW);
    assert_eq!(read(&cur.with_extension("exe.old")), OLD);
    assert!(!new.exists());
}

#[test]
fn windows_swap_failure_keeps_old_exe() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let missing = dir.path().join("missing.exe");
    std::fs::write(&cur, OLD).unwrap();
    assert!(windows_swap(&cur, &missing).is_err());
    assert_eq!(read(&cur), OLD);
    assert!(!old_of(&cur).exists());
}

#[test]
fn windows_swap_refuses_a_new_program_that_is_not_a_plain_file() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let folder = dir.path().join("folder.exe");
    std::fs::write(&cur, OLD).unwrap();
    std::fs::create_dir(&folder).unwrap();
    assert!(windows_swap(&cur, &folder).is_err());
    assert_eq!(read(&cur), OLD);
}

#[test]
fn windows_swap_stops_before_changing_anything_when_the_old_file_is_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    std::fs::write(&cur, OLD).unwrap();
    std::fs::write(&new, NEW).unwrap();
    // Something at the name of the old file that can not be deleted as a file.
    std::fs::create_dir_all(old_of(&cur).join("inside")).unwrap();
    assert!(windows_swap(&cur, &new).is_err());
    assert_eq!(read(&cur), OLD);
    assert_eq!(read(&new), NEW);
}

#[test]
fn windows_swap_replaces_a_leftover_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    std::fs::write(&cur, OLD).unwrap();
    std::fs::write(&new, NEW).unwrap();
    std::fs::write(old_of(&cur), b"older still").unwrap();
    windows_swap(&cur, &new).unwrap();
    assert_eq!(read(&cur), NEW);
    assert_eq!(read(&old_of(&cur)), OLD);
}

#[test]
fn cleanup_removes_old_exe() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    std::fs::write(&cur, NEW).unwrap();
    std::fs::write(cur.with_extension("exe.old"), OLD).unwrap();
    cleanup_old(&cur);
    assert!(!cur.with_extension("exe.old").exists());
    assert_eq!(read(&cur), NEW);
}

#[test]
fn cleanup_removes_unfinished_update_folders_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    std::fs::write(&cur, NEW).unwrap();
    // What this code leaves: a staging folder and the file of a text that was being copied.
    std::fs::create_dir_all(dir.path().join(".hedgerow-update-aB3x9Z")).unwrap();
    std::fs::write(dir.path().join(".hedgerow-update-aB3x9Z/hedgerow.exe"), NEW).unwrap();
    std::fs::write(dir.path().join(".hedgerow-text-q1W2e3"), b"half").unwrap();
    // What belongs to somebody else, or only looks like it, stays: another program's folder with
    // the old prefix, names that are not of the form of this code, a file where a folder is
    // expected, and a folder where a file is expected.
    for folder in [
        ".update-foo",
        ".update-aB3x9Z",
        ".hedgerow-update-x",
        ".hedgerow-update-toolong1",
        ".hedgerow-update-ab_3xZ",
        ".hedgerow-text-q1W2e3-more",
        "keep",
    ] {
        std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        std::fs::write(dir.path().join(folder).join("inside"), b"x").unwrap();
    }
    std::fs::write(dir.path().join(".hedgerow-update-fi1e00"), b"x").unwrap();
    std::fs::create_dir_all(dir.path().join(".hedgerow-text-dir000")).unwrap();
    std::fs::write(dir.path().join("LICENSE"), LICENSE).unwrap();
    cleanup_old(&cur);
    assert_eq!(
        names(dir.path()),
        [
            ".hedgerow-text-dir000",
            ".hedgerow-text-q1W2e3-more",
            ".hedgerow-update-ab_3xZ",
            ".hedgerow-update-fi1e00",
            ".hedgerow-update-toolong1",
            ".hedgerow-update-x",
            ".update-aB3x9Z",
            ".update-foo",
            "LICENSE",
            "hedgerow.exe",
            "keep",
        ]
    );
    // Nothing to clean up is not an error.
    cleanup_old(&cur);
}

#[test]
fn the_program_updates_itself_only_in_a_release_build_of_a_release() {
    use semver::Version;
    assert!(!hedgerow_backend::self_update_enabled_for(
        true,
        &Version::new(1, 0, 0)
    ));
    assert!(!hedgerow_backend::self_update_enabled_for(
        false,
        &Version::new(0, 0, 0)
    ));
    assert!(hedgerow_backend::self_update_enabled_for(
        false,
        &Version::new(0, 1, 0)
    ));
    // The tests are a debug build: the program as it is made for them looks for nothing.
    let deps = hedgerow_backend::SelfUpdateDeps::production();
    assert!(deps.key.is_none());
    assert!(deps.schedule.is_none());
}

#[test]
fn placeholder_key_means_not_configured() {
    assert!(launcher_update_key_from("REPLACE_WITH_UPDATE_PUBLIC_KEY").is_none());
    assert!(launcher_update_key_from("  \n").is_none());
    assert!(launcher_update_key_from(&"A".repeat(5000)).is_none());
    assert_eq!(launcher_update_key_from(" abc \n"), Some("abc"));
}

#[test]
fn the_embedded_update_key_is_a_real_key() {
    // The release workflow refuses a placeholder; this keeps the file from being emptied or
    // broken by mistake.
    let key = launcher_update_key().expect("the key file holds a key");
    assert_eq!(TrustedKeys::from_pub_texts(&[key]).ids().len(), 1);
}

#[test]
fn the_new_program_can_wait_for_the_lock_of_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let first = acquire_instance_lock(&data).unwrap();
    // The lock is taken and stays taken: the wait ends with Busy.
    let started = std::time::Instant::now();
    let err = acquire_instance_lock_waiting(&data, Duration::from_millis(300)).unwrap_err();
    assert_eq!(err.kind, OpErrorKind::Busy);
    assert!(started.elapsed() >= Duration::from_millis(300));
    // The old program lets go while the new one waits.
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(first);
    });
    let second = acquire_instance_lock_waiting(&data, Duration::from_secs(20)).unwrap();
    releaser.join().unwrap();
    drop(second);
    // A free lock is taken at once.
    acquire_instance_lock_waiting(&data, Duration::from_secs(20)).unwrap();
}

// ---- the files of a release ------------------------------------------------------------------

#[test]
fn a_release_zip_is_unpacked_to_its_three_files() {
    let dir = tempfile::tempdir().unwrap();
    hedgerow_backend::extract_launcher_zip(&mut Cursor::new(release_zip(NEW)), dir.path()).unwrap();
    assert_eq!(read(&dir.path().join("hedgerow.exe")), NEW);
    assert_eq!(read(&dir.path().join("LICENSE")), LICENSE);
    assert_eq!(read(&dir.path().join("THIRD-PARTY-NOTICES")), NOTICES);
}

#[test]
fn a_zip_with_other_names_is_refused_and_leaves_nothing() {
    type Entries<'a> = Vec<(&'a str, &'a [u8])>;
    let cases: Vec<(&str, Entries)> = vec![
        (
            "a path that leads out",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("../evil.dll", b"x"),
            ],
        ),
        (
            "an absolute path",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("/etc/passwd", b"x"),
            ],
        ),
        (
            "a drive path",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("C:/evil.dll", b"x"),
            ],
        ),
        (
            "a backslash path",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("a\\evil.dll", b"x"),
            ],
        ),
        (
            "a file in a folder",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("bin/THIRD-PARTY-NOTICES", NOTICES),
            ],
        ),
        (
            "a stream name",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("hedgerow.exe:evil", b"x"),
            ],
        ),
        (
            "a name with a trailing dot",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("LICENSE.", LICENSE),
            ],
        ),
        (
            "a name in another case",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("third-party-notices", NOTICES),
            ],
        ),
        (
            "a folder entry",
            vec![("hedgerow.exe", NEW), ("LICENSE", LICENSE), ("dir/", b"")],
        ),
        (
            "a file missing",
            vec![("hedgerow.exe", NEW), ("LICENSE", LICENSE)],
        ),
        (
            "a fourth file",
            vec![
                ("hedgerow.exe", NEW),
                ("LICENSE", LICENSE),
                ("THIRD-PARTY-NOTICES", NOTICES),
                ("extra.dll", b"x"),
            ],
        ),
    ];
    for (what, entries) in cases {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest");
        std::fs::create_dir(&dest).unwrap();
        let err = hedgerow_backend::extract_launcher_zip(&mut Cursor::new(zip_of(&entries)), &dest)
            .expect_err(what);
        assert_eq!(err.kind, OpErrorKind::Other, "{what}: {err}");
        assert_eq!(names(&dest), Vec::<String>::new(), "{what} left files");
        assert_eq!(names(dir.path()), ["dest"], "{what} wrote outside");
    }
}

/// A zip whose three entries are stored under the names `names`, with the bytes of `patches`
/// (from, to; same length) put in place afterwards, in the local headers and in the directory.
fn patched_zip(names: [&str; 3], patches: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = zip_of(&[(names[0], NEW), (names[1], LICENSE), (names[2], NOTICES)]);
    for (from, to) in patches {
        assert_eq!(from.len(), to.len());
        let mut at = 0;
        while let Some(i) = bytes[at..]
            .windows(from.len())
            .position(|w| w == from.as_bytes())
        {
            bytes[at + i..at + i + from.len()].copy_from_slice(to.as_bytes());
            at += i + from.len();
        }
    }
    bytes
}

fn refused(bytes: Vec<u8>) -> OpErrorKind {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    std::fs::create_dir(&dest).unwrap();
    let err = hedgerow_backend::extract_launcher_zip(&mut Cursor::new(bytes), &dest)
        .expect_err("the zip is refused");
    assert_eq!(names(&dest), Vec::<String>::new(), "files were left");
    err.kind
}

#[test]
fn a_zip_with_a_file_twice_is_refused() {
    // The writer does not make two entries of one name, so one is renamed in the bytes.
    let twice = patched_zip(
        ["hedgerow.exe", "hedgerow.exa", "THIRD-PARTY-NOTICES"],
        &[("hedgerow.exa", "hedgerow.exe")],
    );
    assert_eq!(refused(twice), OpErrorKind::Other);
}

#[test]
fn a_zip_with_a_link_in_place_of_a_file_is_refused() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer
        .add_symlink("hedgerow.exe", "/etc/passwd", options)
        .unwrap();
    writer.start_file("LICENSE", options).unwrap();
    writer.write_all(LICENSE).unwrap();
    writer.start_file("THIRD-PARTY-NOTICES", options).unwrap();
    writer.write_all(NOTICES).unwrap();
    assert_eq!(
        refused(writer.finish().unwrap().into_inner()),
        OpErrorKind::Other
    );
}

#[test]
fn a_zip_with_a_file_over_its_limit_is_refused() {
    // The licence may be 4 MiB; this is one byte more (it compresses to almost nothing).
    let big = vec![b'x'; 4 * 1024 * 1024 + 1];
    let bytes = zip_of(&[
        ("hedgerow.exe", NEW),
        ("LICENSE", &big),
        ("THIRD-PARTY-NOTICES", NOTICES),
    ]);
    assert_eq!(refused(bytes), OpErrorKind::Other);
}

#[test]
fn a_zip_with_an_encrypted_file_is_refused() {
    // The first entry is marked as encrypted (bit 0 of the flags) in its local header and in the
    // directory.
    let mut bytes = release_zip(NEW);
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    bytes[6] |= 1;
    let central = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("a directory");
    bytes[central + 8] |= 1;
    assert_eq!(refused(bytes), OpErrorKind::Other);
}

#[test]
fn something_that_is_not_a_zip_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let err =
        hedgerow_backend::extract_launcher_zip(&mut Cursor::new(b"not a zip".to_vec()), dir.path())
            .unwrap_err();
    assert_eq!(err.kind, OpErrorKind::Other);
}

// ---- the whole thing -------------------------------------------------------------------------

#[tokio::test]
async fn a_newer_release_is_offered_with_its_notes() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    let states = w.check().await;
    assert_eq!(
        states,
        [
            SelfUpdateState::Checking,
            SelfUpdateState::Available {
                version: Version::new(1, 1, 0),
                notes: "- a better launcher".into()
            }
        ]
    );
    // Only the information is fetched; nothing is downloaded before the user says so.
    assert_eq!(w.hits(), (1, 0));
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn windows_update_is_verified_and_swapped_in() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    let states = w.install().await;
    assert_eq!(states.last(), Some(&SelfUpdateState::Ready), "{states:?}");
    // The states come in order: downloading, installing, ready.
    let downloading = states
        .iter()
        .position(|s| matches!(s, SelfUpdateState::Downloading { .. }))
        .expect("Downloading");
    let installing = states
        .iter()
        .position(|s| *s == SelfUpdateState::Installing)
        .expect("Installing");
    assert!(downloading < installing);
    assert!(states[..installing]
        .iter()
        .all(|s| matches!(s, SelfUpdateState::Downloading { .. })));

    assert_eq!(read(&w.exe), NEW);
    assert_eq!(read(&old_of(&w.exe)), OLD);
    let folder = w.exe.parent().unwrap();
    assert_eq!(read(&folder.join("LICENSE")), LICENSE);
    assert_eq!(read(&folder.join("THIRD-PARTY-NOTICES")), NOTICES);
    // No folder of the update and no download is left.
    assert_eq!(
        w.program_dir(),
        [
            "LICENSE",
            "THIRD-PARTY-NOTICES",
            "hedgerow.exe",
            "hedgerow.exe.old"
        ]
    );
    assert_eq!(names(&w.data().join("downloads")), Vec::<String>::new());
    assert_eq!(w.hits(), (2, 1));
}

#[tokio::test]
async fn macos_update_replaces_the_bundle() {
    let w = SelfWorld::start(SelfOptions::mac(), Some(Release::mac("1.1.0"))).await;
    let states = w.install().await;
    assert_eq!(states.last(), Some(&SelfUpdateState::Ready), "{states:?}");
    let bundle = w.dir.path().join("apps/Hedgerow.app");
    assert_eq!(
        read(&bundle.join("Contents/MacOS/hedgerow")),
        b"the new program"
    );
    assert!(read(&bundle.join("Contents/Info.plist"))
        .windows(5)
        .any(|w| w == b"1.1.0"));
    // Nothing of the old bundle or of the unpacking is left next to it.
    assert_eq!(names(&w.dir.path().join("apps")), ["Hedgerow.app"]);
    assert_eq!(names(&w.data().join("downloads")), Vec::<String>::new());
}

#[tokio::test]
async fn macos_update_to_a_bundle_with_another_id_is_refused() {
    let mut release = Release::mac("1.1.0");
    // A correctly signed app that is not the launcher.
    release.file = app_tar_gz_of("com.example.other", "1.1.0", b"other");
    let w = SelfWorld::start(SelfOptions::mac(), Some(release)).await;
    let states = w.install().await;
    assert_eq!(
        states.last(),
        Some(&SelfUpdateState::Failed(OpErrorKind::SignatureInvalid)),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn update_with_bad_signature_is_never_applied() {
    let mut release = Release::windows("1.1.0");
    // Signed by a key that is not the launcher's.
    release.key = stranger();
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    let states = w.install().await;
    assert_eq!(
        states.last(),
        Some(&SelfUpdateState::Failed(OpErrorKind::SignatureInvalid)),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
    assert_eq!(w.program_dir(), ["hedgerow.exe"]);
    assert_eq!(names(&w.data().join("downloads")), Vec::<String>::new());
}

#[tokio::test]
async fn a_signature_of_another_version_is_never_applied() {
    let mut release = Release::windows("1.1.0");
    // An old release, correctly signed, passed off as the newest.
    release.signed_version = "1.0.5";
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    let states = w.install().await;
    assert_eq!(
        states.last(),
        Some(&SelfUpdateState::Failed(OpErrorKind::VersionRejected)),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn a_file_that_was_changed_after_signing_is_never_applied() {
    let release = Release::windows("1.1.0");
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    // The signature stays, the file is another.
    w.routes
        .set(FILE_PATH, Reply::Ok(release_zip(b"MZ not what was signed")));
    let states = w.install().await;
    assert_eq!(
        states.last(),
        Some(&SelfUpdateState::Failed(OpErrorKind::SignatureInvalid)),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn zip_with_unexpected_file_is_rejected() {
    let mut release = Release::windows("1.1.0");
    // Signed correctly, and still not accepted: it carries a file a release does not have.
    release.file = zip_of(&[
        ("hedgerow.exe", NEW),
        ("LICENSE", LICENSE),
        ("THIRD-PARTY-NOTICES", NOTICES),
        ("../evil.dll", b"evil"),
    ]);
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    let states = w.install().await;
    assert!(
        matches!(states.last(), Some(SelfUpdateState::Failed(_))),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
    assert_eq!(w.program_dir(), ["hedgerow.exe"]);
    assert!(!w.dir.path().join("program/../evil.dll").exists());
    assert!(!w.dir.path().join("evil.dll").exists());
}

#[tokio::test]
async fn older_launcher_release_is_not_offered() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("0.9.0"))).await;
    assert_eq!(
        w.check().await,
        [SelfUpdateState::Checking, SelfUpdateState::UpToDate]
    );
    // The same release as the one that runs is not an update either.
    w.routes.set(
        LATEST_PATH,
        Reply::Ok(bytes_of(
            &Release::windows("1.0.0").latest(w.server.port, FILE_PATH),
        )),
    );
    assert_eq!(
        w.check().await,
        [SelfUpdateState::Checking, SelfUpdateState::UpToDate]
    );
    assert_eq!(read(&w.exe), OLD);
    assert_eq!(w.hits().1, 0);
}

#[tokio::test]
async fn installing_when_nothing_is_newer_changes_nothing() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("0.9.0"))).await;
    w.send(Command::InstallSelfUpdate);
    assert_eq!(w.answer_of_install().await, SelfUpdateState::UpToDate);
    assert_eq!(read(&w.exe), OLD);
    assert_eq!(w.hits().1, 0);
}

#[tokio::test]
async fn no_key_means_no_network() {
    let mut options = SelfOptions::windows();
    options.key = None;
    let w = SelfWorld::start(options, Some(Release::windows("1.1.0"))).await;
    assert_eq!(w.check().await, [SelfUpdateState::NotConfigured]);
    w.send(Command::InstallSelfUpdate);
    assert_eq!(
        w.answer_of_install().await,
        SelfUpdateState::Failed(OpErrorKind::NotAvailable)
    );
    assert_eq!(w.hits(), (0, 0));
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn translocated_bundle_is_told_before_anything_is_downloaded() {
    let mut options = SelfOptions::mac();
    options.exe_rel = "AppTranslocation/ABC/d/Hedgerow.app/Contents/MacOS/hedgerow";
    let w = SelfWorld::start(options, Some(Release::mac("1.1.0"))).await;
    w.send(Command::CheckSelfUpdate { manual: true });
    w.states_until(|s| matches!(s, SelfUpdateState::Available { .. }))
        .await;
    w.send(Command::InstallSelfUpdate);
    assert_eq!(
        w.answer_of_install().await,
        SelfUpdateState::Failed(OpErrorKind::NotWritable)
    );
    assert_eq!(w.hits().1, 0);
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn a_program_in_a_folder_that_is_not_there_is_told_not_writable() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    std::fs::remove_dir_all(w.exe.parent().unwrap()).unwrap();
    w.send(Command::InstallSelfUpdate);
    assert_eq!(
        w.answer_of_install().await,
        SelfUpdateState::Failed(OpErrorKind::NotWritable)
    );
    assert_eq!(w.hits().1, 0);
}

#[tokio::test]
async fn download_cut_midway_leaves_no_file() {
    let release = Release::windows("1.1.0");
    let file = release.file.clone();
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    w.routes.set(
        FILE_PATH,
        Reply::Cut {
            declared: 100_000,
            sent: vec![7u8; 1000],
        },
    );
    let states = w.install().await;
    assert!(
        matches!(states.last(), Some(SelfUpdateState::Failed(_))),
        "{states:?}"
    );
    assert_eq!(read(&w.exe), OLD);
    assert_eq!(w.program_dir(), ["hedgerow.exe"]);
    assert_eq!(names(&w.data().join("downloads")), Vec::<String>::new());
    // A new try works once the network is back.
    w.routes.set(FILE_PATH, Reply::Ok(file));
    w.send(Command::InstallSelfUpdate);
    let states = w
        .states_until(|s| matches!(s, SelfUpdateState::Ready | SelfUpdateState::Failed(_)))
        .await;
    assert_eq!(states.last(), Some(&SelfUpdateState::Ready), "{states:?}");
    assert_eq!(read(&w.exe), NEW);
}

#[tokio::test]
async fn a_user_check_says_what_went_wrong() {
    // No release is published yet (404).
    let w = SelfWorld::start(SelfOptions::windows(), None).await;
    assert_eq!(
        w.check().await,
        [
            SelfUpdateState::Checking,
            SelfUpdateState::Failed(OpErrorKind::NotAvailable)
        ]
    );
}

#[tokio::test]
async fn a_release_without_a_file_for_this_system_is_not_an_update() {
    // Only a Mac file is published; this is Windows.
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::mac("1.1.0"))).await;
    assert_eq!(
        w.check().await,
        [
            SelfUpdateState::Checking,
            SelfUpdateState::Failed(OpErrorKind::NotAvailable)
        ]
    );
}

#[tokio::test]
async fn a_signature_that_is_not_one_is_always_shown() {
    // Even for the check nobody asked for.
    let mut options = SelfOptions::windows();
    options.schedule = Some((Duration::from_millis(50), Duration::from_secs(3600)));
    let w = SelfWorld::start(options, Some(Release::windows("1.1.0"))).await;
    let mut latest = Release::windows("1.1.0").latest(w.server.port, FILE_PATH);
    latest["platforms"]["windows-x86_64"]["signature"] = json!("not a signature");
    w.routes.set(LATEST_PATH, Reply::Ok(bytes_of(&latest)));
    let states = w
        .states_until(|s| matches!(s, SelfUpdateState::Failed(_)))
        .await;
    assert_eq!(
        states,
        [SelfUpdateState::Failed(OpErrorKind::SignatureInvalid)]
    );
}

#[tokio::test]
async fn the_check_of_the_program_is_quiet_when_the_network_fails() {
    let mut options = SelfOptions::windows();
    options.schedule = Some((Duration::from_millis(50), Duration::from_secs(3600)));
    // Nothing is published: latest.json answers 404, which a person would be told about.
    let w = SelfWorld::start(options, None).await;
    let events = w.quiet_events(Duration::from_millis(1500)).await;
    assert!(w.hits().0 >= 1, "the check was made");
    assert_eq!(
        SelfWorld::self_events(&events),
        Vec::<SelfUpdateState>::new()
    );
}

#[tokio::test]
async fn the_check_of_the_program_offers_a_newer_release() {
    let mut options = SelfOptions::windows();
    options.schedule = Some((Duration::from_millis(50), Duration::from_secs(3600)));
    let w = SelfWorld::start(options, Some(Release::windows("1.1.0"))).await;
    // No "Checking" for a check nobody asked for: the first thing is the offer.
    let states = w.states_until(|_| true).await;
    assert_eq!(
        states,
        [SelfUpdateState::Available {
            version: Version::new(1, 1, 0),
            notes: "- a better launcher".into()
        }]
    );
}

#[tokio::test]
async fn relaunch_without_an_update_in_place_is_refused() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    w.send(Command::Relaunch);
    let states = w.states_until(|_| true).await;
    assert_eq!(states, [SelfUpdateState::Failed(OpErrorKind::NotAvailable)]);
}

#[tokio::test]
async fn a_second_install_after_ready_does_nothing() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    let states = w.install().await;
    assert_eq!(states.last(), Some(&SelfUpdateState::Ready));
    let before = w.hits();
    // The window may be showing the install as begun: it is told where things stand.
    w.send(Command::InstallSelfUpdate);
    // A check that the user asks for now tells where it stands too: ready, not "up to date".
    w.send(Command::CheckSelfUpdate { manual: true });
    let seen = std::cell::Cell::new(0);
    let states = w
        .states_until(|_| {
            seen.set(seen.get() + 1);
            seen.get() == 2
        })
        .await;
    assert_eq!(states, [SelfUpdateState::Ready, SelfUpdateState::Ready]);
    assert_eq!(w.hits(), before);
}

#[tokio::test]
async fn a_relaunch_refused_during_a_queue_preserves_the_ready_update() {
    use hedgerow_backend::{AppUpdate, QueueItemStatus};
    use std::sync::Arc;
    use tokio::sync::Notify;

    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    // Catalog and launcher update workers start independently. Observe catalog readiness
    // before install() consumes unrelated events.
    let ready = collect_until(&w.handle, |event| {
        matches!(event, Event::State(state) if state.catalog.is_some() && !state.apps.is_empty())
    }).await;
    assert!(matches!(ready.last(), Some(Event::State(state)) if state.catalog.is_some()));
    let states = w.install().await;
    assert_eq!(states.last(), Some(&SelfUpdateState::Ready));
    let before = w.hits();

    w.fake.set_installation(Some(nsis_user("1.2.2")));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    w.routes.set(
        "/dl/nimble-newt/setup.exe",
        Reply::Held {
            started: started.clone(),
            release: release.clone(),
            bytes: payload(),
        },
    );
    w.send(Command::StartUpdates(vec![AppUpdate {
        id: id("nimble-newt"),
        version: ver("1.2.3"),
    }]));
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    w.send(Command::Relaunch);
    w.send(Command::InstallSelfUpdate);
    for _ in 0..2 {
        let found = collect_until(&w.handle, |ev| {
            matches!(ev, Event::SelfUpdateRejected { .. })
        })
        .await;
        assert!(matches!(
            found.last(),
            Some(Event::SelfUpdateRejected {
                kind: OpErrorKind::Busy,
                state: SelfUpdateState::Ready,
            })
        ));
    }
    release.notify_one();
    let done = collect_until(
        &w.handle,
        |ev| matches!(ev, Event::UpdateQueue(queue) if !queue.active),
    )
    .await;
    assert!(
        matches!(done.last(), Some(Event::UpdateQueue(queue)) if queue.items[0].status == QueueItemStatus::Updated)
    );

    w.send(Command::CheckSelfUpdate { manual: true });
    w.send(Command::InstallSelfUpdate);
    assert_eq!(w.states_until(|_| true).await, [SelfUpdateState::Ready]);
    assert_eq!(w.states_until(|_| true).await, [SelfUpdateState::Ready]);
    assert_eq!(w.hits(), before);
}

#[tokio::test]
async fn nothing_of_self_update_comes_as_a_failure_about_the_catalog() {
    // The window shows `Event::Failed { id: None }` as a catalog error; the update never uses it.
    let mut release = Release::windows("1.1.0");
    release.key = stranger();
    let w = SelfWorld::start(SelfOptions::windows(), Some(release)).await;
    w.send(Command::CheckSelfUpdate { manual: true });
    w.states_until(|s| matches!(s, SelfUpdateState::Available { .. }))
        .await;
    w.send(Command::InstallSelfUpdate);
    let mut seen = vec![];
    loop {
        let event = next_event(&w.handle).await;
        let done = matches!(event, Event::SelfUpdate(SelfUpdateState::Failed(_)));
        seen.push(event);
        if done {
            break;
        }
    }
    seen.extend(w.quiet_events(Duration::from_millis(500)).await);
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::Failed { id: None, .. })),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_renamed_bundle_is_told_before_anything_is_downloaded() {
    let mut options = SelfOptions::mac();
    options.exe_rel = "apps/Hedgerow 2.app/Contents/MacOS/hedgerow";
    let w = SelfWorld::start(options, Some(Release::mac("1.1.0"))).await;
    w.send(Command::InstallSelfUpdate);
    assert_eq!(
        w.answer_of_install().await,
        SelfUpdateState::Failed(OpErrorKind::NotWritable)
    );
    assert_eq!(w.hits().1, 0);
    assert_eq!(read(&w.exe), OLD);
}

#[tokio::test]
async fn relaunch_twice_without_an_update_in_place_says_so_every_time() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    w.send(Command::Relaunch);
    let first = w.states_until(|_| true).await;
    assert_eq!(first, [SelfUpdateState::Failed(OpErrorKind::NotAvailable)]);
    // A command that can not be done is answered, not dropped.
    w.send(Command::Relaunch);
    let events = w.quiet_events(Duration::from_millis(500)).await;
    assert_eq!(
        SelfWorld::self_events(&events),
        [SelfUpdateState::Failed(OpErrorKind::NotAvailable)]
    );
}

#[tokio::test]
async fn commands_in_a_hurry_are_answered_one_by_one_in_the_order_they_came() {
    // A program that can not replace itself: the install and the restart are refused at once, which
    // is the case where a command used to be dropped when it came while another was ending.
    let mut options = SelfOptions::mac();
    options.exe_rel = "AppTranslocation/ABC/d/Hedgerow.app/Contents/MacOS/hedgerow";
    let w = SelfWorld::start(options, Some(Release::mac("1.1.0"))).await;
    const ROUNDS: usize = 300;
    for _ in 0..ROUNDS {
        w.send(Command::CheckSelfUpdate { manual: true });
        w.send(Command::InstallSelfUpdate);
        w.send(Command::Relaunch);
    }
    let seen = std::cell::Cell::new(0);
    let states = w
        .states_until(|_| {
            seen.set(seen.get() + 1);
            seen.get() == ROUNDS * 5
        })
        .await;
    for (round, answers) in states.chunks(5).enumerate() {
        assert_eq!(answers[0], SelfUpdateState::Checking, "round {round}");
        assert!(
            matches!(answers[1], SelfUpdateState::Available { .. }),
            "round {round}: {answers:?}"
        );
        // The install says that it has begun, and then how it ended.
        assert_eq!(
            answers[2],
            SelfUpdateState::Downloading {
                received: 0,
                total: None
            },
            "round {round}"
        );
        assert_eq!(
            answers[3],
            SelfUpdateState::Failed(OpErrorKind::NotWritable),
            "round {round}"
        );
        assert_eq!(
            answers[4],
            SelfUpdateState::Failed(OpErrorKind::NotAvailable),
            "round {round}"
        );
    }
    // Nothing more comes, and nothing was downloaded.
    let events = w.quiet_events(Duration::from_millis(300)).await;
    assert_eq!(
        SelfWorld::self_events(&events),
        Vec::<SelfUpdateState>::new()
    );
    assert_eq!(w.hits().1, 0);
}

#[tokio::test]
async fn an_install_that_comes_the_moment_the_offer_does_is_never_dropped() {
    // Each world is a fresh backend: the install is sent as soon as `Available` is seen, which is
    // when the check that found it has not ended yet.
    for round in 0..4 {
        let w = SelfWorld::start(SelfOptions::mac(), Some(Release::mac("1.1.0"))).await;
        let states = w.install().await;
        assert_eq!(
            states.last(),
            Some(&SelfUpdateState::Ready),
            "round {round}: {states:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_install_that_ends_in_the_state_it_was_in_is_still_answered() {
    let w = SelfWorld::start(SelfOptions::windows(), Some(Release::windows("1.1.0"))).await;
    std::fs::remove_dir_all(w.exe.parent().unwrap()).unwrap();
    for _ in 0..3 {
        w.send(Command::InstallSelfUpdate);
        assert_eq!(
            w.answer_of_install().await,
            SelfUpdateState::Failed(OpErrorKind::NotWritable)
        );
    }
}
