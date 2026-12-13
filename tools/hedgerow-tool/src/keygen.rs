//! `hedgerow-tool keygen`: a new key pair for signing.
//!
//! The files are in the form that the Tauri tooling writes (base64 of the minisign key files), so
//! `npx @tauri-apps/cli signer generate` makes keys that work the same way. The secret key is
//! encrypted with a password. Nothing secret is ever printed.
//!
//! On Unix the secret key file is created with mode 0600. On Windows it inherits the access
//! rights of the folder it is made in, so make it in a private folder, move it into the password
//! manager (and the offline backup) and delete the file.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use hedgerow_catalog::{generate_keypair, TrustedKeys};
use zeroize::Zeroizing;

use crate::secrets::{ask_password, password_from_env};

fn with_suffix(prefix: &Path, suffix: &str) -> PathBuf {
    let mut name = prefix.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Creates `path` (it must not exist) and writes `text` into it. A file that was created and
/// could not be written in full is removed again, so a retry is not blocked by it.
fn write_new(path: &Path, text: &str, secret: bool) -> Result<(), String> {
    let mut options = OpenOptions::new();
    // `create_new`: an existing key is never overwritten, and a link that was put there is not
    // followed.
    options.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = secret;
    let mut file = options.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{} already exists; it is not overwritten", path.display())
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    if let Err(e) = written {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

pub fn keygen(prefix: &Path, password_env: Option<&str>) -> Result<(), String> {
    let key_path = with_suffix(prefix, ".key");
    let pub_path = with_suffix(prefix, ".pub");
    for path in [&key_path, &pub_path] {
        if path.exists() {
            return Err(format!(
                "{} already exists; it is not overwritten",
                path.display()
            ));
        }
    }
    let password = match password_env {
        Some(var) => password_from_env(var)?,
        None => ask_password("Password for the new secret key: ", true)?,
    };
    if password.is_empty() {
        return Err("the password of a secret key must not be empty".into());
    }
    let (secret, public) = generate_keypair(&password).map_err(|e| e.to_string())?;
    let secret = Zeroizing::new(secret);
    // The public file first: if the secret file then fails, the public one is removed again, and
    // nothing is left that looks like a finished pair.
    write_new(&pub_path, &format!("{public}\n"), false)?;
    if let Err(e) = write_new(&key_path, &format!("{}\n", secret.as_str()), true) {
        let _ = std::fs::remove_file(&pub_path);
        return Err(e);
    }
    let id = TrustedKeys::from_pub_texts(&[&public])
        .ids()
        .into_iter()
        .next()
        .unwrap_or_default();
    println!("key id {id}");
    println!(
        "wrote {} (secret: keep it private, it is protected by the password) and {} (public)",
        key_path.display(),
        pub_path.display()
    );
    Ok(())
}
