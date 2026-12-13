//! Signing and key generation, for the catalog tool and the tests. Not linked into the
//! launcher (feature `sign`).
//!
//! Keys and signatures are in the encoding of the Tauri tooling: the text of the key or signature
//! file as base64. That way the keys of the other Hedgerow apps and the keys made here are
//! checked through the same path, and `npx @tauri-apps/cli signer generate` makes usable keys.

use std::fmt;
use std::io::Cursor;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use minisign::{KeyAlgorithm, KeyPair, SecretKeyBox};

/// Why signing or key generation failed. The text never contains the key or the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignError {
    /// The secret key is not base64 of a minisign secret key file.
    BadSecretKey,
    /// The secret key is not an Ed25519 key.
    UnsupportedKey,
    /// The password does not open the key, or the key is damaged.
    WrongPasswordOrDamagedKey,
    /// The trusted comment is not allowed (for example it has a line break).
    BadTrustedComment,
    /// The signing library failed in another way.
    Failed(String),
}

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignError::BadSecretKey => write!(f, "the secret key is not a minisign secret key"),
            SignError::UnsupportedKey => write!(f, "the secret key is not an Ed25519 key"),
            SignError::WrongPasswordOrDamagedKey => {
                write!(f, "the password is wrong or the secret key is damaged")
            }
            SignError::BadTrustedComment => write!(f, "the trusted comment is not allowed"),
            SignError::Failed(e) => write!(f, "signing failed: {e}"),
        }
    }
}

impl std::error::Error for SignError {}

/// Makes an Ed25519 key pair with the secret key protected by `password`. Gives the secret and
/// the public key as base64 of the key files.
pub fn generate_keypair(password: &str) -> Result<(String, String), SignError> {
    let pair =
        KeyPair::generate_encrypted_keypair(KeyAlgorithm::Ed25519, Some(password.to_string()))
            .map_err(|e| SignError::Failed(e.to_string()))?;
    let secret = pair
        .sk
        .to_box(Some("hedgerow secret key"))
        .map_err(|e| SignError::Failed(e.to_string()))?;
    let public = pair
        .pk
        .to_box()
        .map_err(|e| SignError::Failed(e.to_string()))?;
    Ok((
        STANDARD.encode(secret.into_string().as_bytes()),
        STANDARD.encode(public.into_string().as_bytes()),
    ))
}

/// Signs `bytes` (the file is hashed first, as verification expects) with the secret key, and
/// gives the signature file as base64. `trusted_comment` is signed along and read by
/// verification; it must be one line.
pub fn sign(
    bytes: &[u8],
    secret_key_b64: &str,
    password: &str,
    trusted_comment: &str,
) -> Result<String, SignError> {
    let text = String::from_utf8(
        STANDARD
            .decode(secret_key_b64.trim())
            .map_err(|_| SignError::BadSecretKey)?,
    )
    .map_err(|_| SignError::BadSecretKey)?;
    let secret_box = SecretKeyBox::from_string(&text).map_err(|_| SignError::BadSecretKey)?;
    let secret = secret_box
        .into_secret_key(Some(password.to_string()))
        .map_err(|_| SignError::WrongPasswordOrDamagedKey)?;
    if secret.algorithm() != KeyAlgorithm::Ed25519 {
        return Err(SignError::UnsupportedKey);
    }
    if trusted_comment.contains(['\n', '\r']) {
        return Err(SignError::BadTrustedComment);
    }
    let signature = minisign::sign(
        None,
        &secret,
        Cursor::new(bytes),
        Some(trusted_comment),
        Some("signature from a Hedgerow secret key"),
    )
    .map_err(|e| SignError::Failed(e.to_string()))?;
    Ok(STANDARD.encode(signature.into_string().as_bytes()))
}
