//! A Windows repair moves only previously identified files, using non-replacing handle renames.
//! The journal is flushed before any installed file moves. Uncertain recovery leaves every copy.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::{offset_of, size_of};
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Component, Path, PathBuf};
use std::ptr;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE};
use windows::Win32::Security::{
    GetFileSecurityW, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorGroup, GetSecurityDescriptorOwner, SetFileSecurityW, ACL,
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{
    FileIdInfo, FileRenameInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    SetFileInformationByHandle, SetFileTime, BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO,
    FILE_RENAME_INFO,
};

use hedgerow_catalog::AppEntry;
use hedgerow_core::{ArtifactKind, VerifiedArtifact};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{lowercase_hex, payload, recipe, MAX_BYTES};
use crate::{InstallKind, Installation, Managed, PlatformError};

const WORK: &str = ".hedgerow-repair-v1";
const STAGE: &str = ".hedgerow-repair-v1-stage";
const SETTLED: &str = ".hedgerow-repair-v1-settled";
const STAMP: &str = "repair-directory.json";
const TERMINAL: &str = "terminal";
const TERMINAL_PENDING: &str = "terminal.pending";
const TERMINAL_LEGACY: &str = "terminal.interrupted";
const JOURNAL: &str = "journal.json";
const COMPLETE: &str = "complete";
const COMPLETE_PENDING: &str = "complete.pending";
const SIGNATURE: &str = "repair.sig";
const COMPLETION: &[u8] = b"completed\n";
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const DELETE: u32 = 0x0001_0000;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const ATTRIBUTE_DIRECTORY: u32 = 0x10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    volume: u64,
    index: [u8; 16],
    created: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    name: String,
    original: Identity,
    candidate: Identity,
    original_hash: String,
    expected: String,
    dacl: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    app: String,
    version: String,
    directory: Identity,
    directory_access: Option<String>,
    items: Vec<Item>,
}

fn uncertain() -> PlatformError {
    PlatformError::Io(
        "repair could not prove the file identities; recovery files were retained".into(),
    )
}

fn present(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

pub(crate) fn pending(location: &Path) -> bool {
    present(&location.join(WORK))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    app: String,
    root: Identity,
    directory: Identity,
}

fn stamped_directory(path: &Path, app: &str, root_id: &Identity) -> bool {
    let Ok(directory) = pin_directory(path) else {
        return false;
    };
    let Ok(contents) = read_small(&path.join(STAMP), 4096) else {
        return false;
    };
    let Ok(stamp) = serde_json::from_slice::<Stamp>(&contents) else {
        return false;
    };
    stamp.app == app
        && &stamp.root == root_id
        && identity(&directory, true).is_ok_and(|id| id == stamp.directory)
}

pub(crate) fn notice(
    app: &AppEntry,
    installed: &Installation,
) -> Result<Option<crate::RepairNotice>, PlatformError> {
    if recipe(app).is_none()
        || installed.kind != InstallKind::NsisUser
        || installed.managed != Managed::ByLauncher
    {
        return Ok(None);
    }
    let root = &installed.location;
    if [STAGE, WORK, SETTLED]
        .iter()
        .all(|name| !present(&root.join(name)))
    {
        return Ok(None);
    }
    let parents = pin_installation(root)?;
    let root_id = identity(parents.first().ok_or(PlatformError::NotSupported)?, true)?;
    use crate::RepairDisposition as Kind;
    for (name, kind) in [
        (WORK, Kind::Uncertain),
        (SETTLED, Kind::RetiredResidue),
        (STAGE, Kind::UnfinishedStaging),
    ] {
        let path = root.join(name);
        if !present(&path) {
            continue;
        }
        if !stamped_directory(&path, app.id.as_str(), &root_id) {
            return Ok(Some(crate::RepairNotice {
                disposition: Kind::Uncertain,
                location: None,
            }));
        }
        let disposition =
            if name == WORK && committed_cleanup_notice(root, &path, &root_id, app, installed) {
                Kind::PlacementConfirmedRecoveryRequired
            } else {
                kind
            };
        return Ok(Some(crate::RepairNotice {
            disposition,
            location: Some(path),
        }));
    }
    Ok(None)
}

fn committed_cleanup_notice(
    root: &Path,
    work: &Path,
    root_id: &Identity,
    app: &AppEntry,
    installed: &Installation,
) -> bool {
    let result = (|| -> Result<(), PlatformError> {
        if read_small(&work.join(COMPLETE), 16)? != COMPLETION {
            return Err(uncertain());
        }
        let journal: Journal = serde_json::from_slice(&read_small(&work.join(JOURNAL), 24_000)?)
            .map_err(|_| uncertain())?;
        let recipe = recipe(app).ok_or_else(uncertain)?;
        if &journal.directory != root_id
            || journal.app != app.id.as_str()
            || installed
                .version
                .as_ref()
                .is_none_or(|version| journal.version != version.to_string())
            || journal.items.len() != recipe.replaced
            || journal
                .items
                .iter()
                .zip(recipe.files)
                .any(|(item, name)| item.name != *name)
            || journal.directory_access.is_some() != (app.id.as_str() == "patient-partridge")
        {
            return Err(uncertain());
        }
        let bytes = read_small(&work.join(SIGNATURE), 4096)?;
        let signature = std::str::from_utf8(&bytes).map_err(|_| uncertain())?;
        let version = installed.version.as_ref().ok_or_else(uncertain)?;
        let evidence = work.join(super::ASSET);
        let _pinned = open_slot(&evidence, false)?.ok_or_else(uncertain)?;
        let mut verified = hedgerow_core::verify_artifact(
            &evidence,
            signature,
            &app.update_pubkey,
            version,
            ArtifactKind::WindowsRepair,
        )
        .map_err(|_| uncertain())?;
        if verified.file_name() != super::ASSET {
            return Err(uncertain());
        }
        let files = payload::read(verified.reader()?, &journal.app, &journal.version, recipe)?;
        if journal
            .items
            .iter()
            .zip(&files)
            .any(|(item, file)| item.expected != file.expected)
        {
            return Err(uncertain());
        }
        confirm_live(root, &journal, true)
    })();
    result.is_ok()
}

fn sys(error: windows::core::Error) -> io::Error {
    io::Error::other(error)
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn identity(file: &File, directory: bool) -> io::Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The file owns the handle through this call.
    unsafe { GetFileInformationByHandle(handle(file), &mut info) }.map_err(sys)?;
    if info.dwFileAttributes & ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(io::Error::other(
            "repair path is not a plain unlinked entry",
        ));
    }
    let mut file_id = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            (&mut file_id as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(sys)?;
    Ok(Identity {
        volume: file_id.VolumeSerialNumber,
        index: file_id.FileId.Identifier,
        created: (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
            | u64::from(info.ftCreationTime.dwLowDateTime),
    })
}

fn set_creation_time(file: &File, created: u64) -> io::Result<()> {
    let time = FILETIME {
        dwLowDateTime: created as u32,
        dwHighDateTime: (created >> 32) as u32,
    };
    // The handle belongs to the new staged file, and the timestamp lives through the call.
    unsafe { SetFileTime(handle(file), Some(&time), None, None) }.map_err(sys)
}

fn verify_file_identity(file: &File, expected: &Identity) -> Result<(), PlatformError> {
    let actual = identity(file, false)?;
    if actual.volume != expected.volume || actual.index != expected.index {
        return Err(PlatformError::Io(
            "repair file ID changed; recovery files were retained".into(),
        ));
    }
    if actual.created != expected.created {
        return Err(PlatformError::Io(
            "repair file creation time changed; recovery files were retained".into(),
        ));
    }
    Ok(())
}

fn pin_directory(path: &Path) -> io::Result<File> {
    lock_directory(path, false)
}

fn lock_directory(path: &Path, movable: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | if movable { DELETE } else { 0 })
        .share_mode(SHARE_READ | SHARE_WRITE)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)?;
    identity(&file, true)?;
    Ok(file)
}

