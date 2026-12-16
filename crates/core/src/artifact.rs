//! The check of a downloaded file.
//!
//! App installation and launcher self-update both require a [`VerifiedArtifact`]. The shared
//! verifier [`verify_artifact_with_reserve`] creates it only after all checks pass. Apps use
//! [`verify_artifact`], the single-key wrapper.
//!
//! A file is accepted when all of this holds:
//!
//! 1. The signature is a minisign signature (Tauri encoding, pre-hashed) of the whole file, made
//!    with the key that was given. The file is hashed in a stream from the very handle that is
//!    returned afterwards.
//! 2. The signed trusted comment says `file:<name>` and the name ends the way the kind of file
//!    requires (`-setup.exe`, `.app.tar.gz`, `_windows_x86_64.zip`). A signature of an installer
//!    for another system, or of an MSI, is not a signature of the file that was asked for.
//! 3. The signed trusted comment says `version:<v>` and `<v>` is the version that was offered.
//!    An old release, correctly signed, can not be passed off as the newest.
//!
//! The trusted comment is only read after the signature has checked out, because only then is it
//! known to be what the key holder wrote.
//!
//! The handle is kept open. On Windows it is opened so that nobody else can write to or delete
//! the file while it lives, which closes the gap between the check and the use. On other systems
//! the file system offers no such lock; the installers read the file through
//! [`VerifiedArtifact::reader`], that is from the handle that was verified, and keep the file in
//! a folder that only the user can write to.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use semver::Version;

/// The largest file that is verified. The same as the download limit of [`crate::Net`] callers.
pub const MAX_ARTIFACT_BYTES: u64 = 1 << 30;
/// The longest signature (base64) that is looked at. A signature is about 400 characters.
const MAX_SIGNATURE_B64: usize = 4096;
/// The longest public key (base64) that is looked at. A key is about 150 characters.
const MAX_KEY_B64: usize = 1024;
/// The size of the pieces the file is read in.
const READ_CHUNK: usize = 64 * 1024;

/// Which kind of file is verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    /// The NSIS installer of a Tauri app for Windows (`..-setup.exe`).
    NsisSetup,
    /// The macOS app of a Tauri app, packed (`.app.tar.gz`).
    AppTarGz,
    /// The Windows file of a Hedgerow launcher release (`Hedgerow_<v>_windows_x86_64.zip`).
    LauncherZip,
    /// A non-executable Windows app repair payload.
    WindowsRepair,
}

impl ArtifactKind {
    /// How the signed name of a file of this kind ends.
    pub fn file_suffix(self) -> &'static str {
        match self {
            ArtifactKind::NsisSetup => "-setup.exe",
            ArtifactKind::AppTarGz => ".app.tar.gz",
            ArtifactKind::LauncherZip => "_windows_x86_64.zip",
            ArtifactKind::WindowsRepair => ".hrp",
        }
    }
}

/// A file that has been checked by [`verify_artifact`].
///
/// It can not be made in any other way, since its fields are private:
///
/// ```compile_fail,E0451
/// use hedgerow_core::{ArtifactKind, VerifiedArtifact};
/// let _ = VerifiedArtifact {
///     file: std::fs::File::open("setup.exe").unwrap(),
///     path: "setup.exe".into(),
///     version: "1.0.0".parse().unwrap(),
///     file_name: "setup.exe".into(),
///     kind: ArtifactKind::NsisSetup,
/// };
/// ```
#[derive(Debug)]
pub struct VerifiedArtifact {
    file: File,
    path: PathBuf,
    version: Version,
    file_name: String,
    kind: ArtifactKind,
}

impl VerifiedArtifact {
    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The version that the signature names.
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The name of the file as the signature gives it, for example `Nimble Newt_1.2.3_x64-setup.exe`.
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub fn kind(&self) -> ArtifactKind {
        self.kind
    }

