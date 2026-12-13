//! Which programs run from inside a folder, to tell whether an app is open.

use std::path::Path;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The ids of the running programs whose executable is inside `prefix` (a folder), sorted.
///
/// The path of the executable is compared as a path, so `/a/MacOS-other/x` is not under
/// `/a/MacOS`. The prefix is also tried in its resolved form (`/var` is `/private/var` on a
/// Mac), because the system names the executable by the resolved path. On Windows the paths are
/// compared as Windows does: without regard to case, with `/` and `\` the same, and a `\\?\`
/// prefix ignored (see [`windows_path_is_under`]). A process whose executable the system does not
/// tell (another user's, for example) is not in the list; an empty prefix matches nothing.
pub fn processes_under(prefix: &Path) -> Vec<u32> {
    if prefix.as_os_str().is_empty() {
        return Vec::new();
    }
    let resolved = prefix.canonicalize().ok();
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    let mut pids: Vec<u32> = system
        .processes()
        .iter()
        .filter(|(_, process)| {
            process.exe().is_some_and(|exe| {
                is_under(exe, prefix) || resolved.as_ref().is_some_and(|r| is_under(exe, r))
            })
        })
        .map(|(pid, _)| pid.as_u32())
        .collect();
    pids.sort_unstable();
    pids
}

#[cfg(not(windows))]
fn is_under(exe: &Path, prefix: &Path) -> bool {
    exe.starts_with(prefix)
}

#[cfg(windows)]
fn is_under(exe: &Path, prefix: &Path) -> bool {
    match (exe.to_str(), prefix.to_str()) {
        (Some(exe), Some(prefix)) => windows_path_is_under(exe, prefix),
        _ => exe.starts_with(prefix),
    }
}

/// `\\?\C:\Users\x` as `c:\users\x`: separators `\`, lower case, no `\\?\` prefix and no
/// closing separator.
fn windows_path_key(path: &str) -> String {
    let path = path.replace('/', "\\");
    let path = path.strip_prefix("\\\\?\\").unwrap_or(&path);
    path.trim_end_matches('\\').to_lowercase()
}

/// Whether `path` is `folder` or inside it, the way Windows reads paths: `C:\Apps\X\x.exe` is under
/// `c:/apps/x`, but not under `C:\Apps\X2`.
pub fn windows_path_is_under(path: &str, folder: &str) -> bool {
    let folder = windows_path_key(folder);
    if folder.is_empty() {
        return false;
    }
    let path = windows_path_key(path);
    path == folder
        || path
            .strip_prefix(folder.as_str())
            .is_some_and(|rest| rest.starts_with('\\'))
}
