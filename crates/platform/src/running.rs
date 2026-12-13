//! Which programs run from inside a folder, to tell whether an app is open.

use std::path::Path;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The ids of the running programs whose executable is inside `prefix` (a folder), sorted.
///
/// The path of the executable is compared as a path, so `/a/MacOS-other/x` is not under
/// `/a/MacOS`. The prefix is also tried in its resolved form (`/var` is `/private/var` on a
/// Mac), because the system names the executable by the resolved path. A process whose
/// executable the system does not tell (another user's, for example) is not in the list; an
/// empty prefix matches nothing.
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
                exe.starts_with(prefix) || resolved.as_ref().is_some_and(|r| exe.starts_with(r))
            })
        })
        .map(|(pid, _)| pid.as_u32())
        .collect();
    pids.sort_unstable();
    pids
}
