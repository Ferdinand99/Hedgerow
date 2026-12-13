use super::*;

/// The notes of Vigilant Vole 0.19.0 as release-please wrote them: the features that come first
/// are for the shared kit, and the one a user would care about is third.
const VOLE_0_19_0: &str = "## [0.19.0](https://github.com/Ferdinand99/Vigilant-Vole/compare/v0.18.1...v0.19.0) (2026-12-12)\n\n\n### ⚠ BREAKING CHANGES\n\n* **kit:** vole-kit now uses jiff 1. Every kit function that takes a jiff type takes the jiff 1 type.\n\n### Features\n\n* **kit:** move vole-kit and Vigilant Vole to jiff 1 ([#124](https://github.com/Ferdinand99/Vigilant-Vole/issues/124)) ([bbded34](https://github.com/Ferdinand99/Vigilant-Vole/commit/bbded341d64ef90fc858389890a6bea956dc339a))\n* **kit:** opt-in side-menu shell for the signed-in pages ([#120](https://github.com/Ferdinand99/Vigilant-Vole/issues/120)) ([b5027dd](https://github.com/Ferdinand99/Vigilant-Vole/commit/b5027dd079970de2ae0173492144c110dfdcda26))\n* the Hedgerow side menu and Ferret-style pages ([#126](https://github.com/Ferdinand99/Vigilant-Vole/issues/126)) ([3ad7695](https://github.com/Ferdinand99/Vigilant-Vole/commit/3ad7695fd43d4e8b6f83a22b0c9cdbf13943a1af))\n\n\n### Bug Fixes\n\n* **deps:** update cookie and url for RUSTSEC-2026-0594 and RUSTSEC-2026-0592 ([#119](https://github.com/Ferdinand99/Vigilant-Vole/issues/119)) ([e606eb7](https://github.com/Ferdinand99/Vigilant-Vole/commit/e606eb7a7354fc77b992da3b1d70ce69321f8eda))\n* **kit:** stop a stranger from holding back a user's sign-in code ([#114](https://github.com/Ferdinand99/Vigilant-Vole/issues/114)) ([22994c4](https://github.com/Ferdinand99/Vigilant-Vole/commit/22994c454c149faead9e86d1939c1c785f916fe8))";

const FERRET_0_15_0: &str = "## [0.15.0](https://github.com/Ferdinand99/Faithful-Ferret/compare/v0.14.0...v0.15.0) (2026-12-03)\n\n\n### Features\n\n* share single items between accounts ([#354](https://github.com/Ferdinand99/Faithful-Ferret/issues/354)) ([d866aef](https://github.com/Ferdinand99/Faithful-Ferret/commit/d866aef9f4859cabd84c95a5478471980e116493))\n\n\n### Bug Fixes\n\n* **core:** hold page addresses to 8 KiB as written, so every origin reads again ([#353](https://github.com/Ferdinand99/Faithful-Ferret/issues/353)) ([47c3aef](https://github.com/Ferdinand99/Faithful-Ferret/commit/47c3aef858a9a15e9dae9219e90b1f5106725109))";

const FIXES_ONLY: &str = "## [0.3.1](https://github.com/Ferdinand99/Keen-Kestrel/compare/v0.3.0...v0.3.1) (2026-11-02)\n\n\n### Bug Fixes\n\n* **api:** keep the order of the events ([#12](https://github.com/Ferdinand99/Keen-Kestrel/issues/12)) ([0123abc](https://github.com/Ferdinand99/Keen-Kestrel/commit/0123abcdef0123abcdef0123abcdef0123abcdef))";

#[test]
fn the_first_user_facing_feature_is_taken() {
    assert_eq!(
        feature_text(VOLE_0_19_0).as_deref(),
        Some("The Hedgerow side menu and Ferret-style pages.")
    );
    assert_eq!(
        feature_text(FERRET_0_15_0).as_deref(),
        Some("Share single items between accounts.")
    );
}

