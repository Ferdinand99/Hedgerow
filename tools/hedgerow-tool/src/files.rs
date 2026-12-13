//! Signing and verifying: the catalog, and the release files of the launcher itself.
//!
//! Both use the minisign signature in the Tauri encoding (base64 of the signature file, of the
//! pre-hashed file) that the launcher verifies, and the trusted comment carries what the
//! launcher checks after the signature: `file:` and `seq:` for the catalog, `file:` and
//! `version:` for a release file. The format is defined once, in `hedgerow-catalog` and
//! `hedgerow-core`; this module only calls them.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_catalog::{
    embedded_keys, load_verified, parse_and_validate, sign, Freshness, SeenState, TrustedKeys,
};
use hedgerow_core::{verify_artifact, ArtifactKind, MAX_ARTIFACT_BYTES};
use jiff::Timestamp;
use semver::Version;

use crate::secrets::{
    ask_password, checked_env_name, key_from_env, key_from_file, password_from_env,
};

/// The environment variables that hold the key of the catalog.
const CATALOG_KEY_VAR: &str = "CATALOG_SIGNING_KEY";
const CATALOG_PASSWORD_VAR: &str = "CATALOG_SIGNING_KEY_PASSWORD";

/// The public key of the launcher's own releases, built in the same way as in the launcher.
const LAUNCHER_UPDATE_KEY: &str = include_str!("../../../crates/launcher/keys/update.pub");
/// What stands in a key file until the real key exists.
const PLACEHOLDER_PREFIX: &str = "REPLACE_WITH_";

/// The kinds of release file that `sign-file` signs: the files the launcher updates itself with.
/// (The installers of the other apps are signed by their own keys and are only verified here.)
pub const SIGNED_KINDS: [ArtifactKind; 2] = [ArtifactKind::AppTarGz, ArtifactKind::LauncherZip];

fn unix_now() -> i64 {
    Timestamp::now().as_second()
}

fn read(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("{what} {}: {e}", path.display()))
}

fn read_text(path: &Path, what: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{what} {}: {e}", path.display()))
}

/// The explanation for a key file or key list that gives no key.
fn no_key(what: &str) -> String {
    format!("{what} holds no usable public key (is it still a placeholder?)")
}

// ---- the catalog ---------------------------------------------------------------------------

/// Where `catalog sign` gets its key from. The default is the pipeline's: the key in
/// `CATALOG_SIGNING_KEY` and its password in `CATALOG_SIGNING_KEY_PASSWORD`. On an offline
/// machine the key is a file (the `.key` of `keygen`), and the password comes from the variable
/// named by `password_env`, or is asked for.
pub struct SignKey {
    pub key_file: Option<PathBuf>,
    pub password_env: Option<String>,
}

/// `catalog sign`: signs a catalog that passes the rules of the format, and writes the signature
/// file.
pub fn catalog_sign(input: &Path, output: &Path, key: &SignKey) -> Result<(), String> {
    let (secret, password) = match &key.key_file {
        Some(path) => {
            let secret = key_from_file(path)?;
            let password = match &key.password_env {
                Some(var) => password_from_env(var)?,
                None => ask_password("Password of the secret key: ", false)?,
            };
            (secret, password)
        }
        None => {
            let var = key.password_env.as_deref().unwrap_or(CATALOG_PASSWORD_VAR);
            (key_from_env(CATALOG_KEY_VAR)?, password_from_env(var)?)
        }
    };
    let bytes = read(input, "the catalog")?;
    // Nothing is signed that the launcher would refuse.
    let catalog = parse_and_validate(&bytes).map_err(|e| e.to_string())?;
    let comment = format!(
        "timestamp:{}\tfile:catalog.json\tseq:{}",
        unix_now(),
        catalog.seq
    );
    let signature = sign(&bytes, &secret, &password, &comment).map_err(|e| e.to_string())?;
    fs::write(output, format!("{signature}\n"))
        .map_err(|e| format!("the signature {}: {e}", output.display()))?;
    println!(
        "signed {} (seq {}) -> {}",
        input.display(),
        catalog.seq,
        output.display()
    );
    Ok(())
}

