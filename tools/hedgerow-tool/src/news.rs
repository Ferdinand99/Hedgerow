//! News items made from the latest GitHub release of each app.
//!
//! The source file lists `news_sources`: for each, the tool reads the releases of the repository,
//! takes the newest real release (not a draft or a prerelease, and with a tag that is the prefix
//! and a plain `major.minor.patch`), and makes one item for the carousel of the launcher. The text
//! comes from the first user-facing feature in the release notes that release-please writes, or
//! from a hand-written override for that version. The items are made like the ones that are
//! written by hand: they must pass the rules of the format, and the tool signs nothing that does
//! not.
//!
//! What is written by hand is checked first and strictly: every news source, every override and
//! every hand-written item must pass the rules of the format, or the build stops, whatever the
//! releases say. Only what comes from the releases is lenient. A source whose releases cannot be
//! read (the network, a reply that is too large or not what was expected) keeps its item from the
//! previous catalog, when there is one; a source whose release makes an item that breaks a rule is
//! left out. Both are reported on stderr. News is decoration and must not stop the catalog of the
//! apps from being built.

use std::collections::HashSet;

use hedgerow_catalog::{
    check_news_item, is_hidden_format, Illustration, Localized, NewsItem, MAX_NEWS_ITEMS,
};
use jiff::Timestamp;
use semver::Version;
use serde::Deserialize;

use crate::fetch::Fetcher;
use crate::source::{SourceNewsOverride, SourceNewsSource};

/// The scopes of a feature that say nothing to a user of the app.
const INTERNAL_SCOPES: &[&str] = &[
    "deps", "ci", "kit", "build", "chore", "test", "docs", "release",
];
/// The text of an item whose release has no feature a user would care about.
const FALLBACK_EN: &str = "Bug fixes and improvements.";
const FALLBACK_NB: &str = "Feilrettinger og forbedringer.";
/// The longest text of an item (the rule of the format).
const TEXT_MAX_CHARS: usize = 160;

/// The part of a release that the tool reads.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<String>,
    body: Option<String>,
}

