//! Reading a catalog and the rules it has to follow.
//!
//! The rules keep a signed catalog from pointing the launcher at places it should never go: files
//! only from `hedgerow.tools`, releases only from the author's GitHub account, names that cannot
//! leave their folder. A signature proves who wrote the catalog; these rules limit what even the
//! right author can say by mistake.

use std::collections::HashSet;

use serde::Deserialize;
use url::Url;

use crate::verify::parse_tauri_pubkey;
use crate::{
    AppEntry, Catalog, CatalogError, KeyId, Localized, MacTarget, WindowsTarget, MAX_CATALOG_BYTES,
    MAX_LIFETIME, SCHEMA_VERSION,
};

/// The only host that icons, screenshots and homepages may be on.
const ASSET_HOST: &str = "hedgerow.tools";
/// The only host that `latest.json` may be on, and the only account on it.
const RELEASE_HOST: &str = "github.com";
const RELEASE_PATH_PREFIX: &str = "/Ferdinand99/";

/// Reads the bytes as a catalog and checks every rule of the format. The bytes must already have
/// been verified (see [`crate::load_verified`]); this function does not look at signatures.
pub fn parse_and_validate(bytes: &[u8]) -> Result<Catalog, CatalogError> {
    if bytes.len() > MAX_CATALOG_BYTES {
        return Err(CatalogError::TooLarge);
    }
    // The schema first: a catalog of another schema may have another shape, and must be reported
    // as unsupported and not as broken.
    #[derive(Deserialize)]
    struct Peek {
        schema: u32,
    }
    let peek: Peek =
        serde_json::from_slice(bytes).map_err(|e| CatalogError::BadJson(e.to_string()))?;
    if peek.schema != SCHEMA_VERSION {
        return Err(CatalogError::UnsupportedSchema(peek.schema));
    }
    let catalog: Catalog =
        serde_json::from_slice(bytes).map_err(|e| CatalogError::BadJson(e.to_string()))?;
    validate(&catalog)?;
    Ok(catalog)
}

fn invalid(field: &str, reason: impl Into<String>) -> CatalogError {
    CatalogError::Invalid {
        field: field.to_string(),
        reason: reason.into(),
    }
}

fn validate(c: &Catalog) -> Result<(), CatalogError> {
    if c.schema != SCHEMA_VERSION {
        return Err(CatalogError::UnsupportedSchema(c.schema));
    }
    if c.expires_at <= c.generated_at {
        return Err(invalid("expires_at", "must be after generated_at"));
    }
    if c.expires_at.duration_since(c.generated_at) > MAX_LIFETIME {
        return Err(invalid(
            "expires_at",
            "more than 30 days after generated_at",
        ));
    }
    for id in &c.revoked_key_ids {
        if KeyId::from_hex(id).is_none() {
            return Err(invalid(
                "revoked_key_ids",
                format!("{id:?} is not a key id"),
            ));
        }
    }
    let mut seen = HashSet::new();
    for app in &c.apps {
        if !seen.insert(app.id.as_str()) {
            return Err(invalid("id", format!("{} is listed twice", app.id)));
        }
        validate_app(app)?;
    }
    Ok(())
}

fn validate_app(app: &AppEntry) -> Result<(), CatalogError> {
    let id = app.id.as_str();
    let app_invalid = |field: &str, reason: &str| invalid(field, format!("app {id}: {reason}"));

    if app.name.trim().is_empty() {
        return Err(app_invalid("name", "must not be empty"));
    }
    localized("summary", &app.summary, id)?;
    localized("description", &app.description, id)?;

    check_url("icon_url", &app.icon_url, ASSET_HOST, id)?;
    check_url("homepage", &app.homepage, ASSET_HOST, id)?;
    for screenshot in &app.screenshots {
        check_url("screenshots.url", &screenshot.url, ASSET_HOST, id)?;
        localized("screenshots.alt", &screenshot.alt, id)?;
    }
    check_url("latest_json_url", &app.latest_json_url, RELEASE_HOST, id)?;
    if !app.latest_json_url.path().starts_with(RELEASE_PATH_PREFIX) {
        return Err(app_invalid(
            "latest_json_url",
            "must be a release of the Hedgerow author's GitHub account",
        ));
    }

    if parse_tauri_pubkey(&app.update_pubkey).is_none() {
        return Err(app_invalid(
            "update_pubkey",
            "is not a minisign public key (base64 of the key file)",
        ));
    }
    if app.latest_version < app.min_version {
        return Err(app_invalid("min_version", "is above latest_version"));
    }

    let p = &app.platforms;
    if p.windows_x86_64.is_none() && p.darwin_universal.is_none() {
        return Err(app_invalid("platforms", "needs at least one platform"));
    }
    if let Some(w) = &p.windows_x86_64 {
        validate_windows(w, id)?;
    }
    if let Some(m) = &p.darwin_universal {
        validate_mac(m, id)?;
    }
    Ok(())
}

