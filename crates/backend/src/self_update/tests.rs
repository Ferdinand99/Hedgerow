//! Tests of the parts that are not public: a swap whose second step fails.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

#[test]
fn a_swap_that_fails_in_its_second_step_puts_the_old_program_back() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    fs::write(&cur, b"old").unwrap();
    fs::write(&new, b"new").unwrap();
    let calls = AtomicUsize::new(0);
    // The first rename (current -> .old) works, the second (new -> current) does not, the third
    // (.old -> current) is the way back and works.
    let rename = |from: &Path, to: &Path| -> io::Result<()> {
        if calls.fetch_add(1, Ordering::SeqCst) == 1 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"));
        }
        fs::rename(from, to)
    };
    let err = swap_with(&cur, &new, &rename).unwrap_err();
    assert_eq!(err.kind, OpErrorKind::NotWritable, "{err}");
    assert_eq!(fs::read(&cur).unwrap(), b"old");
    assert_eq!(fs::read(&new).unwrap(), b"new");
    assert!(!old_path(&cur).exists());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn a_swap_that_can_not_go_back_says_where_the_old_program_is() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    fs::write(&cur, b"old").unwrap();
    fs::write(&new, b"new").unwrap();
    let calls = AtomicUsize::new(0);
    let rename = |from: &Path, to: &Path| -> io::Result<()> {
        if calls.fetch_add(1, Ordering::SeqCst) >= 1 {
            return Err(io::Error::other("refused"));
        }
        fs::rename(from, to)
    };
    let err = swap_with(&cur, &new, &rename).unwrap_err();
    assert!(err.detail.contains("hedgerow.exe.old"), "{err}");
    assert_eq!(fs::read(old_path(&cur)).unwrap(), b"old");
}

#[test]
fn a_swap_that_can_not_rename_the_running_program_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let cur = dir.path().join("hedgerow.exe");
    let new = dir.path().join("new.exe");
    fs::write(&cur, b"old").unwrap();
    fs::write(&new, b"new").unwrap();
    let rename = |_: &Path, _: &Path| -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"))
    };
    let err = swap_with(&cur, &new, &rename).unwrap_err();
    assert_eq!(err.kind, OpErrorKind::NotWritable);
    assert_eq!(fs::read(&cur).unwrap(), b"old");
    assert_eq!(fs::read(&new).unwrap(), b"new");
}

#[test]
fn the_bundle_is_found_from_the_program_inside_it() {
    let exe = Path::new("/Applications/Hedgerow.app/Contents/MacOS/hedgerow");
    assert_eq!(
        bundle_of(exe),
        Some(PathBuf::from("/Applications/Hedgerow.app"))
    );
    assert_eq!(
        bundle_of(Path::new("/Applications/Hedgerow.app/hedgerow")),
        None
    );
    assert_eq!(bundle_of(Path::new("/opt/Contents/MacOS/hedgerow")), None);
    assert_eq!(bundle_of(Path::new("C:/Hedgerow/hedgerow.exe")), None);
}

#[test]
fn the_text_of_an_old_file_name_is_the_program_name_and_old() {
    assert_eq!(
        old_path(Path::new("/x/hedgerow.exe")),
        PathBuf::from("/x/hedgerow.exe.old")
    );
    assert_eq!(
        old_path(Path::new("/x/hedgerow")),
        PathBuf::from("/x/hedgerow.old")
    );
}

#[test]
fn notes_are_cut_to_a_length_a_window_can_show() {
    assert_eq!(cut_notes("short"), "short");
    assert_eq!(
        cut_notes(&"x".repeat(MAX_NOTES_CHARS + 50)).chars().count(),
        MAX_NOTES_CHARS
    );
}
