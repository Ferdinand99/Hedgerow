//! Trusted keys and the check of a catalog's signature.
//!
//! Signatures are minisign signatures as the Tauri tooling writes them: the file is hashed
//! (BLAKE2b, "pre-hashed" mode), signed with Ed25519, and the signature file is stored as
//! base64. The check itself is done by the `minisign-verify` crate; the code here only reads the
//! key ids out of the key and signature texts, so that the key can be chosen and a revoked key
//! can be refused before anything is verified, and refuses the signature kinds that are not
//! used (legacy non-pre-hashed signatures, and everything but Ed25519).
//!
//! Nothing here compares a secret: key ids and public keys are public, and the signature
//! arithmetic is inside `minisign-verify`.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use jiff::Timestamp;
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

use crate::freshness::{freshness, Freshness};
use crate::validate::parse_and_validate;
use crate::{Catalog, CatalogError, KeyId, MAX_CATALOG_BYTES};

/// The longest signature text (base64) that is looked at. A signature is about 400 characters.
const MAX_SIGNATURE_B64: usize = 4096;
/// The longest public key text that is looked at. A key file is about 100 characters.
const MAX_KEY_TEXT: usize = 1024;
/// The algorithm bytes at the start of a public key (Ed25519) and of a signature (Ed25519 over
/// the BLAKE2b hash of the file).
const KEY_ALGORITHM: &[u8; 2] = b"Ed";
const SIGNATURE_ALGORITHM_PREHASHED: &[u8; 2] = b"ED";
/// The text that stands in the key files in this repository until the real keys exist.
const PLACEHOLDER_PREFIX: &str = "REPLACE_WITH_";

/// A public key that was read, with its id.
#[derive(Debug, Clone)]
pub(crate) struct ParsedKey {
    key: PublicKey,
    id: KeyId,
}

/// The one-line form of a minisign public key (`RWQ...`): 42 bytes, `Ed`, the key id, the key.
fn parse_key_line(line: &str) -> Option<ParsedKey> {
    let line = line.trim();
    let bytes = STANDARD.decode(line).ok()?;
    if bytes.len() != 42 || &bytes[0..2] != KEY_ALGORITHM {
        return None;
    }
    let id = KeyId::from_file_bytes(&bytes[2..10])?;
    let key = PublicKey::from_base64(line).ok()?;
    Some(ParsedKey { key, id })
}

/// The text of a `.pub` file: a comment line and the key line.
fn parse_key_file(text: &str) -> Option<ParsedKey> {
    let mut lines = text.lines();
    let comment = lines.next()?;
    if !comment.starts_with("untrusted comment:") {
        return None;
    }
    let parsed = parse_key_line(lines.next()?)?;
    if lines.any(|rest| !rest.trim().is_empty()) {
        return None;
    }
    Some(parsed)
}

/// A key in the form of `tauri.conf.json`: base64 of the text of the `.pub` file. This is the
/// form of `update_pubkey` in the catalog.
pub(crate) fn parse_tauri_pubkey(b64: &str) -> Option<ParsedKey> {
    let b64 = b64.trim();
    if b64.is_empty() || b64.len() > MAX_KEY_TEXT {
        return None;
    }
    let text = String::from_utf8(STANDARD.decode(b64).ok()?).ok()?;
    parse_key_file(&text)
}

/// A key in any of the three forms: the text of a `.pub` file, its base64 (Tauri form) or the
/// bare key line.
fn parse_any_key(text: &str) -> Option<ParsedKey> {
    let text = text.trim();
    // The placeholder of a key that does not exist yet is not a key.
    if text.is_empty() || text.len() > MAX_KEY_TEXT || text.starts_with(PLACEHOLDER_PREFIX) {
        return None;
    }
    if text.starts_with("untrusted comment:") {
        return parse_key_file(text);
    }
    if text.contains(['\n', '\r']) {
        return None;
    }
    parse_key_line(text).or_else(|| parse_tauri_pubkey(text))
}

/// The keys that a catalog may be signed with.
#[derive(Debug, Clone, Default)]
pub struct TrustedKeys {
    keys: Vec<ParsedKey>,
}

