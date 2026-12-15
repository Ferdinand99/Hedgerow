//! A secondary process publishes one empty, uniquely named request in the private profile.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{is_marker_directory, marker};

const INBOX: &str = "reopen-requests";
const PREFIX: &str = "request-";
const ID_LENGTH: usize = 12;
const WAIT: Duration = Duration::from_secs(2);
const MAX_ACK_ATTEMPTS: u8 = 3;

fn inbox(directory: &Path) -> io::Result<PathBuf> {
    let path = directory.join(INBOX);
    match fs::symlink_metadata(&path) {
        Ok(meta) if !is_marker_directory(&meta) => Err(io::Error::new(
            ErrorKind::InvalidData,
            "unexpected reopen inbox",
        )),
        Ok(_) => Ok(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error),
    }
}

pub(super) fn publish(directory: &Path) -> io::Result<PathBuf> {
    let path = inbox(directory)?;
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            inbox(directory)?;
        }
        Err(error) => return Err(error),
    }
    // Keep only an empty directory. On timeout, remove it with remove_dir, never recursively.
    Ok(tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(ID_LENGTH)
        .tempdir_in(path)?
        .keep())
}

pub fn request_reopen(directory: &Path) -> io::Result<()> {
    let path = publish(directory)?;
    let result = wait(&path, WAIT);
    if result.is_err() {
        let _ = acknowledge(&path);
    }
    result
}

fn wait(path: &Path, timeout: Duration) -> io::Result<()> {
    let until = Instant::now() + timeout;
    while marker(path)? {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "the running launcher did not acknowledge reopening",
            ));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(40)));
    }
    Ok(())
}

pub(super) fn acknowledge(path: &Path) -> io::Result<()> {
    let directory = path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "missing reopen inbox"))?;
    inbox(directory)?;
    if !marker(path)? {
        return Ok(());
    }
    match fs::remove_dir(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[derive(Default)]
pub(super) struct Requests {
    // Keep exhausted entries until their unique marker disappears. They cannot be shown again.
    served: BTreeMap<PathBuf, u8>,
}

impl Requests {
    pub(super) fn pending(&mut self, directory: &Path) -> io::Result<Vec<PathBuf>> {
        let present = match fs::read_dir(inbox(directory)?) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<BTreeSet<_>>>()?,
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        self.served.retain(|path, _| present.contains(path));
        Ok(present
            .into_iter()
            .filter(|path| {
                !self.served.contains_key(path)
                    && valid_name(path)
                    && marker(path).unwrap_or(false)
                    && fs::symlink_metadata(path)
                        .and_then(|meta| meta.modified())
                        .is_ok_and(|modified| modified.elapsed().map_or(true, |age| age <= WAIT))
            })
            .collect())
    }

    pub(super) fn mark_shown(&mut self, paths: Vec<PathBuf>) {
        self.served
            .extend(paths.into_iter().map(|path| (path, MAX_ACK_ATTEMPTS)));
    }

    pub(super) fn acknowledgements(&mut self) -> Vec<PathBuf> {
        self.served
            .iter_mut()
            .filter_map(|(path, attempts)| {
                if *attempts == 0 {
                    return None;
                }
                *attempts -= 1;
                Some(path.clone())
            })
            .collect()
    }

    pub(super) fn acknowledged(&mut self, path: &Path) {
        self.served.remove(path);
    }
}

fn valid_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(PREFIX))
        .is_some_and(|id| {
            id.len() == ID_LENGTH && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_has_independent_requests_and_bounded_wait() {
        let profile = tempfile::tempdir().unwrap();
        let first = publish(profile.path()).unwrap();
        let second = publish(profile.path()).unwrap();
        assert_ne!(first, second);
        let mut requests = Requests::default();
        let pending = requests.pending(profile.path()).unwrap();
        assert_eq!(pending.len(), 2);
        assert!(pending.contains(&first) && pending.contains(&second));
        requests.mark_shown(pending);
        assert!(requests.pending(profile.path()).unwrap().is_empty());
        assert_eq!(requests.acknowledgements().len(), 2);
        assert_eq!(
            wait(&first, Duration::ZERO).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        acknowledge(&first).unwrap();
        wait(&first, Duration::ZERO).unwrap();
        assert!(marker(&second).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn an_inbox_replaced_by_a_symlink_cannot_acknowledge_unrelated_paths() {
        let profile = tempfile::tempdir().unwrap();
        let path = publish(profile.path()).unwrap();
        let original = profile.path().join(INBOX);
        let moved = profile.path().join("moved");
        fs::rename(&original, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &original).unwrap();
        assert_eq!(
            acknowledge(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(moved.join(path.file_name().unwrap()).is_dir());
    }

    #[test]
    fn invalid_inbox_and_foreign_content_are_preserved() {
        let profile = tempfile::tempdir().unwrap();
        let blocked = profile.path().join(INBOX);
        fs::write(&blocked, "keep").unwrap();
        assert_eq!(
            publish(profile.path()).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(blocked).unwrap(), "keep");

        let profile = tempfile::tempdir().unwrap();
        let path = publish(profile.path()).unwrap();
        let unrelated = path.join("unrelated");
        fs::write(&unrelated, "keep").unwrap();
        assert!(Requests::default()
            .pending(profile.path())
            .unwrap()
            .is_empty());
        assert!(acknowledge(&path).is_err());
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "keep");
    }
}