/// What `catalog verify --embedded` makes of the keys that are built in: they must not all be
/// placeholders, and fewer than two usable keys is worth a warning.
pub fn check_embedded(keys: &TrustedKeys) -> Result<Option<String>, String> {
    match keys.ids().len() {
        0 => Err(
            "the embedded catalog keys are placeholders (crates/catalog/keys/*.pub): \
                  there is no key to verify against"
                .into(),
        ),
        1 => Ok(Some(
            "only one embedded catalog key is usable (the other key file is still a placeholder): \
             with both the active and the reserve key embedded the launcher can recover from a \
             lost or leaked key, with one it can not"
                .into(),
        )),
        _ => Ok(None),
    }
}

/// Where the keys of `catalog verify` come from.
pub enum KeySource {
    Embedded,
    File(PathBuf),
}

/// `catalog verify`: succeeds only when the signature holds and the catalog passes the rules.
pub fn catalog_verify(input: &Path, sig: &Path, keys: KeySource) -> Result<(), String> {
    let (keys, source) = match keys {
        KeySource::Embedded => {
            let keys = embedded_keys();
            if let Some(warning) = check_embedded(&keys)? {
                eprintln!("warning: {warning}");
            }
            (keys, "an embedded key".to_string())
        }
        KeySource::File(path) => {
            let text = read_text(&path, "the key file")?;
            let keys = TrustedKeys::from_pub_texts(&[&text]);
            if keys.is_empty() {
                return Err(no_key(&format!("{}", path.display())));
            }
            (keys, format!("the key in {}", path.display()))
        }
    };
    let bytes = read(input, "the catalog")?;
    let signature = read_text(sig, "the signature")?;
    let loaded = load_verified(
        &bytes,
        signature.trim(),
        &keys,
        Timestamp::now(),
        &SeenState::default(),
    )
    .map_err(|e| e.to_string())?;
    if !loaded.catalog().revoked_key_ids.is_empty() && !loaded.signed_by_reserve_key() {
        eprintln!(
            "warning: the catalog lists revoked_key_ids, but it is not signed with a reserve key: \
             launchers ignore the list (only the reserve key can revoke a key)"
        );
    }
    let state = match loaded.freshness() {
        Freshness::Fresh => "fresh",
        Freshness::Expired => "expired",
        Freshness::ClockSuspect => "generated in the future of this clock",
    };
    println!(
        "ok: catalog seq {}, {} app(s), signed by key {} ({}, {}), {state}",
        loaded.catalog().seq,
        loaded.catalog().apps.len(),
        loaded.key_id(),
        if loaded.signed_by_reserve_key() {
            "reserve role"
        } else {
            "active role"
        },
        source,
    );
    Ok(())
}

// ---- release files -------------------------------------------------------------------------

fn sig_path(file: &Path) -> PathBuf {
    let mut name: OsString = file.as_os_str().to_owned();
    name.push(".sig");
    PathBuf::from(name)
}