    /// The verified file, positioned at its start.
    pub fn reader(&mut self) -> io::Result<&mut File> {
        self.file.seek(SeekFrom::Start(0))?;
        Ok(&mut self.file)
    }
}

/// Why a file or a `latest.json` was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactError {
    /// `latest.json` is not usable.
    BadManifest(String),
    /// The release has no file for this system.
    NoAssetForPlatform,
    /// The offered version is below the oldest one the catalog accepts.
    BelowMinVersion { offered: Version, min: Version },
    /// The offered version is older than the installed one.
    Downgrade {
        offered: Version,
        installed: Version,
    },
    /// The public key of the app is not a key.
    BadPublicKey,
    /// The signature is not a minisign signature (or not of the kind that is accepted).
    BadSignatureEncoding,
    /// The signature does not match the file, or was made with another key.
    SignatureMismatch,
    /// The signed file name does not end as this kind of file requires, or is not a plain name.
    WrongFileKind(String),
    /// The signed version is missing, is not a version, or is not the offered one.
    VersionMismatch {
        signed: Option<String>,
        expected: Version,
    },
    /// The file is larger than [`MAX_ARTIFACT_BYTES`].
    TooLarge,
    /// The file could not be read.
    Io(String),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArtifactError::BadManifest(why) => write!(f, "latest.json is not usable: {why}"),
            ArtifactError::NoAssetForPlatform => {
                write!(f, "the release has no file for this system")
            }
            ArtifactError::BelowMinVersion { offered, min } => {
                write!(
                    f,
                    "the offered version {offered} is below the minimum {min}"
                )
            }
            ArtifactError::Downgrade { offered, installed } => {
                write!(
                    f,
                    "the offered version {offered} is older than the installed {installed}"
                )
            }
            ArtifactError::BadPublicKey => write!(f, "the public key of the app is not valid"),
            ArtifactError::BadSignatureEncoding => write!(f, "the signature is not valid"),
            ArtifactError::SignatureMismatch => {
                write!(f, "the signature does not match the file")
            }
            ArtifactError::WrongFileKind(why) => {
                write!(
                    f,
                    "the signed file is not the kind of file that was asked for: {why}"
                )
            }
            ArtifactError::VersionMismatch {
                signed: Some(s),
                expected,
            } => {
                write!(
                    f,
                    "the signed version {s:?} is not the offered version {expected}"
                )
            }
            ArtifactError::VersionMismatch {
                signed: None,
                expected,
            } => {
                write!(
                    f,
                    "the signature does not say which version it is (expected {expected})"
                )
            }
            ArtifactError::TooLarge => write!(f, "the file is larger than the limit"),
            ArtifactError::Io(why) => write!(f, "the file could not be read: {why}"),
        }
    }
}

impl std::error::Error for ArtifactError {}

fn io_error(e: io::Error) -> ArtifactError {
    ArtifactError::Io(e.to_string())
}

/// Base64 of a text file (the form that Tauri uses for keys and signatures), as text.
fn decode_text(b64: &str, max_chars: usize) -> Option<String> {
    let b64 = b64.trim();
    if b64.is_empty() || b64.len() > max_chars {
        return None;
    }
    String::from_utf8(STANDARD.decode(b64).ok()?).ok()
}

/// Opens the file for reading, so that nobody can change it while it is open (Windows).
fn open_locked(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ and nothing else: others may read, nobody may write or delete.
        options.share_mode(1);
    }
    options.open(path)
}

/// Whether this is a plain file name: nothing that could lead out of a folder, no control
/// characters, and something before the ending.
fn plain_file_name(name: &str, suffix: &str) -> bool {
    name.len() > suffix.len()
        && name.len() <= 255
        && name.ends_with(suffix)
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

/// The longest file name that is used for a download: the download is first written as
/// `<name>.partial`, and a file name has at most 255 bytes.
const MAX_HINT_BYTES: usize = 247;

/// Characters of the Unicode category Cf (format): invisible, and able to make one name look like
/// another (a right-to-left override can make `exe.fdp` read as `pdf.exe`).
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}' | '\u{070F}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0001}'
        | '\u{E0020}'..='\u{E007F}')
}

