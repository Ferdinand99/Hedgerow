// The body of the two stand-ins for the launcher (old.rs and new.rs include it). Only the tests
// of the self-update build them: they are copied to where a launcher would be, replaced by the
// update, and started again.
//
//   probe --wait <stop-file>   stays alive until the file exists: the running launcher that is
//                              replaced while it runs
//   probe --relaunched         what the new launcher does at its start: cleans up after the
//                              update and leaves a note next to itself that it ran

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder next to the program, or next to the bundle that holds it.
fn home(exe: &Path) -> PathBuf {
    let macos = exe.parent();
    let bundle = macos
        .and_then(Path::parent)
        .and_then(Path::parent)
        .filter(|b| b.extension().is_some_and(|e| e == "app"));
    match bundle {
        Some(bundle) => bundle.parent().unwrap_or(bundle).to_path_buf(),
        None => macos.unwrap_or(exe).to_path_buf(),
    }
}

fn main() {
    let exe = std::env::current_exe().expect("the file of the program");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--wait") => {
            let stop = PathBuf::from(args.get(1).expect("a stop file"));
            std::fs::write(stop.with_extension("started"), NAME).expect("the start note");
            while !stop.exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        Some(arg) if arg == hedgerow_backend::RELAUNCHED_ARG => {
            hedgerow_backend::cleanup_old(&exe);
            let note = home(&exe).join(format!("started-by-{NAME}.txt"));
            std::fs::write(note, format!("{NAME} {}\n", args.join(" "))).expect("the note");
        }
        _ => {}
    }
}