fn open_slot(path: &Path, movable: bool) -> io::Result<Option<File>> {
    let options = &mut OpenOptions::new();
    options
        .access_mode(GENERIC_READ | if movable { DELETE } else { 0 })
        .share_mode(SHARE_READ)
        .custom_flags(OPEN_REPARSE_POINT);
    match options.open(path) {
        Ok(file) => {
            identity(&file, false)?;
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn verify_directory_access(root: &Path, journal: &Journal) -> Result<(), PlatformError> {
    if let Some(expected) = &journal.directory_access {
        let access = Access::read(root)?;
        if !access.partridge || &access.hash != expected {
            return Err(PlatformError::NotManagedByLauncher);
        }
    }
    Ok(())
}

fn hash(file: &mut File) -> io::Result<String> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    if file.metadata()?.len() > MAX_BYTES {
        return Err(io::Error::other("repair file is too large"));
    }
    let mut digest = Sha256::new();
    let mut limited = file.take(MAX_BYTES + 1);
    let mut buffer = [0; 16 * 1024];
    let mut copied = 0;
    loop {
        let count = limited.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > MAX_BYTES {
            return Err(io::Error::other("repair file is too large"));
        }
        digest.update(&buffer[..count]);
    }
    Ok(lowercase_hex(&digest.finalize()))
}

fn wide(path: &OsStr) -> Vec<u16> {
    path.encode_wide().chain([0]).collect()
}

fn rename(file: &File, target: &Path) -> io::Result<()> {
    let target: Vec<_> = target.as_os_str().encode_wide().collect();
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let length = (offset + target.len() * size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0usize; length.div_ceil(size_of::<usize>())];
    // The buffer is zeroed and aligned. ReplaceIfExists is false and RootDirectory is null.
    unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).FileNameLength = (target.len() * size_of::<u16>()) as u32;
        ptr::copy_nonoverlapping(
            target.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),
            target.len(),
        );
        SetFileInformationByHandle(handle(file), FileRenameInfo, info.cast(), length as u32)
    }
    .map_err(sys)
}

// Captures the actual DACL of the existing file. Preserve the inheritance-protection bit
// and compare the ACL bytes after copying and after placement.
struct Access {
    data: Vec<usize>,
    hash: String,
    protected: bool,
    partridge: bool,
}

impl Access {
    fn read(path: &Path) -> io::Result<Self> {
        let name = wide(path.as_os_str());
        let mut length = 0;
        let flag = DACL_SECURITY_INFORMATION.0
            | OWNER_SECURITY_INFORMATION.0
            | GROUP_SECURITY_INFORMATION.0;
        // A size probe should fail with ERROR_INSUFFICIENT_BUFFER and return the size.
        let queried =
            unsafe { GetFileSecurityW(PCWSTR(name.as_ptr()), flag, None, 0, &mut length) };
        if queried.as_bool() || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::other(
                "could not size the repair security descriptor",
            ));
        }
        if !(1..=65_536).contains(&length) {
            return Err(io::Error::other("unsupported repair security descriptor"));
        }
        let mut data = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let sd = PSECURITY_DESCRIPTOR(data.as_mut_ptr().cast());
        let mut control = 0u16;
        let mut revision = 0;
        let mut acl: *mut ACL = ptr::null_mut();
        let mut present = windows::core::BOOL(0);
        let mut defaulted = windows::core::BOOL(0);
        let mut user = PSID(ptr::null_mut());
        let mut group = PSID(ptr::null_mut());
        unsafe {
            GetFileSecurityW(PCWSTR(name.as_ptr()), flag, Some(sd), length, &mut length)
                .ok()
                .map_err(sys)?;
            GetSecurityDescriptorControl(sd, &mut control, &mut revision).map_err(sys)?;
            GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted).map_err(sys)?;
            GetSecurityDescriptorOwner(sd, &mut user, &mut defaulted).map_err(sys)?;
            GetSecurityDescriptorGroup(sd, &mut group, &mut defaulted).map_err(sys)?;
        }
        if !present.as_bool() || acl.is_null() {
            return Err(io::Error::other("repair requires a non-null DACL"));
        }
        let offset = (acl as usize)
            .checked_sub(data.as_ptr() as usize)
            .ok_or_else(|| io::Error::other("invalid ACL location"))?;
        if offset.saturating_add(size_of::<ACL>()) > length as usize {
            return Err(io::Error::other("invalid ACL header"));
        }
        let acl_size = usize::from(unsafe { (*acl).AclSize });
        if acl_size < size_of::<ACL>() || offset.saturating_add(acl_size) > length as usize {
            return Err(io::Error::other("invalid ACL size"));
        }
        let bytes = unsafe { std::slice::from_raw_parts(acl.cast::<u8>(), acl_size) };
        let protected = control & 0x1000 != 0;
        let mut digest = Sha256::new();
        for sid in [user, group] {
            let offset = (sid.0 as usize)
                .checked_sub(data.as_ptr() as usize)
                .ok_or_else(|| io::Error::other("invalid security principal location"))?;
            if offset.saturating_add(8) > length as usize {
                return Err(io::Error::other("invalid security principal header"));
            }
            let sid = sid.0.cast::<u8>();
            let sid_size = 8 + 4 * usize::from(unsafe { *sid.add(1) });
            if offset.saturating_add(sid_size) > length as usize {
                return Err(io::Error::other("invalid security principal"));
            }
            digest.update([sid_size as u8]);
            digest.update(unsafe { std::slice::from_raw_parts(sid, sid_size) });
        }
        digest.update(bytes);
        let digest = format!("{}:{protected}", lowercase_hex(&digest.finalize()));
        Ok(Self {
            data,
            hash: digest,
            protected,
            partridge: permits_partridge(bytes),
        })
    }

    fn copy_to(&mut self, path: &Path) -> io::Result<()> {
        let name = wide(path.as_os_str());
        let flag = if self.protected {
            0x8000_0000
        } else {
            0x2000_0000
        };
        let sd = PSECURITY_DESCRIPTOR(self.data.as_mut_ptr().cast());
        unsafe {
            SetFileSecurityW(
                PCWSTR(name.as_ptr()),
                OBJECT_SECURITY_INFORMATION(DACL_SECURITY_INFORMATION.0 | flag),
                sd,
            )
            .ok()
        }
        .map_err(sys)?;
        if Self::read(path)?.hash != self.hash {
            return Err(io::Error::other("repair could not preserve the DACL"));
        }
        Ok(())
    }
}