/// Whether Windows reserves the name for a device: `CON`, `NUL`, `COM1`, ... in any case, with
/// any extension (`nul.txt`), and trailing spaces do not help.
fn is_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = base.to_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "0" | "1"
                    | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{b9}"
                    | "\u{b2}"
                    | "\u{b3}"
            )
        })
    })
}

/// The file name that a signature says it signed, read WITHOUT checking the signature.
///
/// Only for choosing the name under which a download is saved: the platform code runs an installer
/// only when its file name is the signed one, and the name is in the signature, which can only be
/// checked once the file is there. The name is accepted only when it is a plain name of the kind of
/// file that is asked for (see [`ArtifactKind::file_suffix`]) that can also be made on Windows: no
/// characters that Windows refuses, no trailing dot or space, no device name (`NUL`, `COM1`, ...),
/// no invisible format characters, and short enough for `<name>.partial` to fit. A name that fails
/// any of this gives no hint, and nothing is downloaded. [`verify_artifact`] reads the same field
/// again after the signature has checked out, and that is the name that counts.
pub fn signed_file_name_hint(sig_b64: &str, kind: ArtifactKind) -> Option<String> {
    let signature = decode_signature(sig_b64)?;
    file_name_hint(signature.trusted_comment(), kind)
}

/// Rejects unusable installer metadata before showing a release offer. The comment is still
/// unauthenticated here; only verification of the downloaded artifact can authorize its use.
pub fn check_artifact_metadata(
    sig_b64: &str,
    expect: &Version,
    kind: ArtifactKind,
) -> Result<(), ArtifactError> {
    let signature = decode_signature(sig_b64).ok_or(ArtifactError::BadSignatureEncoding)?;
    let comment = signature.trusted_comment();
    file_name_hint(comment, kind).ok_or_else(|| {
        ArtifactError::WrongFileKind("the signature does not name a usable file".into())
    })?;
    checked_version(comment, expect)?;
    Ok(())
}

fn decode_signature(sig_b64: &str) -> Option<Signature> {
    let text = decode_text(sig_b64, MAX_SIGNATURE_B64)?;
    Signature::decode(&text).ok()
}

fn file_name_hint(comment: &str, kind: ArtifactKind) -> Option<String> {
    let mut found: Option<&str> = None;
    for field in comment.split('\t') {
        if let Some(value) = field.strip_prefix("file:") {
            if found.replace(value).is_some() {
                return None;
            }
        }
    }
    let name = found?;
    let usable = name.len() <= MAX_HINT_BYTES
        && plain_file_name(name, kind.file_suffix())
        && !name
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || is_format_char(c))
        && !name.ends_with(['.', ' '])
        && !is_device_name(name);
    usable.then(|| name.to_string())
}

fn checked_version(comment: &str, expect: &Version) -> Result<Version, ArtifactError> {
    let mut versions = comment
        .split('\t')
        .filter_map(|field| field.strip_prefix("version:"));
    let first = versions.next();
    first
        .and_then(|text| text.parse::<Version>().ok())
        .filter(|version| version == expect && versions.next().is_none())
        .ok_or_else(|| ArtifactError::VersionMismatch {
            signed: first.map(str::to_string),
            expected: expect.clone(),
        })
}

/// Checks `path` against the signature and the public key, and against the signed file name and
/// version. `sig_b64` and `pubkey_b64` are in the form that Tauri uses (base64 of the minisign
/// file); `expect` is the version that was offered and `kind` the kind of file that was asked for.
pub fn verify_artifact(
    path: &Path,
    sig_b64: &str,
    pubkey_b64: &str,
    expect: &Version,
    kind: ArtifactKind,
) -> Result<VerifiedArtifact, ArtifactError> {
    verify_artifact_with_reserve(path, sig_b64, pubkey_b64, None, expect, kind)
}