#[test]
fn a_body_without_a_user_facing_feature_gives_none() {
    assert_eq!(feature_text(FIXES_ONLY), None);
    assert_eq!(feature_text("Just some words, no sections."), None);
    assert_eq!(feature_text(""), None);
    // Features of a kind that say nothing to a user are all skipped.
    let internal = "### Features\n\n* **deps:** a\n* **ci:** b\n* **kit:** c\n* **build:** d\n* **chore:** e\n* **test:** f\n* **docs:** g\n* **release:** h\n";
    assert_eq!(feature_text(internal), None);
    // The breaking-changes section and the fixes are not features.
    assert_eq!(
        feature_text("### ⚠ BREAKING CHANGES\n\n* a thing\n\n### Bug Fixes\n\n* another thing\n"),
        None
    );
}

#[test]
fn a_scope_that_is_not_internal_is_kept_off_the_text() {
    assert_eq!(
        feature_text("### Features\n\n* **api:** summary endpoint with 30-day uptime ([#95](https://x/95))\n")
            .as_deref(),
        Some("Summary endpoint with 30-day uptime.")
    );
    // The scope is compared in lower case and only as a whole.
    assert_eq!(
        feature_text("### Features\n\n* **Deps:** a\n* **kitchen:** a menu for the kitchen\n")
            .as_deref(),
        Some("A menu for the kitchen.")
    );
}

#[test]
fn a_line_is_cleaned() {
    let text = clean("**ui:** add [the *new* page](https://example.com/x) with `code`  and   spaces ([#1](https://e/1)) ([abc1234](https://e/c/abc1234))");
    // The caller takes the scope off first; this line has none, and `**ui:**` is just markup.
    assert_eq!(
        text.as_deref(),
        Some("Ui: add the new page with code and spaces.")
    );
    assert_eq!(
        clean("already ends with a stop.").as_deref(),
        Some("Already ends with a stop.")
    );
    assert_eq!(clean("é first letter").as_deref(), Some("É first letter."));
    // A line with nothing in it is nothing.
    assert_eq!(clean("  ** `` ([#1](https://e/1))").as_deref(), None);
    // Parentheses that are not references stay.
    assert_eq!(
        clean("fix (really) it ([the doc](https://e/d))").as_deref(),
        Some("Fix (really) it (the doc).")
    );
}

#[test]
fn reference_groups_are_only_the_ones_release_please_writes() {
    assert_eq!(strip_references("a ([#12](u)) b"), "a b");
    assert_eq!(strip_references("a ([abcdef0](u))"), "a");
    assert_eq!(
        strip_references("a ([abcdef](u))"),
        "a ([abcdef](u))",
        "six digits is no hash"
    );
    assert_eq!(strip_references("a ([words](u))"), "a ([words](u))");
    assert_eq!(
        strip_references("a ([#12](u)"),
        "a ([#12](u)",
        "a group that is not closed stays"
    );
}

#[test]
fn control_characters_are_dropped() {
    assert_eq!(clean("a\u{0}b\u{1b}c\td").as_deref(), Some("Abc d."));
}

#[test]
fn a_long_text_is_cut_at_a_word_with_an_ellipsis() {
    let long = "word ".repeat(60);
    let text = clean(&long).unwrap();
    assert!(text.ends_with('…'));
    assert!(
        text.chars().count() <= TEXT_MAX_CHARS,
        "{}",
        text.chars().count()
    );
    assert!(text.trim_end_matches('…').ends_with("word"), "{text}");
    // Exactly at the limit: 159 characters and a full stop fit, 160 do not.
    let fits = "a".repeat(TEXT_MAX_CHARS - 1);
    let text = clean(&fits).unwrap();
    assert_eq!(text.chars().count(), TEXT_MAX_CHARS);
    assert!(text.ends_with('.'));
    let too_long = "a".repeat(TEXT_MAX_CHARS);
    let text = clean(&too_long).unwrap();
    assert_eq!(text.chars().count(), TEXT_MAX_CHARS);
    assert!(text.ends_with('…'));
    // Cut in the middle of a word with no earlier space: cut in the word.
    assert!(clean(&"b".repeat(400)).unwrap().chars().count() <= TEXT_MAX_CHARS);
    // Counted in code points, not bytes.
    let text = clean(&"é".repeat(400)).unwrap();
    assert_eq!(text.chars().count(), TEXT_MAX_CHARS);
}

