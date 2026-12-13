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
//! A source that cannot be read (the network, a body that is not what was expected, an item that
//! breaks a rule) is reported on stderr and left out. News is decoration and must not stop the
//! catalog of the apps from being built. A hand-written override that breaks a rule is a mistake
//! in the source file and does stop the build.

use std::collections::HashSet;

use hedgerow_catalog::{check_news_item, Localized, NewsItem, MAX_NEWS_ITEMS};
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
/// and cut to [`MAX_NEWS_ITEMS`]. `app_ids` are the ids of the apps of the catalog.
pub async fn build_news(
    fetcher: &Fetcher,
    sources: &[SourceNewsSource],
    overrides: &[SourceNewsOverride],
    manual: Vec<NewsItem>,
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<Vec<NewsItem>, String> {
    let mut items = manual;
    let manual_ids: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    for source in sources {
        let made = match news_for_source(fetcher, source, overrides, now, app_ids).await {
            Ok(Some(item)) => item,
            Ok(None) => continue,
            Err(Problem::Skip(why)) => {
                eprintln!("warning: news source {}: {why}; it is left out", source.id);
                continue;
            }
            Err(Problem::Stop(why)) => return Err(format!("news override: {why}")),
        };
        if manual_ids.contains(&made.id) {
            eprintln!(
                "note: news source {}: the item {} is already written by hand; the hand-written one stays",
                source.id, made.id
            );
            continue;
        }
        eprintln!("news {}: made from the release", made.id);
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

enum Problem {
    /// Leave this source out and go on.
    Skip(String),
    /// The source file is wrong; stop.
    Stop(String),
}

async fn news_for_source(
    fetcher: &Fetcher,
    source: &SourceNewsSource,
    overrides: &[SourceNewsOverride],
    now: Timestamp,
    app_ids: &HashSet<&str>,
) -> Result<Option<NewsItem>, Problem> {
    let bytes = fetcher
        .releases_list(&source.repo)
        .await
        .map_err(|e| Problem::Skip(format!("the releases of {}: {e}", source.repo)))?;
    let releases: Vec<Release> = serde_json::from_slice(&bytes).map_err(|e| {
        Problem::Skip(format!(
            "the releases of {} are not readable: {e}",
            source.repo
        ))
    })?;
    let Some((version, release)) = newest_release(&releases, &source.tag_prefix) else {
        return Ok(None);
    };
    let published_at: Timestamp = release
        .published_at
        .as_deref()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| {
            Problem::Skip(format!(
                "release {} has no readable published_at",
                release.tag_name
            ))
        })?;
    // A release cannot be from the future of the catalog.
    let published_at = published_at.min(now);

    let hand_written = overrides
        .iter()
        .find(|o| o.source == source.id && o.version == version);
    let (title, text) = match hand_written {
        Some(o) => (
            Localized {
                en: o.title.en.clone(),
                nb: o.title.nb.clone(),
            },
            Localized {
                en: o.text.en.clone(),
                nb: o.text.nb.clone(),
            },
        ),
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
    let item = NewsItem {
        id: item_id(source.id.as_str(), &version),
        app_name: source.app_name.clone(),
        app_id: source.app_id.clone(),
        title,
        text,
        published_at,
        illustration: source
            .illustration
            .as_ref()
            .map(|i| hedgerow_catalog::Illustration {
                light: i.light.clone(),
                dark: i.dark.clone(),
            }),
        link: source.link.clone(),
    };
    match check_news_item(&item, now, app_ids) {
        Ok(()) => Ok(Some(item)),
        Err(e) if hand_written.is_some() => {
            Err(Problem::Stop(format!("{} {version}: {e}", source.id)))
        }
        Err(e) => Err(Problem::Skip(format!(
            "the item for {version} breaks a rule of the catalog: {e}"
        ))),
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
fn newest_release<'a>(releases: &'a [Release], prefix: &str) -> Option<(Version, &'a Release)> {
    releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let version = plain_version(r.tag_name.strip_prefix(prefix)?)?;
            let when: Timestamp = r.published_at.as_deref()?.parse().ok()?;
            Some((when, version, r))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, version, release)| (version, release))
}

/// `<source id>-<version with dashes>`, at most 40 characters: the source part is cut if needed.
fn item_id(source: &str, version: &Version) -> String {
    let tail = format!("{}-{}-{}", version.major, version.minor, version.patch);
    let room = 40usize.saturating_sub(tail.len() + 1);
    let head: String = source.chars().take(room).collect();
    format!("{}-{tail}", head.trim_end_matches('-'))
}

/// The text of the first feature in the notes that a user of the app would care about, cleaned for
/// the carousel; `None` when there is none.
fn feature_text(body: &str) -> Option<String> {
    let mut in_features = false;
    for line in body.lines() {
        let line = line.trim();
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

/// A line of release notes as a short sentence: no reference links, no markdown, capital first
/// letter and a full stop, at most [`TEXT_MAX_CHARS`] code points (cut at a word with `…`).
fn clean(line: &str) -> Option<String> {
    let line = strip_references(line);
    let line = links_to_labels(&line);
    // White space of any kind becomes a space; other control characters, backticks and
    // asterisks go.
    let plain: String = line
        .chars()
        .filter_map(|c| {
            if c.is_whitespace() {
                Some(' ')
            } else if c.is_control() || matches!(c, '`' | '*') {
                None
            } else {
                Some(c)
            }
        })
        .collect();
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let collapsed = collapsed.trim_end_matches(['.', ' ']).to_string();
    if !collapsed.chars().any(char::is_alphanumeric) {
        return None;
    }
    let mut chars = collapsed.chars();
    let first = chars.next()?;
    let sentence: String = first.to_uppercase().chain(chars).collect();
    if sentence.chars().count() < TEXT_MAX_CHARS {
        return Some(format!("{sentence}."));
    }
    // Too long: cut at a word, so that the text and the ellipsis fit.
    let all: Vec<char> = sentence.chars().collect();
    let mut end = TEXT_MAX_CHARS - 1;
    if all[end] != ' ' {
        if let Some(space) = all[..end].iter().rposition(|c| *c == ' ') {
            end = space;
        }
    }
    let cut: String = all[..end].iter().collect();
    let cut = cut.trim_end_matches([' ', ',', ';', ':', '.', '-']);
    Some(format!("{cut}…"))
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

/// `[label](url)` becomes `label`.
fn links_to_labels(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let link = after.find(']').and_then(|end| {
            let tail = after[end + 1..].strip_prefix('(')?;
            let close = tail.find(')')?;
            Some((&after[..end], end + 1 + 1 + close + 1))
        });
        match link {
            Some((label, used)) => {
                out.push_str(label);
                rest = &after[used..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