fn artifact_key(encoded: &str) -> Result<PublicKey, ArtifactError> {
    let text = decode_text(encoded, MAX_KEY_B64).ok_or(ArtifactError::BadPublicKey)?;
    PublicKey::decode(&text).map_err(|_| ArtifactError::BadPublicKey)
}

/// Like [`verify_artifact`], with an optional second pinned key for launcher releases.
/// The primary must decode. Only an unexpected key id selects the reserve, before
/// reading any bytes. Both paths share the same locked file and all subsequent checks.
pub fn verify_artifact_with_reserve(
    path: &Path,
    sig_b64: &str,
    primary: &str,
    reserve: Option<&str>,
    expect: &Version,
    kind: ArtifactKind,
) -> Result<VerifiedArtifact, ArtifactError> {
    let key = artifact_key(primary)?;
    let signature = decode_signature(sig_b64).ok_or(ArtifactError::BadSignatureEncoding)?;

    let mut file = open_locked(path).map_err(io_error)?;
    let meta = file.metadata().map_err(io_error)?;
    if !meta.is_file() {
        return Err(ArtifactError::Io("it is not a file".into()));
    }
    if meta.len() > MAX_ARTIFACT_BYTES {
        return Err(ArtifactError::TooLarge);
    }

    // The key id is compared first, and only signatures of the pre-hashed kind can be streamed.
    let reserve_key;
    let mut verifier = match (key.verify_stream(&signature), reserve) {
        (Err(minisign_verify::Error::UnexpectedKeyId), Some(encoded)) => {
            reserve_key = artifact_key(encoded)?;
            reserve_key.verify_stream(&signature)
        }
        (result, _) => result,
    }
    .map_err(signature_error)?;
    let mut buffer = vec![0u8; READ_CHUNK];
    let mut read_total: u64 = 0;
    loop {
        let n = file.read(&mut buffer).map_err(io_error)?;
        if n == 0 {
            break;
        }
        read_total += n as u64;
        if read_total > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::TooLarge);
        }
        verifier.update(&buffer[..n]);
    }
    verifier.finalize().map_err(signature_error)?;

    // The signature holds, so the trusted comment is what the key holder wrote.
    let mut file_name: Option<&str> = None;
    let comment = signature.trusted_comment();
    for field in comment.split('\t') {
        if let Some(value) = field.strip_prefix("file:") {
            if file_name.replace(value).is_some() {
                return Err(ArtifactError::WrongFileKind(
                    "the signature names more than one file".into(),
                ));
            }
        }
    }

    let file_name = file_name.ok_or_else(|| {
        ArtifactError::WrongFileKind("the signature does not name the file".into())
    })?;
    if !plain_file_name(file_name, kind.file_suffix()) {
        return Err(ArtifactError::WrongFileKind(format!(
            "{file_name:?} does not end in {:?}",
            kind.file_suffix()
        )));
    }

    let signed_version = checked_version(comment, expect)?;

    Ok(VerifiedArtifact {
        file,
        path: path.to_path_buf(),
        version: signed_version,
        file_name: file_name.to_string(),
        kind,
    })
}

fn signature_error(e: minisign_verify::Error) -> ArtifactError {
    use minisign_verify::Error;
    match e {
        // Another key, or the data is not what was signed.
        Error::InvalidSignature | Error::UnexpectedKeyId => ArtifactError::SignatureMismatch,
        Error::IoError(e) => ArtifactError::Io(e.to_string()),
        Error::InvalidEncoding
        | Error::UnexpectedAlgorithm
        | Error::UnsupportedAlgorithm
        | Error::UnsupportedLegacyMode => ArtifactError::BadSignatureEncoding,
    }
}
