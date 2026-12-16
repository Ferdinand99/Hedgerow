//! Unpacking an app bundle from a `.app.tar.gz`: what is accepted and, above all, what is not.
//!
//! The archives are made in the tests with `tar::Builder`. The hostile ones need names and link
//! targets that the builder refuses to write through its safe interface (`..`, absolute paths),
//! so the header bytes are filled in directly.

use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::write::GzEncoder;
use flate2::Compression;
use hedgerow_core::archive::{extract_app_bundle, ArchiveError, ExtractLimits};
use tar::{EntryType, Header};

const APP: &str = "Fake.app";

/// One entry of a test archive.
enum E {
    Dir(&'static str),
    File(&'static str, Vec<u8>, u32),
    Symlink(&'static str, &'static str),
    Hardlink(&'static str, &'static str),
    Fifo(&'static str),
    CharDevice(&'static str),
}

fn header(name: &str, kind: EntryType, size: u64, mode: u32, link: Option<&str>) -> Header {
    let mut h = Header::new_gnu();
    assert!(name.len() < 100);
    h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
    if let Some(link) = link {
        assert!(link.len() < 100);
        h.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
    }
    h.set_entry_type(kind);
    h.set_size(size);
    h.set_mode(mode);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(0);
    h.set_cksum();
    h
}

fn tar_gz(entries: &[E]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for e in entries {
        match e {
            E::Dir(n) => b
                .append(&header(n, EntryType::Directory, 0, 0o755, None), &[][..])
                .unwrap(),
            E::File(n, data, mode) => b
                .append(
                    &header(n, EntryType::Regular, data.len() as u64, *mode, None),
                    &data[..],
                )
                .unwrap(),
            E::Symlink(n, target) => b
                .append(
                    &header(n, EntryType::Symlink, 0, 0o755, Some(target)),
                    &[][..],
                )
                .unwrap(),
            E::Hardlink(n, target) => b
                .append(&header(n, EntryType::Link, 0, 0o644, Some(target)), &[][..])
                .unwrap(),
            E::Fifo(n) => b
                .append(&header(n, EntryType::Fifo, 0, 0o644, None), &[][..])
                .unwrap(),
            E::CharDevice(n) => b
                .append(&header(n, EntryType::Char, 0, 0o644, None), &[][..])
                .unwrap(),
        }
    }
    let tar = b.into_inner().unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn lim() -> ExtractLimits {
    ExtractLimits::default()
}

/// A normal small bundle.
fn normal() -> Vec<E> {
    vec![
        E::Dir("Fake.app/"),
        E::Dir("Fake.app/Contents/"),
        E::File("Fake.app/Contents/Info.plist", b"<plist/>".to_vec(), 0o644),
        E::Dir("Fake.app/Contents/MacOS/"),
        E::File(
            "Fake.app/Contents/MacOS/fake",
            b"#!/bin/sh\n".to_vec(),
            0o755,
        ),
    ]
}

struct Run {
    /// The folder that holds the staging folder, so that a write outside it can be seen.
    root: tempfile::TempDir,
    staging: PathBuf,
    result: Result<PathBuf, ArchiveError>,
}

impl Run {
    fn ok(&self) -> &Path {
        self.result.as_ref().expect("extraction works")
    }
    /// No file was made next to the staging folder (a traversal would have put one there).
    fn nothing_outside(&self) {
        let outside: Vec<_> = std::fs::read_dir(self.root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(outside, [std::ffi::OsString::from("stage")]);
    }
}

fn run_bytes(bytes: &[u8], limits: ExtractLimits) -> Run {
    let root = tempfile::tempdir().unwrap();
    let staging = root.path().join("stage");
    let result = extract_app_bundle(bytes, &staging, APP, limits);
    Run {
        root,
        staging,
        result,
    }
}

fn ex(entries: Vec<E>) -> Run {
    run_bytes(&tar_gz(&entries), lim())
}

/// A bundle with one more entry (hostile), after the normal ones.
fn with_entry(e: E) -> Vec<E> {
    let mut v = normal();
    v.push(e);
    v
}

// ---- what is accepted ----------------------------------------------------------------------

#[test]
fn extracts_a_normal_bundle() {
    let r = ex(normal());
    let p = r.ok();
    assert_eq!(p, r.staging.join(APP));
    assert!(p.join("Contents/Info.plist").exists());
    assert_eq!(
        std::fs::read(p.join("Contents/Info.plist")).unwrap(),
        b"<plist/>"
    );
    assert!(p.join("Contents/MacOS/fake").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(p.join("Contents/MacOS/fake"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "the program stays executable");
    }
    r.nothing_outside();
}

#[test]
fn parents_that_the_archive_does_not_list_are_made() {
    let r = ex(vec![E::File("Fake.app/a/b/c.txt", b"x".to_vec(), 0o644)]);
    assert!(r.ok().join("a/b/c.txt").is_file());
}

#[test]
fn dot_entries_and_double_slashes_are_harmless() {
    let r = ex(vec![
        E::Dir("./"),
        E::Dir("./Fake.app/"),
        E::File("./Fake.app//Contents/./x", b"x".to_vec(), 0o644),
    ]);
    assert!(r.ok().join("Contents/x").is_file());
}

#[cfg(unix)]
#[test]
fn internal_framework_symlink_is_kept() {
    let r = ex(vec![
        E::Dir("Fake.app/"),
        E::Dir("Fake.app/Contents/Frameworks/X.framework/Versions/A/"),
        E::File(
            "Fake.app/Contents/Frameworks/X.framework/Versions/A/X",
            b"bin".to_vec(),
            0o755,
        ),
        E::Symlink(
            "Fake.app/Contents/Frameworks/X.framework/Versions/Current",
            "A",
        ),
        E::Symlink(
            "Fake.app/Contents/Frameworks/X.framework/X",
            "Versions/Current/X",
        ),
        // Up and down again inside the bundle, with the `..` first.
        E::Symlink("Fake.app/Contents/Frameworks/Y", "../Resources"),
        // The bundle itself is inside the bundle.
        E::Symlink("Fake.app/Contents/Frameworks/Root", "../.."),
    ]);
    let p = r.ok();
    let fw = p.join("Contents/Frameworks/X.framework");
    assert_eq!(
        std::fs::read_link(fw.join("Versions/Current")).unwrap(),
        Path::new("A")
    );
    assert_eq!(std::fs::read(fw.join("X")).unwrap(), b"bin");
    assert_eq!(
        std::fs::read_link(p.join("Contents/Frameworks/Y")).unwrap(),
        Path::new("../Resources")
    );
    assert_eq!(
        std::fs::read_link(p.join("Contents/Frameworks/Root")).unwrap(),
        Path::new("../..")
    );
}

// ---- paths ---------------------------------------------------------------------------------

#[test]
fn parent_traversal_is_rejected() {
    for name in [
        "Fake.app/../../evil",
        "Fake.app/Contents/../../../evil",
        "../evil",
        "Fake.app/..",
        "Fake.app/Contents/../x",
    ] {
        let r = ex(vec![E::File(name, b"x".to_vec(), 0o644)]);
        assert!(
            matches!(r.result, Err(ArchiveError::ParentTraversal(_))),
            "{name}: {:?}",
            r.result
        );
        r.nothing_outside();
    }
}

#[test]
fn absolute_path_is_rejected() {
    for name in ["/tmp/evil", "/Fake.app/x", "C:/evil", "c:\\evil", "\\evil"] {
        let r = ex(vec![E::File(name, b"x".to_vec(), 0o644)]);
        assert!(
            matches!(r.result, Err(ArchiveError::AbsolutePath(_))),
            "{name}: {:?}",
            r.result
        );
        r.nothing_outside();
    }
}

#[test]
fn backslashes_are_rejected() {
    let r = ex(vec![E::File("Fake.app\\x", b"x".to_vec(), 0o644)]);
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
}

#[test]
fn entry_outside_bundle_is_rejected() {
    for name in ["Other.app/x", "Fake.appx/y", "fake.app/y", "x", "Fake.app2"] {
        let r = ex(with_entry(E::File(name, b"x".to_vec(), 0o644)));
        assert!(
            matches!(r.result, Err(ArchiveError::OutsideBundle(_))),
            "{name}: {:?}",
            r.result
        );
        // What was made before the bad entry is removed again.
        assert!(!r.staging.join(APP).exists(), "{name}");
    }
}

// ---- links and special files ---------------------------------------------------------------

#[test]
fn escaping_symlink_is_rejected() {
    for target in [
        "../../../etc",
        "../..",
        "../../x",
        "..",
        "../../Fake.app/Contents",
    ] {
        // The link is in Fake.app/Contents/, one folder below the root of the bundle (so `..`
        // is the root and the second `..` is outside).
        let r = ex(with_entry(E::Symlink("Fake.app/Contents/x", target)));
        let escapes = target != "..";
        assert_eq!(
            matches!(r.result, Err(ArchiveError::SymlinkEscape(_))),
            escapes,
            "{target}: {:?}",
            r.result
        );
    }
}

#[test]
fn absolute_symlink_is_rejected() {
    for target in ["/etc/passwd", "/", "/Applications", "\\evil", "C:/x"] {
        let r = ex(with_entry(E::Symlink("Fake.app/x", target)));
        assert!(
            matches!(r.result, Err(ArchiveError::SymlinkEscape(_))),
            "{target}: {:?}",
            r.result
        );
    }
}

#[test]
fn symlink_that_goes_up_after_going_down_is_rejected() {
    // `a/../..` looks like it stays inside when it is read from left to right, but if `a` is
    // itself a link, the second `..` is taken from wherever `a` leads. Only `..` first is kept.
    for target in ["Contents/../..", "a/../../b", "./a/../x", "x/.."] {
        let r = ex(with_entry(E::Symlink("Fake.app/Contents/l", target)));
        assert!(
            matches!(r.result, Err(ArchiveError::SymlinkEscape(_))),
            "{target}: {:?}",
            r.result
        );
    }
}

#[test]
fn empty_symlink_target_is_rejected() {
    let r = ex(with_entry(E::Symlink("Fake.app/l", "")));
    assert!(matches!(r.result, Err(ArchiveError::SymlinkEscape(_))));
}

#[cfg(unix)]
#[test]
fn nothing_is_written_through_a_symlink() {
    // A link to a folder inside the bundle, then a file "inside" the link: the file would land
    // where the link points, so it is refused, as is anything below a link.
    let r = ex(vec![
        E::Dir("Fake.app/"),
        E::Dir("Fake.app/Contents/"),
        E::Symlink("Fake.app/link", "Contents"),
        E::File("Fake.app/link/evil", b"x".to_vec(), 0o644),
    ]);
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
    r.nothing_outside();
    let r = ex(vec![
        E::Dir("Fake.app/"),
        E::Symlink("Fake.app/link", "."),
        E::Dir("Fake.app/link/sub/"),
    ]);
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
}

#[cfg(unix)]
#[test]
fn a_symlink_may_not_replace_a_file_or_folder_of_the_same_name() {
    let r = ex(vec![
        E::Dir("Fake.app/"),
        E::Dir("Fake.app/Contents/"),
        E::Symlink("Fake.app/Contents", "."),
    ]);
    assert!(r.result.is_err());
    let r = ex(vec![
        E::File("Fake.app/f", b"x".to_vec(), 0o644),
        E::File("Fake.app/f", b"y".to_vec(), 0o644),
    ]);
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
}

#[test]
fn the_bundle_itself_can_not_be_a_link_or_a_file() {
    #[cfg(unix)]
    {
        let r = ex(vec![E::Symlink("Fake.app", ".")]);
        assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
    }
    let r = ex(vec![E::File("Fake.app", b"x".to_vec(), 0o644)]);
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
}

#[test]
fn hardlink_is_rejected() {
    let r = ex(with_entry(E::Hardlink(
        "Fake.app/Contents/copy",
        "Fake.app/Contents/Info.plist",
    )));
    assert!(matches!(r.result, Err(ArchiveError::HardLinkNotAllowed(_))));
    let r = ex(with_entry(E::Hardlink(
        "Fake.app/Contents/copy",
        "/etc/passwd",
    )));
    assert!(matches!(r.result, Err(ArchiveError::HardLinkNotAllowed(_))));
}

#[test]
fn devices_and_fifos_are_rejected() {
    let r = ex(with_entry(E::Fifo("Fake.app/pipe")));
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
    let r = ex(with_entry(E::CharDevice("Fake.app/dev")));
    assert!(matches!(r.result, Err(ArchiveError::UnsupportedEntry(_))));
}

// ---- modes ---------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn setuid_bit_is_stripped() {
    use std::os::unix::fs::PermissionsExt;
    let mut entries = normal();
    entries.push(E::File(
        "Fake.app/Contents/MacOS/suid",
        b"x".to_vec(),
        0o4755,
    ));
    entries.push(E::File(
        "Fake.app/Contents/MacOS/sgid",
        b"x".to_vec(),
        0o2755,
    ));
    entries.push(E::File(
        "Fake.app/Contents/MacOS/sticky",
        b"x".to_vec(),
        0o1755,
    ));
    entries.push(E::File(
        "Fake.app/Contents/MacOS/wide",
        b"x".to_vec(),
        0o7777,
    ));
    entries.push(E::Dir("Fake.app/Contents/Dir/"));
    let r = ex(entries);
    let p = r.ok();
    for name in ["suid", "sgid", "sticky", "wide", "fake"] {
        let mode = std::fs::metadata(p.join("Contents/MacOS").join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7000, 0, "{name}: {mode:o}");
        assert_eq!(mode & 0o022, 0, "{name}: no write for group and others");
        assert_eq!(mode & 0o111, 0o111, "{name}: stays executable");
    }
    let dir = std::fs::metadata(p.join("Contents/Dir"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(dir & 0o7000, 0);
}

#[cfg(unix)]
#[test]
fn folders_stay_usable_for_their_owner_whatever_the_archive_says() {
    use std::os::unix::fs::PermissionsExt;
    // A read-only folder with files in it must not stop the extraction, nor the removal later.
    let mut b = tar::Builder::new(Vec::new());
    b.append(
        &header("Fake.app/", EntryType::Directory, 0, 0o555, None),
        &[][..],
    )
    .unwrap();
    b.append(
        &header("Fake.app/f", EntryType::Regular, 1, 0o444, None),
        &b"x"[..],
    )
    .unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&b.into_inner().unwrap()).unwrap();
    let r = run_bytes(&gz.finish().unwrap(), lim());
    let p = r.ok();
    let mode = std::fs::metadata(p).unwrap().permissions().mode();
    assert_eq!(mode & 0o700, 0o700);
    assert!(p.join("f").is_file());
}

// ---- limits (zip and tar bombs) ------------------------------------------------------------

#[test]
fn size_and_entry_limits_hold() {
    let big = tar_gz(&[E::File("Fake.app/big", vec![0u8; 4096], 0o644)]);
    let small_limit = ExtractLimits {
        max_total_bytes: 1024,
        max_entries: 100,
    };
    let r = run_bytes(&big, small_limit);
    assert!(
        matches!(r.result, Err(ArchiveError::TooLarge)),
        "{:?}",
        r.result
    );
    assert!(!r.staging.join(APP).exists());

    let many: Vec<E> = std::iter::once(E::Dir("Fake.app/"))
        .chain((0..20).map(|_| E::Dir("Fake.app/d/")))
        .collect();
    let r = run_bytes(
        &tar_gz(&many),
        ExtractLimits {
            max_total_bytes: 1 << 20,
            max_entries: 10,
        },
    );
    assert!(
        matches!(r.result, Err(ArchiveError::TooManyEntries)),
        "{:?}",
        r.result
    );
}

#[test]
fn the_limits_are_inclusive() {
    // Exactly the allowed bytes and the allowed number of entries is fine.
    let entries = vec![
        E::Dir("Fake.app/"),
        E::File("Fake.app/a", vec![1u8; 100], 0o644),
        E::File("Fake.app/b", vec![1u8; 100], 0o644),
    ];
    let r = run_bytes(
        &tar_gz(&entries),
        ExtractLimits {
            max_total_bytes: 200,
            max_entries: 3,
        },
    );
    r.ok();
    let r = run_bytes(
        &tar_gz(&entries),
        ExtractLimits {
            max_total_bytes: 199,
            max_entries: 3,
        },
    );
    assert!(matches!(r.result, Err(ArchiveError::TooLarge)));
    let r = run_bytes(
        &tar_gz(&entries),
        ExtractLimits {
            max_total_bytes: 200,
            max_entries: 2,
        },
    );
    assert!(matches!(r.result, Err(ArchiveError::TooManyEntries)));
}

#[test]
fn the_default_limits_are_the_planned_ones() {
    let l = ExtractLimits::default();
    assert_eq!(l.max_total_bytes, 2 << 30);
    assert_eq!(l.max_entries, 50_000);
}

#[test]
fn a_compressed_bomb_is_refused_without_being_written() {
    // 64 MiB of zeros compress to a few tens of kilobytes. The header says how big the entry is,
    // so it is refused before a byte of it is unpacked.
    let bomb = tar_gz(&[E::File("Fake.app/zeros", vec![0u8; 64 << 20], 0o644)]);
    assert!(
        bomb.len() < 1 << 20,
        "the test archive is small: {}",
        bomb.len()
    );
    let r = run_bytes(
        &bomb,
        ExtractLimits {
            max_total_bytes: 1 << 20,
            max_entries: 100,
        },
    );
    assert!(
        matches!(r.result, Err(ArchiveError::TooLarge)),
        "{:?}",
        r.result
    );
    assert!(!r.staging.join(APP).exists());
}

#[test]
fn a_stream_that_is_longer_than_its_entries_is_cut_off() {
    // Not everything in a tar is an entry that is counted: an extended header (pax) comes before
    // the entry it belongs to and can be as long as it likes. One of 8 MiB, far above what the
    // limits allow for, is where the unpacked stream is cut off, and that is TooLarge (not a
    // hang, and not 8 MiB in memory for ever).
    let mut b = tar::Builder::new(Vec::new());
    b.append(
        &header("PaxHeader", EntryType::XHeader, 8 << 20, 0o644, None),
        &vec![b'a'; 8 << 20][..],
    )
    .unwrap();
    b.append(
        &header("Fake.app/", EntryType::Directory, 0, 0o755, None),
        &[][..],
    )
    .unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&b.into_inner().unwrap()).unwrap();
    let r = run_bytes(
        &gz.finish().unwrap(),
        ExtractLimits {
            max_total_bytes: 1024,
            max_entries: 10,
        },
    );
    assert!(
        matches!(r.result, Err(ArchiveError::TooLarge)),
        "{:?}",
        r.result
    );
    assert!(!r.staging.join(APP).exists());
}

// ---- other input ---------------------------------------------------------------------------

#[test]
fn an_archive_without_the_bundle_is_refused() {
    let r = ex(vec![]);
    assert!(
        matches!(r.result, Err(ArchiveError::NoBundle)),
        "{:?}",
        r.result
    );
    let r = ex(vec![E::Dir("./")]);
    assert!(
        matches!(r.result, Err(ArchiveError::NoBundle)),
        "{:?}",
        r.result
    );
}

#[test]
fn something_that_is_not_gzip_is_an_io_error() {
    let r = run_bytes(b"this is not a gzip file at all", lim());
    assert!(
        matches!(r.result, Err(ArchiveError::Io(_))),
        "{:?}",
        r.result
    );
    let r = run_bytes(b"", lim());
    assert!(r.result.is_err());
}

#[test]
fn a_cut_archive_is_an_error_and_leaves_nothing() {
    let mut bytes = tar_gz(&[E::File("Fake.app/a", vec![7u8; 100_000], 0o644)]);
    bytes.truncate(bytes.len() / 2);
    let r = run_bytes(&bytes, lim());
    assert!(r.result.is_err());
    assert!(!r.staging.join(APP).exists());
}

#[test]
fn the_staging_folder_must_be_a_fresh_real_folder() {
    let bytes = tar_gz(&normal());
    let root = tempfile::tempdir().unwrap();
    // A bundle of that name is already there: nothing is written into it.
    let staging = root.path().join("stage");
    std::fs::create_dir_all(staging.join(APP)).unwrap();
    std::fs::write(staging.join(APP).join("keep"), b"old").unwrap();
    assert!(matches!(
        extract_app_bundle(&bytes[..], &staging, APP, lim()),
        Err(ArchiveError::Io(_))
    ));
    assert_eq!(
        std::fs::read(staging.join(APP).join("keep")).unwrap(),
        b"old"
    );
    // A file where the folder should be.
    let file = root.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(matches!(
        extract_app_bundle(&bytes[..], &file, APP, lim()),
        Err(ArchiveError::Io(_))
    ));
    // A link to a folder is not followed.
    #[cfg(unix)]
    {
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(matches!(
            extract_app_bundle(&bytes[..], &link, APP, lim()),
            Err(ArchiveError::Io(_))
        ));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}

#[test]
fn the_name_of_the_bundle_must_be_a_plain_name() {
    let bytes = tar_gz(&normal());
    let root = tempfile::tempdir().unwrap();
    for name in ["", ".", "..", "a/b", "../Fake.app", "/Fake.app", "a\\b"] {
        let r = extract_app_bundle(&bytes[..], &root.path().join("stage"), name, lim());
        assert!(matches!(r, Err(ArchiveError::Io(_))), "{name:?}: {r:?}");
    }
}

// ---- refusals that come from the tar library --------------------------------------------------
//
// These archives are refused by the library before our own checks see the entry, so the error is
// `Io` and not the variant one would expect. What matters, and what these tests hold on to, is
// that they are refused and nothing is left, so that a change in the library can not turn one of
// them into an accepted archive without a test failing.

fn gz_of(b: tar::Builder<Vec<u8>>) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&b.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

fn only_bundle_dir(b: &mut tar::Builder<Vec<u8>>) {
    b.append(
        &header("Fake.app/", EntryType::Directory, 0, 0o755, None),
        &[][..],
    )
    .unwrap();
}

#[test]
fn a_sparse_file_is_refused() {
    let mut b = tar::Builder::new(Vec::new());
    only_bundle_dir(&mut b);
    b.append(
        &header("Fake.app/sparse", EntryType::GNUSparse, 10, 0o644, None),
        &[0u8; 10][..],
    )
    .unwrap();
    let r = run_bytes(&gz_of(b), lim());
    assert!(r.result.is_err(), "{:?}", r.result);
    assert!(!r.staging.join(APP).exists());
}

#[test]
fn a_size_that_overflows_is_refused() {
    // A size in the base-256 form of GNU tar that does not fit in 64 bits.
    let mut h = header("Fake.app/big", EntryType::Regular, 0, 0o644, None);
    {
        let size = &mut h.as_old_mut().size;
        size.fill(0xff);
        size[0] = 0x80;
    }
    h.set_cksum();
    let mut b = tar::Builder::new(Vec::new());
    only_bundle_dir(&mut b);
    b.append(&h, &[][..]).unwrap();
    let r = run_bytes(&gz_of(b), lim());
    assert!(r.result.is_err(), "{:?}", r.result);
    assert!(!r.staging.join(APP).exists());
}

#[test]
fn two_extended_headers_in_a_row_are_refused() {
    let mut b = tar::Builder::new(Vec::new());
    for _ in 0..2 {
        let record = b"20 path=Fake.app/x\n";
        b.append(
            &header(
                "PaxHeader",
                EntryType::XHeader,
                record.len() as u64,
                0o644,
                None,
            ),
            &record[..],
        )
        .unwrap();
    }
    b.append(
        &header("Fake.app/x", EntryType::Regular, 1, 0o644, None),
        &b"x"[..],
    )
    .unwrap();
    let r = run_bytes(&gz_of(b), lim());
    assert!(r.result.is_err(), "{:?}", r.result);
    assert!(!r.staging.join(APP).exists());
}

#[test]
fn estimates_expanded_space_without_using_the_compressed_length() {
    let contents = vec![0u8; 1024 * 1024];
    let archive = tar_gz(&[
        E::Dir("Fake.app/"),
        E::File("Fake.app/file", contents.clone(), 0o644),
    ]);
    assert!(archive.len() < contents.len());
    assert!(
        hedgerow_core::app_bundle_space(archive.as_slice(), ExtractLimits::default()).unwrap()
            > contents.len() as u64
    );
    assert_eq!(
        hedgerow_core::app_bundle_space(
            archive.as_slice(),
            ExtractLimits {
                max_total_bytes: 1024,
                max_entries: 2
            }
        ),
        Err(ArchiveError::TooLarge)
    );
}