fn release(tag: &str, draft: bool, prerelease: bool, published: Option<&str>) -> Release {
    Release {
        tag_name: tag.to_string(),
        draft,
        prerelease,
        published_at: published.map(String::from),
        body: None,
    }
}

#[test]
fn only_plain_versions_with_the_prefix_count() {
    let releases = [
        release(
            "vole-kit-v0.11.0",
            false,
            false,
            Some("2026-12-12T14:28:49Z"),
        ),
        release(
            "extension-v0.4.0",
            false,
            false,
            Some("2026-12-12T14:20:00Z"),
        ),
        release("v0.20.0-rc.1", false, false, Some("2026-12-12T14:10:00Z")),
        release("v0.20.0", false, true, Some("2026-12-12T14:09:00Z")),
        release("v0.21.0", true, false, Some("2026-12-12T14:08:00Z")),
        release("v1.2", false, false, Some("2026-12-12T14:07:00Z")),
        release("v1.2.3.4", false, false, Some("2026-12-12T14:06:00Z")),
        release("v0.19.0", false, false, Some("2026-12-12T14:04:32Z")),
        release("v0.18.1", false, false, Some("2026-11-19T19:08:24Z")),
    ];
    let (version, release) = newest_release(&releases, "v").unwrap();
    assert_eq!(version, Version::new(0, 19, 0));
    assert_eq!(release.tag_name, "v0.19.0");
    // Another prefix finds the other stream.
    let (version, _) = newest_release(&releases, "vole-kit-v").unwrap();
    assert_eq!(version, Version::new(0, 11, 0));
    // An empty prefix takes bare versions only.
    assert!(newest_release(&releases, "").is_none());
    assert!(newest_release(&releases, "w").is_none());
    assert!(newest_release(&[], "v").is_none());
}

#[test]
fn the_newest_is_by_publication_time_then_version() {
    let releases = [
        release("v0.9.0", false, false, Some("2026-12-01T00:00:00Z")),
        release("v0.10.0", false, false, Some("2026-12-01T00:00:00Z")),
        release("v0.8.0", false, false, Some("2026-11-01T00:00:00Z")),
        release("v0.11.0", false, false, None),
    ];
    let (version, _) = newest_release(&releases, "v").unwrap();
    assert_eq!(version, Version::new(0, 10, 0));
}

#[test]
fn item_ids_follow_the_version_and_fit() {
    assert_eq!(
        item_id("vigilant-vole", &Version::new(0, 19, 0)),
        "vigilant-vole-0-19-0"
    );
    let long = "a-very-long-source-name-that-goes-on-and-on-and-on";
    let id = item_id(long, &Version::new(12, 345, 6789));
    assert!(id.len() <= 40, "{id}");
    assert!(id.ends_with("-12-345-6789"));
    assert!(hedgerow_catalog::AppId::new(id.as_str()).is_ok());
    // A cut that ends in a dash does not leave a double dash.
    let id = item_id(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-b",
        &Version::new(1, 2, 3),
    );
    assert!(!id.contains("--"), "{id}");
}

#[test]
fn items_are_sorted_newest_first_and_cut_to_twelve() {
    fn item(id: &str, at: &str) -> NewsItem {
        NewsItem {
            id: id.to_string(),
            app_name: "A".into(),
            app_id: None,
            title: Localized {
                en: "t".into(),
                nb: "t".into(),
            },
            text: Localized {
                en: "t".into(),
                nb: "t".into(),
            },
            published_at: at.parse().unwrap(),
            illustration: None,
            link: None,
        }
    }
    let mut items: Vec<NewsItem> = (0..15)
        .map(|i| {
            item(
                &format!("n-{i:02}"),
                &format!("2026-12-{:02}T00:00:00Z", i + 1),
            )
        })
        .collect();
    items.push(item("a-tie", "2026-12-15T00:00:00Z"));
    items.push(item("b-tie", "2026-12-15T00:00:00Z"));
    sort_and_cut(&mut items);
    assert_eq!(items.len(), MAX_NEWS_ITEMS);
    assert_eq!(items[0].id, "a-tie");
    assert_eq!(items[1].id, "b-tie");
    assert_eq!(items[2].id, "n-14");
    assert_eq!(items[11].id, "n-05");
}
