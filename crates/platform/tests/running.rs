//! Which programs run from inside a folder (is the app open?).

use hedgerow_platform::running::processes_under;

#[test]
fn this_test_program_is_found_under_its_own_folder() {
    let exe = std::env::current_exe().unwrap();
    let pids = processes_under(exe.parent().unwrap());
    assert!(
        pids.contains(&std::process::id()),
        "{pids:?} should hold {}",
        std::process::id()
    );
}

#[test]
fn nothing_is_found_under_a_folder_nothing_runs_from() {
    let d = tempfile::tempdir().unwrap();
    assert!(processes_under(d.path()).is_empty());
    assert!(processes_under(&d.path().join("not-there")).is_empty());
}

#[test]
fn a_folder_with_a_longer_name_does_not_match() {
    // `.../deps` is a prefix of `.../deps-other` as text, but not as a path.
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let mut name = dir.file_name().unwrap().to_os_string();
    name.push("-other");
    assert!(!processes_under(&dir.with_file_name(name)).contains(&std::process::id()));
}
