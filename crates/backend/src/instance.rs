//! One launcher at a time.
//!
//! The launcher keeps a cache, installs and sweeps up after installs that did not finish; two of
//! them at once would get in each other's way. The first one holds a lock on `instance.lock` in
//! the data folder for as long as it runs, and a second one finds the lock taken and ends. The
//! lock belongs to the process: when the program ends, however it ends, the system releases it.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::errors::{OpError, OpErrorKind};
use crate::fsutil::ensure_private_dir;

/// The lock. Dropping it (or ending the program) lets another launcher start.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Takes the lock on `<data_dir>/instance.lock`, making the folder if it is not there. Gives
/// [`OpErrorKind::Busy`] when another launcher holds it. Call it before anything else is done
/// with the data folder, and keep the result for as long as the program runs.
pub fn acquire_instance_lock(data_dir: &Path) -> Result<InstanceLock, OpError> {
    ensure_private_dir(data_dir)?;
    let path = data_dir.join("instance.lock");
    // A link in its place would make the lock somewhere else.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(OpError::new(
            OpErrorKind::NotWritable,
            format!("{} is not a plain file", path.display()),
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| {
            OpError::new(
                OpErrorKind::NotWritable,
                format!("{} can not be opened: {e}", path.display()),
            )
        })?;
    match file.try_lock() {
        Ok(()) => Ok(InstanceLock { _file: file }),
        Err(TryLockError::WouldBlock) => Err(OpError::new(
            OpErrorKind::Busy,
            "another Hedgerow is already running",
        )),
        Err(TryLockError::Error(e)) => Err(OpError::new(
            OpErrorKind::NotWritable,
            format!("the lock can not be taken: {e}"),
        )),
    }
}

/// [`acquire_instance_lock`], but a lock that is taken is waited for, for at most `wait`: for the
/// program that the launcher starts after an update (`--relaunched`), which comes up while the old
/// one is still closing. Any other error is given at once.
pub fn acquire_instance_lock_waiting(
    data_dir: &Path,
    wait: Duration,
) -> Result<InstanceLock, OpError> {
    let start = Instant::now();
    loop {
        match acquire_instance_lock(data_dir) {
            Err(e) if e.kind == OpErrorKind::Busy && start.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}