impl TrustedKeys {
    /// Reads keys from texts (the text of a `.pub` file, its base64 as `tauri.conf.json` has it,
    /// or the bare key line). A text that is not a key, such as the placeholder that stands in
    /// the key files until the real keys exist, is skipped, so a missing key means less trust
    /// and never more. A key that is listed twice counts once.
    pub fn from_pub_texts(texts: &[&str]) -> TrustedKeys {
        let mut keys: Vec<ParsedKey> = Vec::new();
        for text in texts {
            if let Some(parsed) = parse_any_key(text) {
                if !keys.iter().any(|k| k.id == parsed.id) {
                    keys.push(parsed);
                }
            }
        }
        TrustedKeys { keys }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The key ids as 16 hex digits.
    pub fn ids(&self) -> Vec<String> {
        self.keys.iter().map(|k| k.id.to_string()).collect()
    }
}

/// The two catalog keys built into the program: the active one and the reserve (whose secret
/// half is kept offline). A key file that still holds its placeholder gives no key.
pub fn embedded_keys() -> TrustedKeys {
    TrustedKeys::from_pub_texts(&EMBEDDED_KEY_TEXTS)
}

const EMBEDDED_KEY_TEXTS: [&str; 2] = [
    include_str!("../keys/catalog-primary.pub"),
    include_str!("../keys/catalog-reserve.pub"),
];

/// A signature, read: the signature itself and the id of the key that made it.
fn parse_signature(sig_b64: &str) -> Result<(Signature, KeyId), CatalogError> {
    let bad = || CatalogError::BadSignatureEncoding;
    let sig_b64 = sig_b64.trim();
    if sig_b64.is_empty() || sig_b64.len() > MAX_SIGNATURE_B64 {
        return Err(bad());
    }
    let text =
        String::from_utf8(STANDARD.decode(sig_b64).map_err(|_| bad())?).map_err(|_| bad())?;
    // The second line holds the algorithm, the key id and the signature.
    let line = text.lines().nth(1).ok_or_else(bad)?;
    let bytes = STANDARD.decode(line.trim()).map_err(|_| bad())?;
    if bytes.len() != 2 + 8 + 64 || &bytes[0..2] != SIGNATURE_ALGORITHM_PREHASHED {
        return Err(bad());
    }
    let id = KeyId::from_file_bytes(&bytes[2..10]).ok_or_else(bad)?;
    let signature = Signature::decode(&text).map_err(|_| bad())?;
    Ok((signature, id))
}

/// Checks that `sig_b64` is a signature of `bytes` made with one of the trusted keys that is not
/// in `revoked`, and gives the id of that key.
///
/// The key is chosen by the id in the signature, and a revoked or unknown key is refused before
/// any verification.
pub fn verify_signature(
    bytes: &[u8],
    sig_b64: &str,
    keys: &TrustedKeys,
    revoked: &[String],
) -> Result<KeyId, CatalogError> {
    if keys.is_empty() {
        return Err(CatalogError::NoTrustedKeys);
    }
    let (signature, id) = parse_signature(sig_b64)?;
    if revoked
        .iter()
        .filter_map(|r| KeyId::from_hex(r))
        .any(|r| r == id)
    {
        return Err(CatalogError::RevokedKey);
    }
    let key = keys
        .keys
        .iter()
        .find(|k| k.id == id)
        .ok_or(CatalogError::UnknownKey)?;
    // `false`: signatures of the file itself (legacy mode) are not accepted, only of its hash.
    key.key
        .verify(bytes, &signature, false)
        .map_err(|e| match e {
            minisign_verify::Error::InvalidSignature => CatalogError::SignatureMismatch,
            _ => CatalogError::BadSignatureEncoding,
        })?;
    Ok(id)
}

/// What the launcher keeps between runs to refuse a replayed old catalog and a revoked key.
/// It is only changed through [`SeenState::observe`], after a catalog was verified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenState {
    /// The highest `seq` of a verified catalog seen so far.
    #[serde(default)]
    pub highest_seq: Option<u64>,
    /// Keys that are never trusted again, as key ids (16 hex digits).
    #[serde(default)]
    pub revoked_key_ids: Vec<String>,
}