/// `sign-file`: signs a release file of the launcher and writes `<file>.sig`. The trusted comment
/// names the file and the version, which the launcher checks after the signature.
pub fn sign_file(input: &Path, version: &str, key_env: &str) -> Result<(), String> {
    let version: Version = version
        .parse()
        .map_err(|e| format!("the version {version:?} is not a version: {e}"))?;
    let key_env = checked_env_name(key_env)?;
    let name = input
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file name is not text")?;
    // This key signs the files the launcher updates itself with, and those only: not a catalog,
    // not a text file. The name has to end the way one of the kinds requires, and it must be a
    // plain name that fits in the one-line comment.
    let known = SIGNED_KINDS
        .iter()
        .any(|k| name.len() > k.file_suffix().len() && name.ends_with(k.file_suffix()));
    if !known
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    {
        return Err(format!(
            "{name:?} is not the name of a release file (it must end in {})",
            SIGNED_KINDS.map(|k| k.file_suffix()).join(", ")
        ));
    }
    let meta = fs::metadata(input).map_err(|e| format!("{}: {e}", input.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", input.display()));
    }
    if meta.len() > MAX_ARTIFACT_BYTES {
        return Err(format!("{name} is larger than the limit for release files"));
    }
    let secret = key_from_env(key_env)?;
    let password = password_from_env(&format!("{key_env}_PASSWORD"))?;
    let bytes = read(input, "the file")?;
    let comment = format!("timestamp:{}\tfile:{name}\tversion:{version}", unix_now());
    let signature = sign(&bytes, &secret, &password, &comment).map_err(|e| e.to_string())?;
    let out = sig_path(input);
    fs::write(&out, format!("{signature}\n"))
        .map_err(|e| format!("the signature {}: {e}", out.display()))?;
    println!("signed {name} (version {version}) -> {}", out.display());
    Ok(())
}

/// Where the key of `verify-file` comes from.
pub enum FileKey {
    File(PathBuf),
    LauncherEmbedded,
}

/// A public key as `verify_artifact` wants it (base64 of the key file), from a key file in
/// either form: the Tauri form (base64) or the text of a minisign `.pub` file.
fn key_as_base64(text: &str, what: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.starts_with(PLACEHOLDER_PREFIX) {
        return Err(no_key(what));
    }
    if text.starts_with("untrusted comment:") {
        return Ok(STANDARD.encode(format!("{text}\n")));
    }
    Ok(text.to_string())
}

/// `verify-file`: checks a release file against its signature, the key, the kind of file and the
/// version, with the same code the launcher uses.
pub fn verify_file(
    input: &Path,
    sig: &Path,
    version: &str,
    kind: ArtifactKind,
    key: FileKey,
) -> Result<(), String> {
    let version: Version = version
        .parse()
        .map_err(|e| format!("the version {version:?} is not a version: {e}"))?;
    let key = match key {
        FileKey::File(path) => key_as_base64(
            &read_text(&path, "the key file")?,
            &path.display().to_string(),
        )?,
        FileKey::LauncherEmbedded => key_as_base64(LAUNCHER_UPDATE_KEY, "the launcher update key")?,
    };
    let signature = read_text(sig, "the signature")?;
    let verified = verify_artifact(input, signature.trim(), &key, &version, kind)
        .map_err(|e| format!("{}: {e}", input.display()))?;
    println!(
        "ok: {} (signed name {}) is version {}",
        input.display(),
        verified.file_name(),
        verified.version()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_embedded_fails_on_placeholder_keys() {
        let keys = TrustedKeys::from_pub_texts(&[
            "REPLACE_WITH_CATALOG_PRIMARY_KEY",
            "REPLACE_WITH_CATALOG_RESERVE_KEY",
        ]);
        let err = check_embedded(&keys).unwrap_err();
        assert!(err.contains("placeholder"), "{err}");
    }

    #[test]
    fn one_embedded_key_is_a_warning_and_two_are_fine() {
        let (_, a) = hedgerow_catalog::generate_keypair("pw").unwrap();
        let (_, b) = hedgerow_catalog::generate_keypair("pw").unwrap();
        let one = TrustedKeys::from_pub_texts(&[&a, "REPLACE_WITH_CATALOG_RESERVE_KEY"]);
        assert!(check_embedded(&one).unwrap().unwrap().contains("reserve"));
        let two = TrustedKeys::from_roles(&[&a], &[&b]);
        assert_eq!(check_embedded(&two).unwrap(), None);
    }

    #[test]
    fn the_embedded_keys_of_this_repository_are_usable() {
        // The real keys are committed, so the check passes (with a warning while the reserve is
        // missing). If this fails, a key file lost its key.
        assert!(check_embedded(&embedded_keys()).is_ok());
    }

    #[test]
    fn the_launcher_update_key_is_a_key_or_a_placeholder() {
        let text = LAUNCHER_UPDATE_KEY.trim();
        if text.starts_with(PLACEHOLDER_PREFIX) {
            assert!(key_as_base64(text, "k")
                .unwrap_err()
                .contains("placeholder"));
        } else {
            assert_eq!(TrustedKeys::from_pub_texts(&[text]).ids().len(), 1);
        }
    }

    #[test]
    fn a_pub_file_is_accepted_in_both_forms() {
        let (_, tauri_form) = hedgerow_catalog::generate_keypair("pw").unwrap();
        let file_form = String::from_utf8(STANDARD.decode(&tauri_form).unwrap()).unwrap();
        assert_eq!(key_as_base64(&file_form, "k").unwrap(), tauri_form);
        assert_eq!(key_as_base64(&tauri_form, "k").unwrap(), tauri_form);
    }
}