/// Everything the news sources make, together with the hand-written `manual` items: newest first
/// and cut to [`MAX_NEWS_ITEMS`]. `app_ids` are the ids of the apps of the catalog and `previous`
/// are the news items of the previous catalog (kept for a source that cannot be read now).
pub async fn build_news(
    fetcher: &Fetcher,
    sources: &[SourceNewsSource],
    overrides: &[SourceNewsOverride],
    manual: Vec<NewsItem>,
    previous: &[NewsItem],
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<Vec<NewsItem>, String> {
    check_hand_written(sources, overrides, &manual, now, app_ids)?;
    let mut taken: HashSet<String> = manual.iter().map(|i| i.id.clone()).collect();
    let mut items = manual;
    for source in sources {
        let made = match news_for_source(fetcher, source, overrides, now, app_ids).await {
            Outcome::Item(item) => *item,
            Outcome::NoRelease => continue,
            Outcome::Rejected(why) => {
                eprintln!("warning: news source {}: {why}; it is left out", source.id);
                continue;
            }
            Outcome::Unreadable(why) => {
                match previous_item(previous, source.id.as_str(), now, app_ids) {
                    Some(old) => {
                        eprintln!(
                            "warning: news source {}: {why}; the item {} of the previous catalog is kept",
                            source.id, old.id
                        );
                        old
                    }
                    None => {
                        eprintln!("warning: news source {}: {why}; it is left out", source.id);
                        continue;
                    }
                }
            }
        };
        if !taken.insert(made.id.clone()) {
            eprintln!(
                "note: news source {}: the item {} is already there; the first one stays",
                source.id, made.id
            );
            continue;
        }
        eprintln!("news {}: ready", made.id);
        items.push(made);
    }
    sort_and_cut(&mut items);
    Ok(items)
}

/// Newest first (the id breaks a tie, so the order is the same every time), at most
/// [`MAX_NEWS_ITEMS`].
fn sort_and_cut(items: &mut Vec<NewsItem>) {
    items.sort_by(|a, b| {
        b.published_at
            .cmp(&a.published_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    items.truncate(MAX_NEWS_ITEMS);
}

/// What is written by hand must be right whatever the releases say: the hand-written items (rules,
/// unique ids, at most [`MAX_NEWS_ITEMS`]), and every source and every override, each tried as an
/// item with placeholder text so that a mistake in `app_name`, `app_id`, `illustration` or `link`,
/// or in the text of an override for a version that is not out yet, stops the build now.
fn check_hand_written(
    sources: &[SourceNewsSource],
    overrides: &[SourceNewsOverride],
    manual: &[NewsItem],
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<(), String> {
    if manual.len() > MAX_NEWS_ITEMS {
        return Err(format!(
            "news has {} items, at most {MAX_NEWS_ITEMS} are allowed",
            manual.len()
        ));
    }
    let mut ids = HashSet::new();
    for item in manual {
        if !ids.insert(item.id.as_str()) {
            return Err(format!("news {:?} is listed twice", item.id));
        }
        check_news_item(item, now, app_ids).map_err(|e| e.to_string())?;
    }
    let placeholder = || Localized {
        en: "x".to_string(),
        nb: "x".to_string(),
    };
    for source in sources {
        let probe = make_item(
            source,
            &Version::new(0, 0, 0),
            placeholder(),
            placeholder(),
            now,
        );
        check_news_item(&probe, now, app_ids)
            .map_err(|e| format!("news_sources {}: {e}", source.id))?;
    }
    for o in overrides {
        let Some(source) = sources.iter().find(|s| s.id == o.source) else {
            continue;
        };
        let (title, text) = (localized(&o.title), localized(&o.text));
        let probe = make_item(source, &o.version, title, text, now);
        check_news_item(&probe, now, app_ids)
            .map_err(|e| format!("news_overrides {} {}: {e}", o.source, o.version))?;
    }
    Ok(())
}

fn localized(l: &crate::source::SourceLocalized) -> Localized {
    Localized {
        en: l.en.clone(),
        nb: l.nb.clone(),
    }
}

/// The item of `source` for this release.
fn make_item(
    source: &SourceNewsSource,
    version: &Version,
    title: Localized,
    text: Localized,
    published_at: Timestamp,
) -> NewsItem {
    NewsItem {
        id: item_id(source.id.as_str(), version),
        app_name: source.app_name.clone(),
        app_id: source.app_id.clone(),
        title,
        text,
        published_at,
        illustration: source.illustration.as_ref().map(|i| Illustration {
            light: i.light.clone(),
            dark: i.dark.clone(),
        }),
        link: source.link.clone(),
    }
}

/// The newest item of the previous catalog that this source made: its id is the source id, a dash
/// and then only digits and dashes (the version). It must still pass the rules, so a catalog that
/// is not as it should be cannot bring an item in.
fn previous_item(
    previous: &[NewsItem],
    source_id: &str,
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Option<NewsItem> {
    let prefix = format!("{source_id}-");
    previous
        .iter()
        .filter(|i| {
            i.id.strip_prefix(&prefix).is_some_and(|rest| {
                !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-')
            })
        })
        .filter(|i| check_news_item(i, now, app_ids).is_ok())
        .max_by(|a, b| a.published_at.cmp(&b.published_at))
        .cloned()
}

/// What a source came to.
enum Outcome {
    Item(Box<NewsItem>),
    /// The repository has no release of the app (no tag with the prefix and a plain version).
    NoRelease,
    /// The releases could not be fetched or read.
    Unreadable(String),
    /// The release makes an item that breaks a rule of the catalog.
    Rejected(String),
}

async fn news_for_source(
    fetcher: &Fetcher,
    source: &SourceNewsSource,
    overrides: &[SourceNewsOverride],
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Outcome {
    let bytes = match fetcher.releases_list(&source.repo).await {
        Ok(bytes) => bytes,
        Err(e) => return Outcome::Unreadable(format!("the releases of {}: {e}", source.repo)),
    };
    let releases: Vec<Release> = match serde_json::from_slice(&bytes) {
        Ok(releases) => releases,
        Err(e) => {
            return Outcome::Unreadable(format!(
                "the releases of {} are not readable: {e}",
                source.repo
            ))
        }
    };
    let Some((version, published_at, release)) = newest_release(&releases, &source.tag_prefix)
    else {
        return Outcome::NoRelease;
    };
    // A release cannot be from the future of the catalog.
    let published_at = published_at.min(now);

    let (title, text) = match overrides
        .iter()
        .find(|o| o.source == source.id && o.version == version)
    {
        Some(o) => (localized(&o.title), localized(&o.text)),
        None => {
            let title = format!("{} {version}", source.app_name);
            let text = release.body.as_deref().and_then(feature_text);
            (
                Localized {
                    en: title.clone(),
                    nb: title,
                },
                match text {
                    Some(t) => Localized {
                        en: t.clone(),
                        nb: t,
                    },
                    None => Localized {
                        en: FALLBACK_EN.to_string(),
                        nb: FALLBACK_NB.to_string(),
                    },
                },
            )
        }
    };
    let item = make_item(source, &version, title, text, published_at);
    match check_news_item(&item, now, app_ids) {
        Ok(()) => Outcome::Item(Box::new(item)),
        Err(e) => Outcome::Rejected(format!(
            "the item for {version} breaks a rule of the catalog: {e}"
        )),
    }
}

/// `major.minor.patch` and nothing else.
fn plain_version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let mut number = || {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let (major, minor, patch) = (number()?, number()?, number()?);
    if parts.next().is_some() {
        return None;
    }
    Some(Version::new(major, minor, patch))
}

/// The newest release that is not a draft or a prerelease and whose tag is `prefix` followed by a
/// plain version. Newest is by `published_at`, then by version.
fn newest_release<'a>(
    releases: &'a [Release],
    prefix: &str,
) -> Option<(Version, Timestamp, &'a Release)> {
    releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let version = plain_version(r.tag_name.strip_prefix(prefix)?)?;
            let when: Timestamp = r.published_at.as_deref()?.parse().ok()?;
            Some((when, version, r))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(when, version, release)| (version, when, release))
}

/// `<source id>-<version with dashes>`, at most 40 characters: the source part is cut if needed.
fn item_id(source: &str, version: &Version) -> String {
    let tail = format!("{}-{}-{}", version.major, version.minor, version.patch);
    let room = 40usize.saturating_sub(tail.len() + 1);
    let head: String = source.chars().take(room).collect();
    format!("{}-{tail}", head.trim_end_matches('-'))
}

/// The text of the first feature in the notes that a user of the app would care about, cleaned for
/// the carousel; `None` when there is none. Only bullets at the left edge count: a nested bullet
/// belongs to the one above it.
fn feature_text(body: &str) -> Option<String> {
    let mut in_features = false;
    for line in body.lines() {
        let line = line.trim_end();
        if line.starts_with('#') {
            in_features =
                line.starts_with("###") && line.trim_start_matches('#').trim() == "Features";
            continue;
        }
        if !in_features {
            continue;
        }
        let Some(bullet) = line.strip_prefix("* ").or_else(|| line.strip_prefix("- ")) else {
            continue;
        };
        let (scope, rest) = split_scope(bullet.trim());
        if scope.is_some_and(|s| INTERNAL_SCOPES.contains(&s.to_ascii_lowercase().as_str())) {
            continue;
        }
        if let Some(text) = clean(rest) {
            return Some(text);
        }
    }
    None
}

/// `**scope:** text` into the scope and the text; without a scope, the whole line.
fn split_scope(bullet: &str) -> (Option<&str>, &str) {
    if let Some(rest) = bullet.strip_prefix("**") {
        if let Some(end) = rest.find(":**") {
            let scope = &rest[..end];
            if !scope.is_empty() && !scope.contains(char::is_whitespace) {
                return (Some(scope), rest[end + 3..].trim_start());
            }
        }
    }
    (None, bullet)
}

/// A line of release notes as a short sentence of plain text: no reference links, markdown, HTML,
/// addresses, emoji shortcodes or invisible characters; a capital first letter and a full stop; at
/// most [`TEXT_MAX_CHARS`] code points (cut at a word with `…`). `None` when no letters are left.
fn clean(line: &str) -> Option<String> {
    // White space of any kind becomes a space. Control characters and the invisible format
    // characters go, except the zero width joiner that emoji sequences need.
    let line: String = line
        .chars()
        .filter_map(|c| {
            if c.is_whitespace() {
                Some(' ')
            } else if c.is_control() || (c != ZWJ && is_hidden_format(c)) {
                None
            } else {
                Some(c)
            }
        })
        .collect();
    let line = strip_references(&line);
    let line = strip_html(&line);
    let line = links_to_labels(&line);
    let line = unwrap_markdown(&line);
    let words: Vec<&str> = line
        .split_whitespace()
        .filter(|w| !is_address(w) && !is_shortcode(w))
        .collect();
    let collapsed = words.join(" ");
    let collapsed = collapsed.trim_end_matches(['.', ' ']).to_string();
    if !collapsed.chars().any(char::is_alphanumeric) {
        return None;
    }
    let mut chars = collapsed.chars();
    let first = chars.next()?;
    let sentence: String = first.to_uppercase().chain(chars).collect();
    // A full stop, unless the text ends in a mark of its own.
    let stop = if sentence.ends_with(['!', '?', '…']) {
        ""
    } else {
        "."
    };
    if sentence.chars().count() + stop.len() <= TEXT_MAX_CHARS {
        return Some(format!("{sentence}{stop}"));
    }
    // Too long: cut at a word, so that the text and the ellipsis fit. Never inside an emoji
    // sequence or between a letter and its accent.
    let all: Vec<char> = sentence.chars().collect();
    let mut end = TEXT_MAX_CHARS - 1;
    if all[end] != ' ' {
        if let Some(space) = all[..end].iter().rposition(|c| *c == ' ') {
            end = space;
        }
    }
    while end > 0 && (continues_cluster(all[end]) || all[end - 1] == ZWJ) {
        end -= 1;
    }
    let cut: String = all[..end].iter().collect();
    let cut = cut.trim_end_matches([' ', ',', ';', ':', '.', '-']);
    if !cut.chars().any(char::is_alphanumeric) {
        return None;
    }
    Some(format!("{cut}…"))
}

const ZWJ: char = '\u{200D}';

/// A character that belongs to the one before it: a joiner, a variation selector, a combining
/// accent or a skin tone.
fn continues_cluster(c: char) -> bool {
    matches!(c, '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{0300}'..='\u{036F}' | '\u{1F3FB}'..='\u{1F3FF}')
}

/// Removes the groups that release-please puts after a line: `([#123](url))` for the pull
/// request or issue and `([abcdef0](url))` for the commit.
fn strip_references(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("([") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match reference_group_len(after) {
            Some(len) => {
                // The group and the space in front of it go.
                while out.ends_with(' ') {
                    out.pop();
                }
                rest = &after[len..];
            }
            None => {
                out.push_str("([");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// After `([`: the length of `label](url))` when the label is `#digits` or a commit hash.
fn reference_group_len(after: &str) -> Option<usize> {
    let label_end = after.find(']')?;
    let label = &after[..label_end];
    let is_number = label
        .strip_prefix('#')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let is_hash = (7..=40).contains(&label.len()) && label.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_number && !is_hash {
        return None;
    }
    let rest = after[label_end..].strip_prefix("](")?;
    let url_end = rest.find(')')?;
    rest[url_end..]
        .starts_with("))")
        .then_some(label_end + 2 + url_end + 2)
}

/// Removes HTML tags and autolinks (`<br>`, `<img src="x">`, `</details>`, `<https://x>`): a `<`
/// followed by a letter, `/` or `!`, up to the next `>`. A `<` that is not the start of a tag, as in
/// `a < b`, stays.
fn strip_html(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let is_tag = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!');
        match (is_tag, after.find('>')) {
            (true, Some(end)) => rest = &after[end + 1..],
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `[label](url)` becomes `label`, and `![alt](url)` (an image) goes. The address may hold
/// parentheses in pairs.
fn links_to_labels(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find('[') {
        let is_image = rest[..start].ends_with('!');
        out.push_str(&rest[..start - usize::from(is_image)]);
        let after = &rest[start + 1..];
        let link = after.find(']').and_then(|end| {
            let tail = after[end + 1..].strip_prefix('(')?;
            let close = closing_paren(tail)?;
            Some((&after[..end], end + 1 + 1 + close + 1))
        });
        match link {
            Some((label, used)) => {
                if !is_image {
                    out.push_str(label);
                }
                rest = &after[used..];
            }
            None => {
                if is_image {
                    out.push('!');
                }
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The position of the `)` that closes an address (the text after the opening `(`), counting
/// pairs of parentheses inside it.
fn closing_paren(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(i),
            ')' => depth -= 1,
            c if c.is_whitespace() => return None,
            _ => {}
        }
    }
    None
}

/// Takes the markdown marks off: backticks and asterisks, `~~` and `__`, an underscore that
/// opens or closes emphasis (one inside a word, as in `snake_case`, stays), and the backslash of
/// an escape (the escaped mark stays).
fn unwrap_markdown(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '`' | '*' => {}
            '~' if next == Some('~') => i += 1,
            '_' if next == Some('_') => i += 1,
            '_' => {
                let before = i.checked_sub(1).map(|j| chars[j]);
                let inside_word = before.is_some_and(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric);
                if inside_word {
                    out.push('_');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// A bare address, possibly with a bracket or quote in front of it.
fn is_address(word: &str) -> bool {
    let word = word.trim_start_matches(['(', '[', '"', '\'']);
    word.starts_with("http://") || word.starts_with("https://")
}

/// `:sparkles:`, with a mark after it at most.
fn is_shortcode(word: &str) -> bool {
    let word = word.trim_end_matches(['.', ',', ';', '!', '?']);
    word.strip_prefix(':')
        .and_then(|w| w.strip_suffix(':'))
        .is_some_and(|name| {
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'+' | b'-')
                })
        })
}

#[cfg(test)]
mod tests;