fn localized(field: &str, text: &Localized, id: &str) -> Result<(), CatalogError> {
    for (lang, value) in [("en", &text.en), ("nb", &text.nb)] {
        if value.trim().is_empty() {
            return Err(invalid(
                &format!("{field}.{lang}"),
                format!("app {id}: the {lang} text must not be empty"),
            ));
        }
    }
    Ok(())
}

/// https, the given host exactly, no credentials, no port, and a path that cannot climb out of
/// where it starts.
fn check_url(field: &str, url: &Url, host: &str, id: &str) -> Result<(), CatalogError> {
    let bad = |reason: &str| invalid(field, format!("app {id}: {reason}"));
    if url.scheme() != "https" {
        return Err(bad("must be an https address"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("must not carry a user name or password"));
    }
    if url.port().is_some() {
        return Err(bad("must not set a port"));
    }
    if url.host_str() != Some(host) {
        return Err(bad(&format!("must be on {host}")));
    }
    // The parser already resolves `..` segments; an encoded dot, slash or backslash in the path
    // is refused as well, so no later step can decode one into a traversal.
    let path = url.path().to_ascii_lowercase();
    if path.contains("%2e") || path.contains("%2f") || path.contains("%5c") || path.contains("..") {
        return Err(bad("must not contain encoded or relative path parts"));
    }
    Ok(())
}

fn validate_windows(w: &WindowsTarget, id: &str) -> Result<(), CatalogError> {
    let bad = |field: &str, reason: &str| invalid(field, format!("app {id}: {reason}"));
    if w.display_name.trim().is_empty() || w.display_name.contains('\\') {
        return Err(bad(
            "display_name",
            "must not be empty or contain a backslash",
        ));
    }
    if !is_plain_file_name(&w.exe_name, ".exe") {
        return Err(bad("exe_name", "must be a plain file name ending in .exe"));
    }
    if let Some(family) = &w.msix_family {
        let ok = !family.is_empty()
            && family.len() <= 128
            && family
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !ok {
            return Err(bad("msix_family", "is not a package family name"));
        }
    }
    Ok(())
}

fn validate_mac(m: &MacTarget, id: &str) -> Result<(), CatalogError> {
    let bad = |field: &str, reason: &str| invalid(field, format!("app {id}: {reason}"));
    let bundle_ok = !m.bundle_id.is_empty()
        && m.bundle_id.len() <= 255
        && m.bundle_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !bundle_ok {
        return Err(bad(
            "bundle_id",
            "may only contain letters, digits, dots and dashes",
        ));
    }
    if !is_plain_file_name(&m.app_name, ".app") {
        return Err(bad(
            "app_name",
            "must be a plain folder name ending in .app",
        ));
    }
    Ok(())
}

/// A name that stays inside the folder it is joined to: ends in `ext` (any case) with something
/// before it, and has no separators, no drive or stream colon, no `..`, no characters that
/// Windows refuses and no control characters.
fn is_plain_file_name(name: &str, ext: &str) -> bool {
    if name.is_empty() || name.len() > 255 || name.len() <= ext.len() {
        return false;
    }
    let tail_start = name.len() - ext.len();
    let Some(tail) = name.get(tail_start..) else {
        return false;
    };
    if !tail.eq_ignore_ascii_case(ext) {
        return false;
    }
    if name.contains("..") {
        return false;
    }
    !name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    })
}

#[cfg(test)]
mod tests {
    use super::is_plain_file_name;

    #[test]
    fn plain_file_names() {
        assert!(is_plain_file_name("Nimble Newt.app", ".app"));
        assert!(is_plain_file_name("nimble-newt.exe", ".exe"));
        assert!(is_plain_file_name("App.EXE", ".exe"));
        assert!(!is_plain_file_name(".exe", ".exe"));
        assert!(!is_plain_file_name("é", ".exe"));
        assert!(!is_plain_file_name("aé", ".exe"));
    }
}