impl SeenState {
    /// Takes in a catalog that [`load_verified`] accepted: the sequence number goes up (never
    /// down) and the keys it revokes are added. A catalog can not revoke the key that signed it:
    /// that would lock out the very key that is in use, and a key that is compromised is revoked
    /// by the other one.
    pub fn observe(&mut self, loaded: &VerifiedCatalog) {
        let seq = loaded.catalog.seq;
        self.highest_seq = Some(self.highest_seq.map_or(seq, |seen| seen.max(seq)));
        for text in &loaded.catalog.revoked_key_ids {
            let Some(id) = KeyId::from_hex(text) else {
                continue;
            };
            if id == loaded.key_id {
                continue;
            }
            if !self
                .revoked_key_ids
                .iter()
                .any(|e| KeyId::from_hex(e) == Some(id))
            {
                self.revoked_key_ids.push(id.to_string());
            }
        }
    }
}

/// A catalog whose signature and rules were checked.
#[derive(Debug, Clone)]
pub struct VerifiedCatalog {
    pub catalog: Catalog,
    pub freshness: Freshness,
    /// The key that signed it.
    pub key_id: KeyId,
}

/// The whole check of a downloaded or cached catalog: size, signature, format, rollback, and
/// freshness at `now` (see the crate documentation for the order, which matters).
pub fn load_verified(
    bytes: &[u8],
    sig_b64: &str,
    keys: &TrustedKeys,
    now: Timestamp,
    seen: &SeenState,
) -> Result<VerifiedCatalog, CatalogError> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(CatalogError::TooLarge);
    }
    let key_id = verify_signature(bytes, sig_b64, keys, &seen.revoked_key_ids)?;
    let catalog = parse_and_validate(bytes)?;
    if let Some(highest) = seen.highest_seq {
        if catalog.seq < highest {
            return Err(CatalogError::Rollback {
                seen: highest,
                got: catalog.seq,
            });
        }
    }
    let freshness = freshness(&catalog, now);
    Ok(VerifiedCatalog {
        catalog,
        freshness,
        key_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_key_files_are_placeholders_or_valid_keys() {
        // A key that is pasted into keys/*.pub with a typo would otherwise be skipped silently
        // and look like "no key yet".
        let mut ids = Vec::new();
        for text in EMBEDDED_KEY_TEXTS {
            if text.trim().starts_with(PLACEHOLDER_PREFIX) {
                continue;
            }
            let parsed = parse_any_key(text)
                .expect("a key file in keys/ is a placeholder or a valid public key");
            ids.push(parsed.id);
        }
        let mut unique = ids.clone();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "the two keys must differ");
    }

    #[test]
    fn embedded_keys_match_what_is_in_the_files() {
        let real = EMBEDDED_KEY_TEXTS
            .iter()
            .filter(|t| !t.trim().starts_with(PLACEHOLDER_PREFIX))
            .count();
        assert_eq!(embedded_keys().ids().len(), real);
    }

    #[test]
    fn the_public_test_key_of_minisign_is_read_in_all_forms() {
        let line = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let file = format!("untrusted comment: minisign public key E7620F1842B4E81F\n{line}\n");
        let b64 = STANDARD.encode(file.as_bytes());
        for form in [line, file.as_str(), b64.as_str()] {
            let keys = TrustedKeys::from_pub_texts(&[form]);
            assert_eq!(keys.ids(), vec!["E7620F1842B4E81F".to_string()], "{form}");
        }
        assert_eq!(
            KeyId::from_hex("e7620f1842b4e81f").unwrap().to_string(),
            "E7620F1842B4E81F"
        );
    }

    #[test]
    fn only_the_tauri_form_is_a_catalog_app_key() {
        let line = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let file = format!("untrusted comment: minisign public key E7620F1842B4E81F\n{line}\n");
        assert!(parse_tauri_pubkey(&STANDARD.encode(file.as_bytes())).is_some());
        assert!(parse_tauri_pubkey(line).is_none());
        assert!(parse_tauri_pubkey(&file).is_none());
    }
}