fn permits_partridge(acl: &[u8]) -> bool {
    // S-1-15-2 plus the seven package-specific sub-authorities from the app contract.
    let mut sid = vec![1, 8, 0, 0, 0, 0, 0, 15];
    for part in [
        2u32, 1452645665, 1071814252, 341713739, 2096083442, 1079832312, 2911523698, 3580489556,
    ] {
        sid.extend_from_slice(&part.to_le_bytes());
    }
    let Some(count) = acl
        .get(4..6)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
    else {
        return false;
    };
    let mut rest = &acl[8..];
    let mut permissions = 0u32;
    for _ in 0..count {
        let Some(header) = rest.get(..8) else {
            return false;
        };
        let len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if len < 8 || len > rest.len() || header[0] != 0 {
            // A deny, a conditional ACE or an unfamiliar ACL is not proof of access.
            return false;
        }
        if header[1] & 8 == 0 && rest[8..len] == sid {
            permissions |= u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        }
        rest = &rest[len..];
    }
    const READ_EXECUTE: u32 = 0x0012_00a9;
    permissions & READ_EXECUTE == READ_EXECUTE && permissions & !READ_EXECUTE == 0
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn read_small(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_slot(path, false)?
        .ok_or_else(|| io::Error::other("repair journal missing"))?
        .take(cap + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(io::Error::other("repair journal too large"));
    }
    Ok(bytes)
}

struct Slots {
    live: PathBuf,
    original: PathBuf,
    candidate: PathBuf,
}

impl Slots {
    fn new(root: &Path, work: &Path, name: &str) -> Self {
        Self {
            live: root.join(name),
            original: work.join(format!("{name}.original")),
            candidate: work.join(format!("{name}.candidate")),
        }
    }
}

fn checked(path: &Path, id: &Identity, expected: &str, dacl: &str) -> Result<File, PlatformError> {
    let mut file = open_slot(path, true)?.ok_or_else(uncertain)?;
    verify_file_identity(&file, id)?;
    if hash(&mut file)? != expected {
        return Err(PlatformError::Io(
            "repair file contents changed; recovery files were retained".into(),
        ));
    }
    if Access::read(path)?.hash != dacl {
        return Err(PlatformError::Io(
            "repair file security descriptor changed; recovery files were retained".into(),
        ));
    }
    Ok(file)
}

fn live_id(path: &Path) -> io::Result<Option<Identity>> {
    open_slot(path, false)?
        .as_ref()
        .map(|file| identity(file, false))
        .transpose()
}

fn cleanup(
    root: &Path,
    work: &Path,
    journal: &Journal,
    committed: bool,
) -> Result<(), PlatformError> {
    // Prove the entire arrangement before deleting any expendable entry. Keep the live
    // objects open against writers and renames until cleanup finishes.
    let mut live = Vec::new();
    let mut obsolete = Vec::new();
    for item in &journal.items {
        let slots = Slots::new(root, work, &item.name);
        let (id, digest, discard, discard_id, discard_digest) = if committed {
            (
                &item.candidate,
                &item.expected,
                slots.original,
                &item.original,
                &item.original_hash,
            )
        } else {
            (
                &item.original,
                &item.original_hash,
                slots.candidate,
                &item.candidate,
                &item.expected,
            )
        };
        live.push(checked(&slots.live, id, digest, &item.dacl)?);
        obsolete.push((discard, discard_id, discard_digest, &item.dacl));
    }
    for (path, id, digest, dacl) in obsolete {
        if live_id(&path)?.is_some() {
            let file = checked(&path, id, digest, dacl)?;
            remove_by_handle(&file)?;
        }
    }
    Ok(())
}

fn commit_marker(work: &Path) -> Result<(), PlatformError> {
    let pending = work.join(COMPLETE_PENDING);
    write_new(&pending, COMPLETION)?;
    let marker = open_slot(&pending, true)?.ok_or_else(uncertain)?;
    rename(&marker, &work.join(COMPLETE))?;
    Ok(())
}

fn check_pending_marker(work: &Path) -> Result<(), PlatformError> {
    let pending = work.join(COMPLETE_PENDING);
    if live_id(&pending)?.is_some() && !COMPLETION.starts_with(&read_small(&pending, 16)?) {
        return Err(uncertain());
    }
    Ok(())
}

// WORK still has its authenticated journal and completion evidence here. A partial
// legacy terminal file is parked without overwriting it. A partial pending file
// is resumed only if every existing byte agrees with the reverified outcome.
fn publish_terminal(work: &Path, outcome: &[u8]) -> Result<Option<Vec<u8>>, PlatformError> {
    let final_path = work.join(TERMINAL);
    let legacy_path = work.join(TERMINAL_LEGACY);
    let mut legacy = None;
    if let Some(mut file) = open_slot(&legacy_path, false)? {
        let mut bytes = Vec::new();
        (&mut file).take(16).read_to_end(&mut bytes)?;
        if bytes.len() >= outcome.len() || !outcome.starts_with(&bytes) {
            return Err(uncertain());
        }
        legacy = Some(bytes);
    }
    if let Some(mut file) = open_slot(&final_path, true)? {
        let mut bytes = Vec::new();
        (&mut file).take(16).read_to_end(&mut bytes)?;
        if bytes == outcome {
            if present(&work.join(TERMINAL_PENDING)) {
                return Err(uncertain());
            }
            return Ok(legacy);
        }
        if legacy.is_some() || !outcome.starts_with(&bytes) {
            return Err(uncertain());
        }
        rename(&file, &legacy_path)?;
        legacy = Some(bytes);
    }

    let mut pending = OpenOptions::new()
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
        .share_mode(SHARE_READ)
        .custom_flags(OPEN_REPARSE_POINT)
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(work.join(TERMINAL_PENDING))?;
    identity(&pending, false)?;
    let mut bytes = Vec::new();
    (&mut pending).take(16).read_to_end(&mut bytes)?;
    let remainder = outcome
        .strip_prefix(bytes.as_slice())
        .ok_or_else(uncertain)?;
    pending.write_all(remainder)?;
    pending.sync_all()?;
    rename(&pending, &final_path)?;
    Ok(legacy)
}

/// Retire the active name before removing terminal records. A crash at this point
/// cannot make a completed operation look uncommitted.
fn retire(
    root: &Path,
    pinned: File,
    journal: &Journal,
    signature: &str,
    evidence_hash: &str,
) -> Result<Option<PlatformError>, PlatformError> {
    let archive = root.join(SETTLED);
    let work = root.join(WORK);
    let directory = identity(&pinned, true)?;
    let outcome: &[u8] = if live_id(&work.join(COMPLETE))?.is_some() {
        b"placed\n"
    } else {
        b"restored\n"
    };
    let legacy_terminal = publish_terminal(&work, outcome)?;
    let pending_marker = if live_id(&work.join(COMPLETE_PENDING))?.is_some() {
        let pending = read_small(&work.join(COMPLETE_PENDING), 16)?;
        if !COMPLETION.starts_with(&pending) {
            return Err(uncertain());
        }
        Some(pending)
    } else {
        None
    };

    let record = Stamp {
        app: journal.app.clone(),
        root: journal.directory.clone(),
        directory,
    };
    let stamp = serde_json::to_vec(&record).map_err(|_| uncertain())?;
    let journal_bytes = serde_json::to_vec(journal).map_err(|_| uncertain())?;
    let mut records = vec![
        (JOURNAL, journal_bytes.as_slice()),
        (SIGNATURE, signature.as_bytes()),
    ];
    if outcome == b"placed\n" {
        records.push((COMPLETE, COMPLETION));
    }
    if let Some(bytes) = pending_marker.as_ref() {
        records.push((COMPLETE_PENDING, bytes));
    }
    if let Some(bytes) = legacy_terminal.as_ref() {
        records.push((TERMINAL_LEGACY, bytes));
    }
    records.push((TERMINAL, outcome));
    records.push((STAMP, stamp.as_slice()));

    rename(&pinned, &archive)?;
    let cleanup = discard_retired(&archive, &pinned, records, evidence_hash);
    Ok(cleanup.err())
}

fn discard_retired(
    archive: &Path,
    pinned: &File,
    records: Vec<(&str, &[u8])>,
    evidence_hash: &str,
) -> Result<(), PlatformError> {
    let names = fs::read_dir(archive)?.collect::<io::Result<Vec<_>>>()?;
    if names.len() != records.len() + 1
        || names.iter().any(|entry| {
            let name = entry.file_name();
            name != super::ASSET && !records.iter().any(|(known, _)| name == *known)
        })
    {
        return Err(uncertain());
    }

    // Pin each exact object and compare the bytes before marking anything for deletion.
    // The journal identity alone does not authorize deleting a substituted record.
    let stamp = records
        .iter()
        .find_map(|(name, bytes)| (*name == STAMP).then_some(*bytes));
    let mut pending = Vec::new();
    for (name, expected) in records {
        let mut file = open_slot(&archive.join(name), true)?.ok_or_else(uncertain)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes != expected {
            return Err(uncertain());
        }
        pending.push(file);
    }
    let mut evidence = open_slot(&archive.join(super::ASSET), true)?.ok_or_else(uncertain)?;
    if hash(&mut evidence)? != evidence_hash {
        return Err(uncertain());
    }
    remove_by_handle(&evidence)?;
    drop(evidence);
    for file in pending {
        remove_by_handle(&file)?;
    }
    if let Err(error) = remove_by_handle(pinned) {
        if let Some(stamp) = stamp {
            let _ = write_new(&archive.join(STAMP), stamp);
        }
        return Err(error.into());
    }
    Ok(())
}

fn confirm_live(root: &Path, journal: &Journal, committed: bool) -> Result<(), PlatformError> {
    verify_directory_access(root, journal)?;
    let files = journal
        .items
        .iter()
        .map(|item| {
            let (id, digest) = if committed {
                (&item.candidate, &item.expected)
            } else {
                (&item.original, &item.original_hash)
            };
            checked(&root.join(&item.name), id, digest, &item.dacl)
        })
        .collect::<Result<Vec<_>, _>>()?;
    verify_directory_access(root, journal)?;
    drop(files);
    Ok(())
}

fn remove_by_handle(file: &File) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, FILE_DISPOSITION_INFO};
    let data = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Mark the exact opened file for deletion when the handle closes.
    unsafe {
        SetFileInformationByHandle(
            handle(file),
            FileDispositionInfo,
            (&data as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(sys)
}

fn recover(root: &Path, work: &Path, journal: &Journal) -> Result<(), PlatformError> {
    check_pending_marker(work)?;
    verify_directory_access(root, journal)?;
    if live_id(&work.join(COMPLETE))?.is_some() {
        if read_small(&work.join(COMPLETE), 16)? != COMPLETION {
            return Err(uncertain());
        }
        return cleanup(root, work, journal, true);
    }
    // Detect an ambiguity in any row before restoring another row.
    for item in &journal.items {
        let slots = Slots::new(root, work, &item.name);
        match live_id(&slots.live)? {
            Some(id) if id == item.original => {
                let _ = checked(&slots.live, &item.original, &item.original_hash, &item.dacl)?;
                if live_id(&slots.original)?.is_some() {
                    return Err(uncertain());
                }
                if live_id(&slots.candidate)?.is_some() {
                    let _ = checked(
                        &slots.candidate,
                        &item.candidate,
                        &item.expected,
                        &item.dacl,
                    )?;
                }
            }
            Some(id) if id == item.candidate => {
                let _ = checked(&slots.live, &item.candidate, &item.expected, &item.dacl)?;
                let _ = checked(
                    &slots.original,
                    &item.original,
                    &item.original_hash,
                    &item.dacl,
                )?;
                if live_id(&slots.candidate)?.is_some() {
                    return Err(uncertain());
                }
            }
            None => {
                let _ = checked(
                    &slots.original,
                    &item.original,
                    &item.original_hash,
                    &item.dacl,
                )?;
                let _ = checked(
                    &slots.candidate,
                    &item.candidate,
                    &item.expected,
                    &item.dacl,
                )?;
            }
            Some(id)
                if [&item.original, &item.candidate]
                    .iter()
                    .any(|expected| id.volume == expected.volume && id.index == expected.index) =>
            {
                return Err(PlatformError::Io(
                    "repair file creation time changed; recovery files were retained".into(),
                ))
            }
            Some(_) => {
                return Err(PlatformError::Io(
                    "repair file ID changed; recovery files were retained".into(),
                ))
            }
        }
    }
    verify_directory_access(root, journal)?;
    for item in journal.items.iter().rev() {
        let slots = Slots::new(root, work, &item.name);
        match live_id(&slots.live)? {
            Some(id) if id == item.original => {
                let _ = checked(&slots.live, &item.original, &item.original_hash, &item.dacl)?;
                if live_id(&slots.original)?.is_some() {
                    return Err(uncertain());
                }
            }
            found => {
                let original = checked(
                    &slots.original,
                    &item.original,
                    &item.original_hash,
                    &item.dacl,
                )?;
                if let Some(id) = found {
                    if id != item.candidate {
                        return Err(uncertain());
                    }
                    let candidate =
                        checked(&slots.live, &item.candidate, &item.expected, &item.dacl)?;
                    rename(&candidate, &slots.candidate)?;
                } else {
                    let _ = checked(
                        &slots.candidate,
                        &item.candidate,
                        &item.expected,
                        &item.dacl,
                    )?;
                }
                rename(&original, &slots.live)?;
            }
        }
    }
    verify_directory_access(root, journal)?;
    cleanup(root, work, journal, false)
}

fn pin_installation(root: &Path) -> Result<Vec<File>, PlatformError> {
    let private = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or(PlatformError::NotSupported)?;
    if !root.is_absolute()
        || !root.starts_with(&private)
        || root == private.as_path()
        || root
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || !matches!(root.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(PlatformError::NotSupported);
    }
    let parents: Vec<_> = root
        .ancestors()
        .filter(|path| path.has_root())
        .map(pin_directory)
        .collect::<io::Result<_>>()?;
    Ok(parents)
}

pub(crate) fn recover_installation(
    app: &AppEntry,
    existing: &Installation,
    check_install: impl Fn() -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    let recipe = recipe(app).ok_or(PlatformError::NotSupported)?;
    if existing.kind != InstallKind::NsisUser || existing.managed != Managed::ByLauncher {
        return Err(PlatformError::NotSupported);
    }
    let version = existing
        .version
        .as_ref()
        .ok_or(PlatformError::NotSupported)?;
    let root = &existing.location;
    let parents = pin_installation(root)?;
    let directory = identity(parents.first().ok_or(PlatformError::NotSupported)?, true)?;
    let work = root.join(WORK);
    if !pending(root) {
        return Err(PlatformError::NoInterruptedRepair);
    }
    check_install()?;
    let pinned = lock_directory(&work, true)?;
    let journal: Journal = serde_json::from_slice(&read_small(&work.join(JOURNAL), 24_000)?)
        .map_err(|_| uncertain())?;
    if journal.directory != directory
        || journal.app != app.id.as_str()
        || journal.version != version.to_string()
        || journal.items.len() != recipe.replaced
        || (journal.directory_access.is_some() != (app.id.as_str() == "patient-partridge"))
    {
        return Err(uncertain());
    }
    let bytes = read_small(&work.join(SIGNATURE), 4096)?;
    let signature = std::str::from_utf8(&bytes).map_err(|_| uncertain())?;
    let evidence_path = work.join(super::ASSET);
    let evidence = open_slot(&evidence_path, false)?.ok_or_else(uncertain)?;
    let mut artifact = hedgerow_core::verify_artifact(
        &evidence_path,
        signature,
        &app.update_pubkey,
        version,
        ArtifactKind::WindowsRepair,
    )
    .map_err(|err| {
        PlatformError::Io(format!("repair evidence could not be authenticated: {err}"))
    })?;
    if artifact.file_name() != super::ASSET {
        return Err(uncertain());
    }
    let files = payload::read(artifact.reader()?, &journal.app, &journal.version, recipe)?;
    if journal
        .items
        .iter()
        .zip(&files)
        .any(|(item, file)| item.name != file.name || item.expected != file.expected)
    {
        return Err(uncertain());
    }
    let evidence_hash = hash(artifact.reader()?)?;
    check_install()?;
    if !present(&work.join(STAMP)) {
        // Earlier repair journals lack the discovery stamp. The signed package, registry,
        // root and journal were checked above; bind this exact directory before retirement.
        let stamp = Stamp {
            app: journal.app.clone(),
            root: directory,
            directory: identity(&pinned, true)?,
        };
        write_new(
            &work.join(STAMP),
            &serde_json::to_vec(&stamp).map_err(|_| uncertain())?,
        )?;
    }
    let completed = live_id(&work.join(COMPLETE))?.is_some()
        && read_small(&work.join(COMPLETE), 16)? == COMPLETION;
    recover(root, &work, &journal)?;
    verify_directory_access(root, &journal)?;
    drop(artifact);
    drop(evidence);
    let residue = retire(root, pinned, &journal, signature, &evidence_hash)?;
    if pending(root) {
        return Err(uncertain());
    }
    check_install()?;
    confirm_live(root, &journal, completed)?;
    if let Some(error) = residue {
        eprintln!("hedgerow: confirmed Windows repair left cleanup work: {error}");
    }
    Ok(())
}

pub(crate) fn prepare(app: &AppEntry, installed: &Installation) -> Result<(), PlatformError> {
    if recipe(app).is_none()
        || installed.kind != InstallKind::NsisUser
        || installed.managed != Managed::ByLauncher
    {
        return Err(PlatformError::NotSupported);
    }
    let root = &installed.location;
    let _parents = pin_installation(root)?;
    check_slots(root)
}

fn check_slots(root: &Path) -> Result<(), PlatformError> {
    if [WORK, STAGE, SETTLED]
        .iter()
        .any(|name| present(&root.join(name)))
    {
        return Err(PlatformError::RepairCopyPresent);
    }
    Ok(())
}

struct StagedFiles(Vec<(PathBuf, Identity)>);

impl StagedFiles {
    fn create(&mut self, path: PathBuf) -> Result<File, PlatformError> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .custom_flags(OPEN_REPARSE_POINT)
            .open(&path)?;
        self.0.push((path, identity(&file, false)?));
        Ok(file)
    }

    fn write(&mut self, path: PathBuf, bytes: &[u8]) -> Result<(), PlatformError> {
        let mut file = self.create(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }

    fn write_candidate(
        &mut self,
        path: PathBuf,
        bytes: &[u8],
        original: &Identity,
    ) -> Result<(), PlatformError> {
        let mut file = self.create(path)?;
        // NTFS may transfer the old name's creation time when the candidate takes
        // its place. Give both files that time before journalling either identity.
        // Their independent volume/file IDs, hashes and security checks remain binding.
        let timestamp_result = set_creation_time(&file, original.created);
        let candidate = identity(&file, false)?;
        let (_, tracked) = self.0.last_mut().ok_or_else(uncertain)?;
        *tracked = candidate;
        timestamp_result?;
        if tracked.created != original.created {
            return Err(PlatformError::Io(
                "repair could not preserve the original creation time".into(),
            ));
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }

    fn discard(self, path: &Path, directory: &File) -> Result<(), PlatformError> {
        // Retain the whole stage, including its stamp, if any entry cannot be attributed.
        let entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        if entries.len() != self.0.len() {
            return Err(uncertain());
        }
        let mut files = Vec::new();
        for (path, expected) in self.0 {
            let file = open_slot(&path, true)?.ok_or_else(uncertain)?;
            if identity(&file, false)? != expected {
                return Err(uncertain());
            }
            files.push(file);
        }
        for file in files {
            remove_by_handle(&file)?;
        }
        remove_by_handle(directory)?;
        Ok(())
    }
}

pub(crate) fn repair(
    app: &AppEntry,
    mut artifact: VerifiedArtifact,
    signature: &str,
    existing: &Installation,
    check_install: impl Fn() -> Result<(), PlatformError>,
) -> Result<Installation, PlatformError> {
    let recipe = recipe(app).ok_or(PlatformError::NotSupported)?;
    if existing.kind != InstallKind::NsisUser
        || existing.managed != Managed::ByLauncher
        || artifact.kind() != ArtifactKind::WindowsRepair
        || artifact.file_name() != super::ASSET
        || existing.version.as_ref() != Some(artifact.version())
    {
        return Err(PlatformError::NotSupported);
    }
    let root = &existing.location;
    let parents = pin_installation(root)?;
    let directory = identity(parents.first().ok_or(PlatformError::NotSupported)?, true)?;
    let version = artifact.version().to_string();
    let app_id = app.id.as_str();
    let files = payload::read(artifact.reader()?, app_id, &version, recipe)?;
    let work = root.join(WORK);
    check_install()?;
    check_slots(root)?;
    // PDFium notices are verified in place and are never replaced. Pin the only
    // permitted subdirectory rather than following a junction during these reads.
    let _notices = if app_id == "patient-partridge" {
        Some(pin_directory(&root.join("pdfium-licenses"))?)
    } else {
        None
    };
    for file in files.iter().filter(|file| file.replacement.is_none()) {
        let mut installed =
            open_slot(&root.join(&file.name), false)?.ok_or(PlatformError::NotSupported)?;
        if hash(&mut installed)? != file.expected {
            return Err(PlatformError::NotSupported);
        }
    }
    let space = crate::available_bytes(root)?.ok_or(PlatformError::NotSupported)?;
    let bytes: u64 = files
        .iter()
        .filter_map(|file| file.replacement.as_ref())
        .map(|b| b.len() as u64)
        .sum();
    let evidence_len = artifact.reader()?.metadata()?.len();
    let evidence_hash = hash(artifact.reader()?)?;
    if bytes
        .saturating_add(evidence_len)
        .saturating_add(1024 * 1024)
        > space
    {
        return Err(PlatformError::Io(
            "not enough space for guarded repair".into(),
        ));
    }
    let partridge = app_id == "patient-partridge";
    let directory_access = if partridge {
        let access = Access::read(root)?;
        if !access.partridge {
            return Err(PlatformError::NotManagedByLauncher);
        }
        Some(access.hash)
    } else {
        None
    };
    // Use an exact stage name and identify it by its directory and installation IDs.
    // A crash can leave the stage, but later checks never sweep neighboring names.
    let staging_path = root.join(STAGE);
    // Acquire a handle to a freshly reserved unpredictable empty directory before
    // publishing the fixed staging name. There is no recursive cleanup on this path.
    let unpublished = tempfile::Builder::new()
        .prefix(".hedgerow-stage-")
        .tempdir_in(root)?
        .keep();
    let pinned = lock_directory(&unpublished, true)?;
    if let Err(error) = rename(&pinned, &staging_path) {
        let _ = remove_by_handle(&pinned);
        return Err(error.into());
    }
    let stamp = Stamp {
        app: app_id.into(),
        root: directory.clone(),
        directory: identity(&pinned, true)?,
    };
    let mut journal = Journal {
        app: app_id.into(),
        version,
        directory,
        directory_access,
        items: Vec::new(),
    };
    let mut staged = StagedFiles(Vec::new());
    let staging = (|| -> Result<(), PlatformError> {
        staged.write(
            staging_path.join(STAMP),
            &serde_json::to_vec(&stamp).map_err(|_| uncertain())?,
        )?;
        for file in files.iter().take(recipe.replaced) {
            let bytes = file.replacement.as_ref().ok_or_else(uncertain)?;
            let slots = Slots::new(root, &staging_path, &file.name);
            let mut source = open_slot(&slots.live, true)?.ok_or(PlatformError::NotSupported)?;
            let mut access = Access::read(&slots.live)?;
            if partridge && file.name != recipe.executable && !access.partridge {
                return Err(PlatformError::NotManagedByLauncher);
            }
            let original = identity(&source, false)?;
            staged.write_candidate(slots.candidate.clone(), bytes, &original)?;
            let mut candidate = open_slot(&slots.candidate, true)?.ok_or_else(uncertain)?;
            let candidate_id = identity(&candidate, false)?;
            if !staged
                .0
                .iter()
                .any(|(path, id)| path == &slots.candidate && id == &candidate_id)
                || hash(&mut candidate)? != file.expected
            {
                return Err(uncertain());
            }
            access.copy_to(&slots.candidate)?;
            journal.items.push(Item {
                name: file.name.clone(),
                original,
                candidate: candidate_id,
                original_hash: hash(&mut source)?,
                expected: file.expected.clone(),
                dacl: access.hash,
            });
        }
        staged.write(staging_path.join(SIGNATURE), signature.as_bytes())?;
        let mut evidence = staged.create(staging_path.join(super::ASSET))?;
        if io::copy(&mut artifact.reader()?.take(MAX_BYTES + 1), &mut evidence)? != evidence_len {
            return Err(uncertain());
        }
        evidence.sync_all()?;
        drop(evidence);
        staged.write(
            staging_path.join(JOURNAL),
            &serde_json::to_vec(&journal).map_err(|_| uncertain())?,
        )?;
        rename(&pinned, &work)?;
        Ok(())
    })();
    if let Err(error) = staging {
        if let Err(cleanup) = staged.discard(&staging_path, &pinned) {
            eprintln!("hedgerow: could not clear the interrupted Windows repair stage: {cleanup}");
        }
        return Err(error);
    }
    let result: Result<(), PlatformError> = (|| {
        check_install()?;
        let mut staged = Vec::new();
        for item in &journal.items {
            let slots = Slots::new(root, &work, &item.name);
            let source = checked(&slots.live, &item.original, &item.original_hash, &item.dacl)?;
            let candidate = checked(
                &slots.candidate,
                &item.candidate,
                &item.expected,
                &item.dacl,
            )?;
            staged.push((slots, source, candidate));
        }
        check_install()?;
        verify_directory_access(root, &journal)?;
        for (slots, source, candidate) in &staged {
            rename(source, &slots.original)?;
            rename(candidate, &slots.live)?;
        }
        for ((slots, _, candidate), item) in staged.iter_mut().zip(&journal.items) {
            verify_file_identity(candidate, &item.candidate)?;
            if hash(candidate)? != item.expected || Access::read(&slots.live)?.hash != item.dacl {
                return Err(uncertain());
            }
        }
        check_install()?;
        verify_directory_access(root, &journal)?;
        commit_marker(&work)?;
        Ok(())
    })();
    if let Err(error) = result {
        check_install()?;
        recover(root, &work, &journal)?;
        verify_directory_access(root, &journal)?;
        let _ = retire(root, pinned, &journal, signature, &evidence_hash)?;
        return Err(error);
    }
    confirm_live(root, &journal, true)?;
    cleanup(root, &work, &journal, true)?;
    verify_directory_access(root, &journal)?;
    let residue = retire(root, pinned, &journal, signature, &evidence_hash)?;
    if pending(root) {
        return Err(uncertain());
    }
    check_install()?;
    confirm_live(root, &journal, true)?;
    if let Some(error) = residue {
        eprintln!("hedgerow: verified Windows repair left cleanup work: {error}");
    }
    Ok(existing.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_recovery_validates_the_recorded_directory_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let work = root.join(WORK);
        fs::create_dir(&work).unwrap();
        write_new(&work.join(COMPLETE), COMPLETION).unwrap();
        let journal = Journal {
            app: "patient-partridge".into(),
            version: "1.2.3".into(),
            directory: identity(&pin_directory(root).unwrap(), true).unwrap(),
            directory_access: Some("a different directory ACL".into()),
            items: Vec::new(),
        };
        assert!(recover(root, &work, &journal).is_err());
        assert_eq!(fs::read(work.join(COMPLETE)).unwrap(), COMPLETION);
    }

    #[test]
    fn changed_partridge_directory_access_does_not_move_a_partly_parked_engine() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let work = root.join(WORK);
        fs::create_dir(&work).unwrap();
        write_new(&work.join(COMPLETE_PENDING), b"compl").unwrap();
        write_new(&root.join("unrelated-marker"), b"untouched").unwrap();

        let slots = Slots::new(root, &work, "partridge-engine.exe");
        write_new(&slots.live, b"working engine").unwrap();
        write_new(&slots.candidate, b"candidate engine").unwrap();
        let mut access = Access::read(&slots.live).unwrap();
        access.copy_to(&slots.candidate).unwrap();
        let mut before = open_slot(&slots.live, true).unwrap().unwrap();
        let mut after = open_slot(&slots.candidate, true).unwrap().unwrap();
        let item = Item {
            name: "partridge-engine.exe".into(),
            original: identity(&before, false).unwrap(),
            candidate: identity(&after, false).unwrap(),
            original_hash: hash(&mut before).unwrap(),
            expected: hash(&mut after).unwrap(),
            dacl: access.hash,
        };
        let journal = Journal {
            app: "patient-partridge".into(),
            version: "1.2.3".into(),
            directory: identity(&pin_directory(root).unwrap(), true).unwrap(),
            directory_access: Some("the ACL recorded before an independent change".into()),
            items: vec![item],
        };
        rename(&before, &slots.original).unwrap();
        drop((before, after));
        assert!(recover(root, &work, &journal).is_err());
        assert!(!slots.live.exists());
        assert_eq!(fs::read(&slots.original).unwrap(), b"working engine");
        assert_eq!(fs::read(&slots.candidate).unwrap(), b"candidate engine");
        assert_eq!(fs::read(work.join(COMPLETE_PENDING)).unwrap(), b"compl");
        assert_eq!(
            fs::read(root.join("unrelated-marker")).unwrap(),
            b"untouched"
        );
    }

    #[test]
    fn exact_staging_and_settled_locations_need_an_identity_record() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let root_id = identity(&pin_directory(root).unwrap(), true).unwrap();
        for name in [STAGE, SETTLED] {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            write_new(&path.join("other-file"), b"leave it alone").unwrap();
            assert!(!stamped_directory(&path, "fixture", &root_id));
            let stamp = Stamp {
                app: "fixture".into(),
                root: root_id.clone(),
                directory: identity(&pin_directory(&path).unwrap(), true).unwrap(),
            };
            write_new(&path.join(STAMP), &serde_json::to_vec(&stamp).unwrap()).unwrap();
            assert!(stamped_directory(&path, "fixture", &root_id));
            assert!(!stamped_directory(&path, "unrelated", &root_id));
            assert_eq!(
                fs::read(path.join("other-file")).unwrap(),
                b"leave it alone"
            );
        }
    }

    #[test]
    fn retirement_leaves_a_foreign_marker_and_an_identified_cleanup_residue() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let work = root.join(WORK);
        fs::create_dir(&work).unwrap();
        let pinned = lock_directory(&work, true).unwrap();
        let root_id = identity(&pin_directory(root).unwrap(), true).unwrap();
        let stamp = Stamp {
            app: "fixture".into(),
            root: root_id.clone(),
            directory: identity(&pinned, true).unwrap(),
        };
        write_new(&work.join(STAMP), &serde_json::to_vec(&stamp).unwrap()).unwrap();
        write_new(&work.join(COMPLETE), COMPLETION).unwrap();
        write_new(&work.join("foreign-marker"), b"not part of repair").unwrap();
        let journal = Journal {
            app: "fixture".into(),
            version: "1.2.3".into(),
            directory: root_id.clone(),
            directory_access: None,
            items: Vec::new(),
        };
        write_new(&work.join(JOURNAL), &serde_json::to_vec(&journal).unwrap()).unwrap();
        write_new(&work.join(SIGNATURE), b"fixture signature").unwrap();
        write_new(&work.join(super::super::ASSET), b"fixture payload").unwrap();
        let evidence_hash = lowercase_hex(&Sha256::digest(b"fixture payload"));
        assert!(
            retire(root, pinned, &journal, "fixture signature", &evidence_hash)
                .unwrap()
                .is_some()
        );
        assert!(!work.exists());
        let settled = root.join(SETTLED);
        assert!(stamped_directory(&settled, "fixture", &root_id));
        assert_eq!(fs::read(settled.join(TERMINAL)).unwrap(), b"placed\n");
        assert_eq!(
            fs::read(settled.join("foreign-marker")).unwrap(),
            b"not part of repair"
        );
    }

    #[test]
    fn retires_empty_and_torn_terminal_records_in_both_directions() {
        for completed in [true, false] {
            let outcome: &[u8] = if completed {
                b"placed\n"
            } else {
                b"restored\n"
            };
            for name in [TERMINAL, TERMINAL_PENDING] {
                for len in [0, 3, outcome.len()] {
                    if name == TERMINAL && len == outcome.len() {
                        continue;
                    }
                    let fixture = tempfile::tempdir().unwrap();
                    let root = fixture.path();
                    let work = root.join(WORK);
                    fs::create_dir(&work).unwrap();
                    let root_id = identity(&pin_directory(root).unwrap(), true).unwrap();
                    let pinned = lock_directory(&work, true).unwrap();
                    let slots = Slots::new(root, &work, "fixture.exe");
                    write_new(&slots.live, b"original").unwrap();
                    let original_writer = OpenOptions::new().write(true).open(&slots.live).unwrap();
                    set_creation_time(&original_writer, 132_000_000_000_000_000).unwrap();
                    drop(original_writer);
                    let original_id = live_id(&slots.live).unwrap().unwrap();
                    let mut stage = StagedFiles(Vec::new());
                    stage
                        .write_candidate(slots.candidate.clone(), b"candidate", &original_id)
                        .unwrap();
                    let mut access = Access::read(&slots.live).unwrap();
                    access.copy_to(&slots.candidate).unwrap();
                    let mut original = open_slot(&slots.live, true).unwrap().unwrap();
                    let mut candidate = open_slot(&slots.candidate, true).unwrap().unwrap();
                    let item = Item {
                        name: "fixture.exe".into(),
                        original: identity(&original, false).unwrap(),
                        candidate: identity(&candidate, false).unwrap(),
                        original_hash: hash(&mut original).unwrap(),
                        expected: hash(&mut candidate).unwrap(),
                        dacl: access.hash,
                    };
                    assert_eq!(item.original.created, item.candidate.created);
                    assert_ne!(item.original.index, item.candidate.index);
                    rename(&original, &slots.original).unwrap();
                    rename(&candidate, &slots.live).unwrap();
                    drop(original);
                    drop(candidate);
                    let journal = Journal {
                        app: "fixture".into(),
                        version: "1.2.3".into(),
                        directory: root_id.clone(),
                        directory_access: None,
                        items: vec![item],
                    };
                    let stamp = Stamp {
                        app: "fixture".into(),
                        root: root_id,
                        directory: identity(&pinned, true).unwrap(),
                    };
                    write_new(&work.join(STAMP), &serde_json::to_vec(&stamp).unwrap()).unwrap();
                    write_new(&work.join(JOURNAL), &serde_json::to_vec(&journal).unwrap()).unwrap();
                    write_new(&work.join(SIGNATURE), b"fixture signature").unwrap();
                    write_new(&work.join(super::super::ASSET), b"fixture payload").unwrap();
                    if completed {
                        write_new(&work.join(COMPLETE), COMPLETION).unwrap();
                    }
                    write_new(&work.join(name), &outcome[..len]).unwrap();

                    // A competing retirement destination prevents retirement, even
                    // though the files and terminal record have already been verified.
                    fs::create_dir(root.join(SETTLED)).unwrap();
                    let neighbor = root.join(SETTLED).join("unrelated");
                    write_new(&neighbor, b"untouched").unwrap();
                    let digest = lowercase_hex(&Sha256::digest(b"fixture payload"));
                    recover(root, &work, &journal).unwrap();
                    assert!(retire(root, pinned, &journal, "fixture signature", &digest).is_err());
                    assert!(pending(root));
                    assert_eq!(fs::read(work.join(TERMINAL)).unwrap(), outcome);
                    assert_eq!(fs::read(&neighbor).unwrap(), b"untouched");
                    fs::rename(root.join(SETTLED), root.join("neighbor")).unwrap();

                    let reopened = lock_directory(&work, true).unwrap();
                    recover(root, &work, &journal).unwrap();
                    assert!(
                        retire(root, reopened, &journal, "fixture signature", &digest)
                            .unwrap()
                            .is_none()
                    );
                    assert!(!pending(root));
                    assert!(check_slots(root).is_ok());
                    confirm_live(root, &journal, completed).unwrap();
                    let expected: &[u8] = if completed { b"candidate" } else { b"original" };
                    assert_eq!(fs::read(&slots.live).unwrap(), expected);
                    assert_eq!(
                        fs::read(root.join("neighbor/unrelated")).unwrap(),
                        b"untouched"
                    );
                }
            }
        }
    }

    #[test]
    fn unknown_terminal_bytes_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        for name in [TERMINAL, TERMINAL_PENDING, TERMINAL_LEGACY] {
            let work = dir.path().join(name);
            fs::create_dir(&work).unwrap();
            write_new(&work.join(name), b"unrelated").unwrap();
            assert!(publish_terminal(&work, b"placed\n").is_err());
            assert_eq!(fs::read(work.join(name)).unwrap(), b"unrelated");
        }
    }

    #[test]
    fn failed_pre_activation_writes_allow_retry_without_touching_neighbors() {
        for fail_at_stamp in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let stage = root.join(STAGE);
            let neighbor = root.join(".hedgerow-repair-v1-stage-unrelated");
            write_new(&neighbor, b"untouched").unwrap();
            fs::create_dir(&stage).unwrap();
            let pinned = lock_directory(&stage, true).unwrap();
            let mut tracked = StagedFiles(Vec::new());
            let mut stamp = tracked.create(stage.join(STAMP)).unwrap();
            stamp.write_all(b"part").unwrap();
            drop(stamp);
            if !fail_at_stamp {
                let exe = root.join("fixture.exe");
                write_new(&exe, b"original").unwrap();
                let held = OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(&exe)
                    .unwrap();
                assert!(open_slot(&exe, true).is_err());
                drop(held);
                assert_eq!(fs::read(&exe).unwrap(), b"original");
            }
            assert!(check_slots(root).is_err());
            tracked.discard(&stage, &pinned).unwrap();
            drop(pinned);
            assert!(check_slots(root).is_ok());
            assert_eq!(fs::read(neighbor).unwrap(), b"untouched");
        }
    }

    #[test]
    fn recovers_an_interrupted_rename_and_refuses_an_unknown_replacement() {
        for (foreign, partial) in [
            (false, &b""[..]),
            (false, &b"compl"[..]),
            (false, COMPLETION),
            (true, &b"compl"[..]),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let work = root.join(WORK);
            fs::create_dir(&work).unwrap();
            let slots = Slots::new(root, &work, "fixture.exe");
            write_new(&slots.live, b"original").unwrap();
            write_new(&slots.candidate, b"candidate").unwrap();
            let mut access = Access::read(&slots.live).unwrap();
            access.copy_to(&slots.candidate).unwrap();
            let mut original = open_slot(&slots.live, true).unwrap().unwrap();
            let mut candidate = open_slot(&slots.candidate, true).unwrap().unwrap();
            let row = Item {
                name: "fixture.exe".into(),
                original: identity(&original, false).unwrap(),
                candidate: identity(&candidate, false).unwrap(),
                original_hash: hash(&mut original).unwrap(),
                expected: hash(&mut candidate).unwrap(),
                dacl: access.hash,
            };
            let journal = Journal {
                app: "fixture".into(),
                version: "1.2.3".into(),
                directory: identity(&pin_directory(root).unwrap(), true).unwrap(),
                directory_access: None,
                items: vec![row],
            };
            write_new(&work.join(JOURNAL), &serde_json::to_vec(&journal).unwrap()).unwrap();
            write_new(&work.join(COMPLETE_PENDING), partial).unwrap();
            rename(&original, &slots.original).unwrap();
            drop(original);
            drop(candidate);
            if foreign {
                write_new(&slots.live, b"independent").unwrap();
                let unrelated = OpenOptions::new().write(true).open(&slots.live).unwrap();
                let recorded = &journal.items[0].original;
                set_creation_time(&unrelated, recorded.created).unwrap();
                drop(unrelated);
                let actual = live_id(&slots.live).unwrap().unwrap();
                assert_eq!(actual.created, recorded.created);
                assert_ne!(actual.index, recorded.index);
                assert!(recover(root, &work, &journal).is_err());
                assert_eq!(fs::read(&slots.original).unwrap(), b"original");
                assert_eq!(fs::read(&slots.live).unwrap(), b"independent");
            } else {
                recover(root, &work, &journal).unwrap();
                assert_eq!(fs::read(&slots.live).unwrap(), b"original");
                assert!(!slots.candidate.exists());
            }
        }
    }
}

#[cfg(test)]
mod transaction_tests;
