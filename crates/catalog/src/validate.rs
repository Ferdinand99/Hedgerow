//! Reading a catalog and the rules it has to follow.
//!
//! The rules keep a signed catalog from pointing the launcher at places it should never go: files
//! only from `hedgerow.tools`, releases only from the app repositories of the author (the list
//! [`APP_RELEASE_REPOS`], which never holds the hub repository), names that cannot
//! leave their folder. A signature proves who wrote the catalog; these rules limit what even the
//! right author can say by mistake.

use std::collections::HashSet;

use jiff::Timestamp;
use serde::Deserialize;
use url::Url;

use crate::verify::parse_tauri_pubkey;
use crate::{
    AppEntry, AppId, Catalog, CatalogError, Illustration, KeyId, Localized, MacTarget, NewsItem,
    WindowsTarget, MAX_CATALOG_BYTES, MAX_LIFETIME, MAX_NEWS_ITEMS, SCHEMA_VERSION,
};

/// How far `seq` may be above the generation time in seconds (7 days).
const MAX_SEQ_AHEAD_SECONDS: u64 = 7 * 24 * 3600;
/// The only host that icons, screenshots and homepages may be on.
const ASSET_HOST: &str = "hedgerow.tools";
/// The only host that `latest.json` may be on (the account and repositories: see below).
const RELEASE_HOST: &str = "github.com";
/// The GitHub account that publishes the releases of the apps.
pub const APP_RELEASE_ACCOUNT: &str = "Ferdinand99";
/// The repositories whose releases a catalog entry may point `latest_json_url` at: one per app.
/// Adding an app to the catalog means adding its repository here (and nothing else in this
/// file). The hub repository (`Ferdinand99.github.io`, which publishes the catalog itself) and
/// the launcher repository are deliberately not on the list.
pub const APP_RELEASE_REPOS: &[&str] = &["Nimble-Newt", "Patient-Partridge"];

/// Reads the bytes as a catalog and checks every rule of the format. The bytes must already have
/// been verified (see [`crate::load_verified`]); this function does not look at signatures.
///
/// This is the strict reading, used by the tool before it signs: anything wrong, news included,
/// is an error.
pub fn parse_and_validate(bytes: &[u8]) -> Result<Catalog, CatalogError> {
    let catalog = parse_catalog(bytes)?;
    validate(&catalog, true)?;
    Ok(catalog)
}

/// The reading the launcher uses ([`crate::load_verified`]): every rule is enforced, except that
/// the `news` list is cosmetic and is cleaned up instead of refusing the catalog. A news item that
/// breaks its rules (or cannot be read) is dropped, so are repeated ids, and the list is cut to
/// [`crate::MAX_NEWS_ITEMS`]. That way a newer tool that changes the news rules, say a longer text,
/// does not make older launchers refuse a catalog that they could still install apps from.
/// Dropping only removes signed content and opens nothing.
pub fn parse_and_validate_for_launcher(bytes: &[u8]) -> Result<Catalog, CatalogError> {
    check_size_and_schema(bytes)?;
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| CatalogError::BadJson(e.to_string()))?;
    let raw_news = value.as_object_mut().and_then(|o| o.remove("news"));
    let mut catalog: Catalog =
        serde_json::from_value(value).map_err(|e| CatalogError::BadJson(e.to_string()))?;
    validate(&catalog, false)?;
    if let Some(serde_json::Value::Array(items)) = raw_news {
        catalog.news = clean_news(items, &catalog);
    }
    Ok(catalog)
}

fn check_size_and_schema(bytes: &[u8]) -> Result<(), CatalogError> {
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
    Ok(())
}

fn parse_catalog(bytes: &[u8]) -> Result<Catalog, CatalogError> {
    check_size_and_schema(bytes)?;
    serde_json::from_slice(bytes).map_err(|e| CatalogError::BadJson(e.to_string()))
}

/// The news items that are readable and valid, the first of each id, at most [`MAX_NEWS_ITEMS`].
fn clean_news(items: Vec<serde_json::Value>, c: &Catalog) -> Vec<NewsItem> {
    let app_ids: HashSet<&str> = c.apps.iter().map(|a| a.id.as_str()).collect();
    let mut ids = HashSet::new();
    let mut kept = Vec::new();
    for raw in items {
        let Ok(item) = serde_json::from_value::<NewsItem>(raw) else {
            continue;
        };
        if validate_news_item(&item, c.generated_at, &app_ids).is_err()
            || !ids.insert(item.id.clone())
        {
            continue;
        }
        kept.push(item);
        if kept.len() == MAX_NEWS_ITEMS {
            break;
        }
    }
    kept
}

fn invalid(field: &str, reason: impl Into<String>) -> CatalogError {
    CatalogError::Invalid {
        field: field.to_string(),
        reason: reason.into(),
    }
}

