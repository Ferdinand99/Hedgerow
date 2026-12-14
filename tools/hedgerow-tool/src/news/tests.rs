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
    let (version, when, release) = newest_release(&releases, "v").unwrap();
    assert_eq!(when.to_string(), "2026-12-12T14:04:32Z");
    assert_eq!(version, Version::new(0, 19, 0));
    assert_eq!(release.tag_name, "v0.19.0");
    // Another prefix finds the other stream.
    let (version, _, _) = newest_release(&releases, "vole-kit-v").unwrap();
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
    let (version, _, _) = newest_release(&releases, "v").unwrap();
    assert_eq!(version, Version::new(0, 10, 0));
}

#[test]
fn item_ids_follow_the_version_and_fit() {
    assert_eq!(
        release_news_id("vigilant-vole", &Version::new(0, 19, 0)),
        "vigilant-vole-0-19-0"
    );
    let long = "a-very-long-source-name-that-goes-on-and-on-and-on";
    let id = release_news_id(long, &Version::new(12, 345, 6789));
    assert!(id.len() <= 40, "{id}");
    assert!(id.ends_with("-12-345-6789"));
    assert!(hedgerow_catalog::AppId::new(id.as_str()).is_ok());
    // A cut that ends in a dash does not leave a double dash.
    let id = release_news_id(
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

#[test]
fn invisible_characters_are_removed_and_not_the_reason_to_drop_the_item() {
    // A zero width space, a soft hyphen, a bidirectional override and a byte order mark, as can
    // come with a title pasted from a web page.
    let text = clean("add the\u{200b} new\u{ad} page\u{202e} now\u{feff}").unwrap();
    assert_eq!(text, "Add the new page now.");
    let local = Localized {
        en: text.clone(),
        nb: text,
    };
    let item = NewsItem {
        id: "x-1-0-0".into(),
        app_name: "X".into(),
        app_id: None,
        title: local.clone(),
        text: local,
        published_at: "2026-12-01T00:00:00Z".parse().unwrap(),
        illustration: None,
        link: None,
    };
    let now: Timestamp = "2026-12-13T00:00:00Z".parse().unwrap();
    assert!(check_news_item(&item, now, &HashSet::new()).is_ok());
    // The joiner of an emoji sequence stays.
    assert_eq!(
        clean("a \u{1f9d1}\u{200d}\u{1f4bb} b").as_deref(),
        Some("A \u{1f9d1}\u{200d}\u{1f4bb} b.")
    );
}

#[test]
fn markdown_html_and_addresses_are_taken_out() {
    // An image goes, a link keeps its label.
    assert_eq!(
        clean("show ![a chart](https://e/x.png) and [the docs](https://e/d)").as_deref(),
        Some("Show and the docs.")
    );
    // HTML tags and autolinks.
    assert_eq!(
        clean("a<br>b <img src=\"x\" alt=\"y\"> c <https://e/x> d </details>").as_deref(),
        Some("Ab c d.")
    );
    assert_eq!(
        clean("1 < 2 and 3 > 2").as_deref(),
        Some("1 < 2 and 3 > 2.")
    );
    // Bare addresses.
    assert_eq!(
        clean("see https://example.com/a?b=1 and (https://e/x) now").as_deref(),
        Some("See and now.")
    );
    // Emphasis, deletion and escapes: the marks go, the words stay.
    assert_eq!(
        clean("an _emphasised_ and __strong__ and ~~old~~ word").as_deref(),
        Some("An emphasised and strong and old word.")
    );
    assert_eq!(
        clean("keep snake_case_names").as_deref(),
        Some("Keep snake_case_names.")
    );
    assert_eq!(
        clean("a literal \\_ and \\* mark").as_deref(),
        Some("A literal _ and * mark.")
    );
    // Emoji shortcodes.
    assert_eq!(
        clean(":sparkles: shiny things :tada:").as_deref(),
        Some("Shiny things.")
    );
    assert_eq!(
        clean("at 10:30:45 sharp").as_deref(),
        Some("At 10:30:45 sharp.")
    );
    // A link whose address holds a pair of parentheses leaves no stray one.
    assert_eq!(
        clean("read [the page](https://en.wikipedia.org/wiki/A_(b)) now").as_deref(),
        Some("Read the page now.")
    );
    // A bracket that is not a link stays.
    assert_eq!(
        clean("array[0] and ![x]").as_deref(),
        Some("Array[0] and ![x].")
    );
}

#[test]
fn a_full_stop_is_not_added_after_another_mark() {
    assert_eq!(clean("faster!").as_deref(), Some("Faster!"));
    assert_eq!(clean("why not?").as_deref(), Some("Why not?"));
    assert_eq!(
        clean("to be continued…").as_deref(),
        Some("To be continued…")
    );
    assert_eq!(clean("wait...").as_deref(), Some("Wait."));
}

#[test]
fn only_bullets_at_the_left_edge_count() {
    let body = "### Features\n\n* **kit:** internal\n  * a nested point of the kit change\n    - another\n* the real feature\n";
    assert_eq!(feature_text(body).as_deref(), Some("The real feature."));
    let only_nested = "### Features\n\n* **kit:** internal\n  * nested\n";
    assert_eq!(feature_text(only_nested), None);
    // Windows line ends.
    assert_eq!(
        feature_text("### Features\r\n\r\n* a feature\r\n").as_deref(),
        Some("A feature.")
    );
}

#[test]
fn a_cut_does_not_split_an_emoji_sequence_or_leave_nothing() {
    let technologist = "\u{1f9d1}\u{200d}\u{1f4bb}";
    for pad in 140..160 {
        let text = clean(&format!(
            "{}{technologist}{technologist} end",
            "a".repeat(pad)
        ))
        .unwrap();
        assert!(text.chars().count() <= TEXT_MAX_CHARS);
        let before_ellipsis: Vec<char> = text.trim_end_matches('…').chars().collect();
        assert_ne!(before_ellipsis.last(), Some(&'\u{200d}'), "{pad}: {text:?}");
    }
    // A line of nothing but marks and then a word is nothing: the caller goes on or falls back.
    assert_eq!(clean(&format!("{}x", "-".repeat(200))), None);
    assert_eq!(
        feature_text(&format!("### Features\n\n* {}x\n", "-".repeat(200))),
        None
    );
}