/// `check_news` is false when the launcher cleans the news list itself.
fn validate(c: &Catalog, check_news: bool) -> Result<(), CatalogError> {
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
    // A catalog is generated from the clock of the build, and its `seq` follows that clock (at
    // least once a second). A `seq` far above the generation time would, once seen, make every
    // catalog after it look like a rollback, and the reserve key could not undo that.
    let ceiling = u64::try_from(c.generated_at.as_second())
        .unwrap_or(0)
        .saturating_add(MAX_SEQ_AHEAD_SECONDS);
    if c.seq > ceiling {
        return Err(invalid(
            "seq",
            "is far above the time the catalog was generated",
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
    if check_news {
        validate_news_list(c, &seen)?;
    }
    Ok(())
}

fn validate_app(app: &AppEntry) -> Result<(), CatalogError> {
    let id = app.id.as_str();
    let app_invalid = |field: &str, reason: &str| invalid(field, format!("app {id}: {reason}"));

    if app.name.trim().is_empty() {
        return Err(app_invalid("name", "must not be empty"));
    }
    let who = format!("app {id}");
    localized("summary", &app.summary, &who)?;
    localized("description", &app.description, &who)?;

    check_url("icon_url", &app.icon_url, ASSET_HOST, id)?;
    check_url("homepage", &app.homepage, ASSET_HOST, id)?;
    for screenshot in &app.screenshots {
        check_url("screenshots.url", &screenshot.url, ASSET_HOST, id)?;
        localized("screenshots.alt", &screenshot.alt, &who)?;
    }
    if let Some(illustration) = &app.illustration {
        check_illustration(illustration, &format!("app {id}"))?;
    }
    check_url("latest_json_url", &app.latest_json_url, RELEASE_HOST, id)?;
    if !is_app_release_path(app.latest_json_url.path()) {
        return Err(app_invalid(
            "latest_json_url",
            "must be a release of one of the app repositories (APP_RELEASE_REPOS)",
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

    let mut feature_ids = HashSet::new();
    for feature in &app.features {
        if AppId::new(feature.id.as_str()).is_err() {
            return Err(app_invalid(
                "features.id",
                "a feature id is 1 to 40 characters of a-z, 0-9 and -",
            ));
        }
        if !feature_ids.insert(feature.id.as_str()) {
            return Err(app_invalid("features.id", "is listed twice"));
        }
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

/// Whether the path is `/<account>/<repository>/releases/<something>` with the account of the
/// apps and a repository on [`APP_RELEASE_REPOS`], compared exactly (case and all).
fn is_app_release_path(path: &str) -> bool {
    let mut parts = path.split('/');
    let (Some(""), Some(account), Some(repo), Some("releases"), Some(first)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    account == APP_RELEASE_ACCOUNT && APP_RELEASE_REPOS.contains(&repo) && !first.is_empty()
}

/// Both languages filled in: something other than white space and blank-looking characters.
fn localized(field: &str, text: &Localized, who: &str) -> Result<(), CatalogError> {
    for (lang, value) in [("en", &text.en), ("nb", &text.nb)] {
        if value.chars().all(is_blank) {
            return Err(invalid(
                &format!("{field}.{lang}"),
                format!("{who}: the {lang} text must not be empty"),
            ));
        }
    }
    Ok(())
}

/// White space, and the characters that draw nothing but are not white space: the Hangul fillers
/// and the blank braille pattern.
fn is_blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{2800}'
        )
}

/// The most characters of the title of a news item.
const NEWS_TITLE_MAX_CHARS: usize = 60;
/// The most characters of the text of a news item.
const NEWS_TEXT_MAX_CHARS: usize = 160;
/// The most characters of the app name of a news item.
const NEWS_APP_NAME_MAX_CHARS: usize = 40;

/// The news items: at most [`MAX_NEWS_ITEMS`], unique ids, and each one valid. `app_ids` are the
/// ids of the entries in `apps`.
fn validate_news_list(c: &Catalog, app_ids: &HashSet<&str>) -> Result<(), CatalogError> {
    if c.news.len() > MAX_NEWS_ITEMS {
        return Err(invalid(
            "news",
            format!(
                "has {} items, at most {MAX_NEWS_ITEMS} are allowed",
                c.news.len()
            ),
        ));
    }
    let mut ids = HashSet::new();
    for item in &c.news {
        if !ids.insert(item.id.as_str()) {
            return Err(invalid("news.id", format!("{:?} is listed twice", item.id)));
        }
        validate_news_item(item, c.generated_at, app_ids)?;
    }
    Ok(())
}

/// Checks one news item against the rules of the format, as [`parse_and_validate`] would: the
/// tool uses it on the items it makes from releases, to leave out one that cannot be signed.
/// `app_ids` are the ids of the apps of the catalog it is going into, and `generated_at` is the
/// time of that catalog.
pub fn check_news_item(
    item: &NewsItem,
    generated_at: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<(), CatalogError> {
    validate_news_item(item, generated_at, app_ids)
}

fn validate_news_item(
    item: &NewsItem,
    generated_at: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<(), CatalogError> {
    let who = format!("news {}", item.id);
    if AppId::new(item.id.as_str()).is_err() {
        return Err(invalid(
            "news.id",
            format!("{:?} is not 1 to 40 characters of a-z, 0-9 and -", item.id),
        ));
    }
    let name_len = item.app_name.chars().count();
    if item.app_name.chars().all(is_blank)
        || item.app_name.trim() != item.app_name
        || name_len > NEWS_APP_NAME_MAX_CHARS
        || has_hidden_characters(&item.app_name)
    {
        return Err(invalid(
            "news.app_name",
            format!(
                "{who}: must be 1 to {NEWS_APP_NAME_MAX_CHARS} characters, without a space at either end and without control or invisible characters"
            ),
        ));
    }
    if let Some(app_id) = &item.app_id {
        if !app_ids.contains(app_id.as_str()) {
            return Err(invalid(
                "news.app_id",
                format!("{who}: there is no app {app_id} in the catalog"),
            ));
        }
    }
    if item.app_id.is_some() && item.link.is_some() {
        return Err(invalid(
            "news.link",
            format!("{who}: an item has either an app_id or a link, not both"),
        ));
    }
    news_text("news.title", &item.title, NEWS_TITLE_MAX_CHARS, &who)?;
    news_text("news.text", &item.text, NEWS_TEXT_MAX_CHARS, &who)?;
    if item.published_at > generated_at {
        return Err(invalid(
            "news.published_at",
            format!("{who}: must not be after generated_at"),
        ));
    }
    if let Some(illustration) = &item.illustration {
        check_illustration(illustration, &who)?;
    }
    if let Some(link) = &item.link {
        check_url_for("news.link", link, ASSET_HOST, &who)?;
    }
    Ok(())
}

fn check_illustration(illustration: &Illustration, who: &str) -> Result<(), CatalogError> {
    check_url_for("illustration.light", &illustration.light, ASSET_HOST, who)?;
    check_url_for("illustration.dark", &illustration.dark, ASSET_HOST, who)
}

/// Both languages filled in, at most `max` Unicode code points (not bytes), no space at either
/// end, and no control or invisible characters (a news text is one line of plain text). The
/// zero width joiner is allowed, because emoji sequences need it.
fn news_text(field: &str, text: &Localized, max: usize, who: &str) -> Result<(), CatalogError> {
    localized(field, text, who)?;
    for (lang, value) in [("en", &text.en), ("nb", &text.nb)] {
        let name = format!("{field}.{lang}");
        if value.chars().count() > max {
            return Err(invalid(
                &name,
                format!("{who}: the {lang} text is longer than {max} characters"),
            ));
        }
        if value.trim() != value {
            return Err(invalid(
                &name,
                format!("{who}: the {lang} text must not start or end with a space"),
            ));
        }
        if value
            .chars()
            .any(|c| c.is_control() || (c != '\u{200D}' && is_hidden_format(c)))
        {
            return Err(invalid(
                &name,
                format!("{who}: the {lang} text must not contain control or invisible characters"),
            ));
        }
    }
    Ok(())
}

/// https, the given host exactly, no credentials, no port, and a path that cannot climb out of
/// where it starts.
fn check_url(field: &str, url: &Url, host: &str, id: &str) -> Result<(), CatalogError> {
    check_url_for(field, url, host, &format!("app {id}"))
}

/// [`check_url`] for something that is not an app: `who` names it in the message.
fn check_url_for(field: &str, url: &Url, host: &str, who: &str) -> Result<(), CatalogError> {
    let bad = |reason: &str| invalid(field, format!("{who}: {reason}"));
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
    // The parser already resolves `..` segments. No address in a catalog needs a percent
    // escape, and refusing every one means that no step later on can decode (or decode twice)
    // into a traversal.
    let path = url.path();
    if path.contains('%') || path.contains("..") {
        return Err(bad("must not contain escapes or relative path parts"));
    }
    Ok(())
}

fn validate_windows(w: &WindowsTarget, id: &str) -> Result<(), CatalogError> {
    let bad = |field: &str, reason: &str| invalid(field, format!("app {id}: {reason}"));
    if w.display_name.trim().is_empty()
        || w.display_name.contains('\\')
        || w.display_name.trim() != w.display_name
        || has_hidden_characters(&w.display_name)
    {
        return Err(bad(
            "display_name",
            "must not be empty, padded with spaces, or contain a backslash or invisible characters",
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
    if !is_bundle_id(&m.bundle_id) {
        return Err(bad(
            "bundle_id",
            "must be dot-separated parts of letters, digits and dashes, none empty or starting with a dash",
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

/// A reverse-DNS name: parts separated by dots, each of letters, digits and dashes, none empty
/// and none starting with a dash (so it can never be read as an option by a command that gets it
/// as an argument).
fn is_bundle_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && id.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A name that stays inside the folder it is joined to: ends in `ext` (any case) with something
/// before it; has no separators, no drive or stream colon, no `..`, no characters that Windows
/// refuses, no control or invisible characters (a right-to-left override can make `exe.fdp`
/// read as `pdf.exe`), does not start or end its stem with a space or a dot, and is not a
/// Windows device name (`CON`, `NUL`, `COM1`, ... with or without an extension).
fn is_plain_file_name(name: &str, ext: &str) -> bool {
    if name.is_empty() || name.len() > 255 || name.len() <= ext.len() {
        return false;
    }
    let tail_start = name.len() - ext.len();
    let Some(tail) = name.get(tail_start..) else {
        return false;
    };
    if !tail.eq_ignore_ascii_case(ext) || name.contains("..") {
        return false;
    }
    if has_hidden_characters(name)
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return false;
    }
    let stem = &name[..tail_start];
    if stem.starts_with([' ', '.']) || stem.ends_with([' ', '.']) {
        return false;
    }
    !is_device_name(stem)
}

/// The names Windows reserves for devices. They are reserved with any extension and in any case
/// (`con.txt`, `Nul.exe`), and trailing spaces do not help.
fn is_device_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = base.to_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(number) = upper.strip_prefix(prefix) {
            // The digits 1 to 9, and the superscript digits Windows also treats as numbers.
            if matches!(
                number,
                "1" | "2"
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
            ) {
                return true;
            }
        }
    }
    false
}

/// Control characters, line and paragraph separators, and the Unicode "format" characters
/// (category Cf: zero-width characters, bidirectional overrides and isolates, the soft hyphen,
/// byte order mark, tag characters). They are invisible, so a name with one looks like another.
fn has_hidden_characters(text: &str) -> bool {
    text.chars().any(|c| c.is_control() || is_hidden_format(c))
}

/// Whether the character is one of the invisible "format" characters that the rules refuse in
/// names and news texts (zero width characters, bidirectional controls, the soft hyphen, the byte
/// order mark, tag characters). The tool uses it to take them out of text it makes itself.
pub fn is_hidden_format(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

#[cfg(test)]
mod tests {
    use super::{is_bundle_id, is_plain_file_name};

    #[test]
    fn plain_file_names() {
        assert!(is_plain_file_name("Nimble Newt.app", ".app"));
        assert!(is_plain_file_name("nimble-newt.exe", ".exe"));
        assert!(is_plain_file_name("App.EXE", ".exe"));
        assert!(!is_plain_file_name(".exe", ".exe"));
        assert!(!is_plain_file_name("é", ".exe"));
        assert!(!is_plain_file_name("aé", ".exe"));
    }

    #[test]
    fn device_names_are_refused_in_any_form() {
        for name in [
            "CON.exe",
            "con.exe",
            "Nul.exe",
            "AUX.exe",
            "PRN.exe",
            "COM1.exe",
            "com9.exe",
            "LPT1.exe",
            "lpt9.exe",
            "COM\u{b9}.exe",
            "CON .exe",
            "con.txt.exe",
            "CONIN$.exe",
        ] {
            assert!(!is_plain_file_name(name, ".exe"), "{name}");
        }
        for name in [
            "COM0.exe",
            "COM10.exe",
            "console.exe",
            "icon.exe",
            "LPT.exe",
            "nul-x.exe",
        ] {
            assert!(is_plain_file_name(name, ".exe"), "{name}");
        }
    }

    #[test]
    fn spaces_dots_and_invisible_characters_are_refused() {
        for name in [
            "app .exe",
            " app.exe",
            ".app.exe",
            "app..exe",
            "a\u{202e}fdp.exe",
            "a\u{200b}b.exe",
            "a\u{feff}b.exe",
            "a\u{ad}b.exe",
            "a\u{2028}b.exe",
            "a\u{e0041}b.exe",
        ] {
            assert!(!is_plain_file_name(name, ".exe"), "{name:?}");
        }
        assert!(is_plain_file_name("a.b.exe", ".exe"));
    }

    #[test]
    fn bundle_ids() {
        assert!(is_bundle_id("net.opland.nimblenewt"));
        assert!(is_bundle_id("net.opland.nimble-newt"));
        assert!(is_bundle_id("a"));
        for id in [
            "",
            "-a",
            "net.-a",
            "net..opland",
            ".net",
            "net.",
            "a b",
            "é.a",
            "-b",
        ] {
            assert!(!is_bundle_id(id), "{id:?}");
        }
    }
}
