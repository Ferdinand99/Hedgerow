mod support;

use hedgerow_catalog::{
    parse_and_validate, Catalog, CatalogError, License, Theme, APP_RELEASE_ACCOUNT,
    APP_RELEASE_REPOS, MAX_CATALOG_BYTES, MAX_LIFETIME, SCHEMA_VERSION,
};
use serde_json::{json, Value};
use support::*;

fn parse(bytes: &[u8]) -> Result<Catalog, CatalogError> {
    parse_and_validate(bytes)
}

/// The fixture after `change`, expected to be refused for the field `field`.
fn invalid(field: &str, change: impl FnOnce(&mut Value)) {
    match parse(&with(change)) {
        Err(CatalogError::Invalid { field: got, reason }) => {
            assert_eq!(got, field, "wrong field (reason: {reason})");
            assert!(!reason.is_empty());
        }
        other => panic!("expected Invalid for {field}, got {other:?}"),
    }
}

fn app(v: &mut Value) -> &mut Value {
    &mut v["apps"][0]
}

#[test]
fn the_fixture_is_valid() {
    let c = parse(&fixture_bytes()).unwrap();
    assert_eq!(c.schema, SCHEMA_VERSION);
    assert_eq!(c.seq, 1000);
    assert_eq!(c.apps[0].id.as_str(), "nimble-newt");
    assert_eq!(c.apps[0].screenshots[0].theme, Theme::Light);
    assert_eq!(c.apps[0].license, License::Free);
    let illustration = c.apps[0].illustration.as_ref().unwrap();
    assert!(illustration
        .light
        .path()
        .ends_with("-illustration-light.png"));
    assert!(illustration.dark.path().ends_with("-illustration-dark.png"));
    assert!(c.apps[1].illustration.is_none());
    assert_eq!(c.news.len(), 2);
    assert_eq!(c.news[0].id, "nn-new");
    assert_eq!(c.news[0].app_id.as_ref().unwrap().as_str(), "nimble-newt");
    assert_eq!(c.news[0].title.nb, "Noe nytt");
    assert_eq!(c.news[0].published_at.to_string(), "2026-12-10T12:00:00Z");
    let news_art = c.news[0].illustration.as_ref().unwrap();
    assert!(news_art.light.path().ends_with("-illustration-light.png"));
    assert!(news_art.dark.path().ends_with("-illustration-dark.png"));
    assert!(c.news[0].link.is_none());
    // An item about an app that the launcher does not install: no app_id, a link.
    assert_eq!(c.news[1].app_name, "Vigilant Vole");
    assert!(c.news[1].app_id.is_none() && c.news[1].illustration.is_none());
    assert_eq!(
        c.news[1].link.as_ref().unwrap().as_str(),
        "https://hedgerow.tools/Vigilant-Vole/"
    );
    assert!(c.apps[0].platforms.windows_x86_64.is_some());
    assert!(c.apps[0].platforms.darwin_universal.is_some());
    assert!(c.apps[1].platforms.darwin_universal.is_none());
    assert_eq!(
        c.apps[1]
            .platforms
            .windows_x86_64
            .as_ref()
            .unwrap()
            .msix_family
            .as_deref(),
        Some("OplandTechNettverk.PatientPartridge_abcdefghijklmn")
    );
}

#[test]
fn the_limits_are_the_planned_ones() {
    assert_eq!(SCHEMA_VERSION, 1);
    assert_eq!(MAX_CATALOG_BYTES, 1 << 20);
    assert_eq!(MAX_LIFETIME.as_secs(), 30 * 24 * 3600);
    assert_eq!(
        hedgerow_catalog::CATALOG_URL,
        "https://hedgerow.tools/catalog/v1/catalog.json"
    );
    assert_eq!(
        hedgerow_catalog::CATALOG_SIG_URL,
        "https://hedgerow.tools/catalog/v1/catalog.json.sig"
    );
}

#[test]
fn unknown_fields_are_ignored() {
    // The fixture carries unknown fields at the top and in an app.
    assert!(parse(&fixture_bytes()).is_ok());
    let extra = with(|v| {
        app(v)["platforms"]["windows_x86_64"]["next_year"] = json!("x");
        v["apps"][0]["screenshots"][0]["caption"] = json!("x");
    });
    assert!(parse(&extra).is_ok());
}

#[test]
fn license_required_parses() {
    let c = parse(&fixture_bytes()).unwrap();
    assert_eq!(c.apps[1].license, License::Required);
    let c = parse(&with(|v| {
        app(v)["features"][0]["license"] = json!("required")
    }))
    .unwrap();
    assert_eq!(c.apps[0].features[0].license, License::Required);
}

#[test]
fn unknown_license_is_bad_json() {
    assert!(matches!(
        parse(&with(|v| app(v)["license"] = json!("premium"))),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn schema_2_is_unsupported() {
    // Even when the rest of the file has a shape this version does not know.
    let bytes = serde_json::to_vec(&json!({ "schema": 2, "something": "else" })).unwrap();
    assert!(matches!(
        parse(&bytes),
        Err(CatalogError::UnsupportedSchema(2))
    ));
    assert!(matches!(
        parse(&with(|v| v["schema"] = json!(0))),
        Err(CatalogError::UnsupportedSchema(0))
    ));
}

#[test]
fn missing_schema_or_non_json_is_bad_json() {
    assert!(matches!(parse(b"{}"), Err(CatalogError::BadJson(_))));
    assert!(matches!(parse(b"nope"), Err(CatalogError::BadJson(_))));
    assert!(matches!(parse(b""), Err(CatalogError::BadJson(_))));
    assert!(matches!(
        parse(&with(|v| {
            v.as_object_mut().unwrap().remove("apps");
        })),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn duplicate_json_keys_are_refused() {
    let text = String::from_utf8(fixture_bytes()).unwrap();
    let doubled = text.replacen("\"seq\": 1000,", "\"seq\": 1000, \"seq\": 1,", 1);
    assert_ne!(text, doubled);
    assert!(matches!(
        parse(doubled.as_bytes()),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn oversized_input_is_too_large() {
    assert!(matches!(
        parse(&vec![b' '; MAX_CATALOG_BYTES + 1]),
        Err(CatalogError::TooLarge)
    ));
}

#[test]
fn lifetime_over_30_days_is_invalid() {
    invalid("expires_at", |v| {
        v["expires_at"] = json!("2027-01-12T00:00:01Z")
    });
}

#[test]
fn lifetime_of_exactly_30_days_is_valid() {
    assert!(parse(&with(|v| v["expires_at"] = json!("2027-01-12T00:00:00Z"))).is_ok());
}

#[test]
fn expiry_not_after_generation_is_invalid() {
    invalid("expires_at", |v| {
        v["expires_at"] = v["generated_at"].clone()
    });
    invalid("expires_at", |v| {
        v["expires_at"] = json!("2026-12-01T00:00:00Z")
    });
}

#[test]
fn unparsable_time_is_bad_json() {
    assert!(matches!(
        parse(&with(|v| v["generated_at"] = json!("yesterday"))),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn http_url_is_invalid() {
    invalid("latest_json_url", |v| {
        app(v)["latest_json_url"] =
            json!("http://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json")
    });
    invalid("icon_url", |v| {
        app(v)["icon_url"] = json!("http://hedgerow.tools/catalog/v1/icons/x.png")
    });
    invalid("homepage", |v| {
        app(v)["homepage"] = json!("http://hedgerow.tools/x/")
    });
}

#[test]
fn icon_on_foreign_host_is_invalid() {
    invalid("icon_url", |v| {
        app(v)["icon_url"] = json!("https://example.com/icon.png")
    });
}

#[test]
fn look_alike_hosts_are_invalid() {
    for url in [
        "https://hedgerow.tools.evil.example/i.png",
        "https://evilhedgerow.tools/i.png",
        "https://hedgerow.tools@evil.example/i.png",
        "https://evil.example/hedgerow.tools/i.png",
        "https://sub.hedgerow.tools/i.png",
        "https://hedgerow.tools:8443/i.png",
        "https://user:pw@hedgerow.tools/i.png",
        "https://127.0.0.1/i.png",
    ] {
        invalid("icon_url", |v| app(v)["icon_url"] = json!(url));
    }
}

#[test]
fn host_case_and_trailing_dot_are_handled() {
    // The URL parser lowercases the host, so the capital letters are fine ...
    assert!(parse(&with(
        |v| app(v)["icon_url"] = json!("https://HedgeRow.Tools/i.png")
    ))
    .is_ok());
    // ... but a trailing dot is another name.
    invalid("icon_url", |v| {
        app(v)["icon_url"] = json!("https://hedgerow.tools./i.png")
    });
}

#[test]
fn screenshot_on_foreign_host_is_invalid() {
    invalid("screenshots.url", |v| {
        app(v)["screenshots"][0]["url"] = json!("https://example.com/s.png")
    });
}

#[test]
fn latest_json_outside_github_account_is_invalid() {
    for url in [
        "https://github.com/Someone-Else/Nimble-Newt/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99x/Nimble-Newt/releases/latest/download/latest.json",
        "https://github.com/ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/../Evil/Repo/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/%2e%2e/Evil/Repo/latest.json",
        "https://github.com/Ferdinand99/%2E%2E/Evil/Repo/latest.json",
        "https://github.com/Ferdinand99/%252e%252e/Evil/Repo/latest.json",
        "https://github.com/Ferdinand99/a%20b/latest.json",
        "https://github.com//Ferdinand99/x/latest.json",
        "https://github.com/",
        "https://raw.githubusercontent.com/Ferdinand99/Nimble-Newt/main/latest.json",
        "https://github.com.evil.example/Ferdinand99/x/latest.json",
        "https://github.com@evil.example/Ferdinand99/x/latest.json",
        "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1",
    ] {
        invalid("latest_json_url", |v| {
            app(v)["latest_json_url"] = json!(url)
        });
    }
}

#[test]
fn latest_json_must_be_in_an_allowlisted_app_repository() {
    // The hub repository publishes the catalog and the site; it is not an app. The launcher
    // repository is not an app either (its own releases are found by the self-update, not here).
    for url in [
        "https://github.com/Ferdinand99/Ferdinand99.github.io/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/Unknown-App/releases/latest/download/latest.json",
        // The repository name is compared as a whole and exactly.
        "https://github.com/Ferdinand99/nimble-newt/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/Nimble-Newt2/releases/latest/download/latest.json",
        "https://github.com/Ferdinand99/Nimble-Newt.git/releases/latest/download/latest.json",
        // Only the releases of a repository, not its files, pages or archives.
        "https://github.com/Ferdinand99/Nimble-Newt/raw/main/latest.json",
        "https://github.com/Ferdinand99/Nimble-Newt/blob/main/latest.json",
        "https://github.com/Ferdinand99/Nimble-Newt/archive/refs/heads/main.zip",
        "https://github.com/Ferdinand99/Nimble-Newt/releases",
        "https://github.com/Ferdinand99/Nimble-Newt/releases/",
        "https://github.com/Ferdinand99/Nimble-Newt",
        "https://github.com/Ferdinand99/releases/latest/download/latest.json",
    ] {
        invalid("latest_json_url", |v| {
            app(v)["latest_json_url"] = json!(url)
        });
    }
}

#[test]
fn latest_json_of_every_allowlisted_repository_is_valid() {
    assert!(!APP_RELEASE_REPOS.is_empty());
    for repo in APP_RELEASE_REPOS {
        for tail in ["latest/download/latest.json", "download/v1.2.3/latest.json"] {
            let url = format!("https://github.com/{APP_RELEASE_ACCOUNT}/{repo}/releases/{tail}");
            let bytes = with(|v| app(v)["latest_json_url"] = json!(url));
            assert!(parse(&bytes).is_ok(), "{url}");
        }
    }
}

#[test]
fn the_allowlist_is_the_planned_one_and_has_no_hub_or_launcher_repository() {
    assert_eq!(APP_RELEASE_ACCOUNT, "Ferdinand99");
    assert_eq!(APP_RELEASE_REPOS, ["Nimble-Newt", "Patient-Partridge"]);
    for not_an_app in ["Ferdinand99.github.io", "Hedgerow"] {
        assert!(!APP_RELEASE_REPOS.contains(&not_an_app));
    }
}

#[test]
fn min_version_above_latest_is_invalid() {
    invalid("min_version", |v| app(v)["min_version"] = json!("0.9.0"));
}

#[test]
fn min_version_equal_to_latest_is_valid() {
    assert!(parse(&with(|v| app(v)["min_version"] = json!("0.3.0"))).is_ok());
}

#[test]
fn pre_release_ordering_is_semver() {
    // 0.3.0-rc.1 < 0.3.0, so a minimum of 0.3.0 above a latest of 0.3.0-rc.1 is invalid.
    invalid("min_version", |v| {
        app(v)["latest_version"] = json!("0.3.0-rc.1");
        app(v)["min_version"] = json!("0.3.0");
    });
}

#[test]
fn bad_version_is_bad_json() {
    assert!(matches!(
        parse(&with(|v| app(v)["latest_version"] = json!("v1"))),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn duplicate_ids_are_invalid() {
    invalid("id", |v| v["apps"][1]["id"] = v["apps"][0]["id"].clone());
}

#[test]
fn malformed_ids_are_refused() {
    for id in [
        "",
        "Nimble",
        "has space",
        "../x",
        "a/b",
        "x_y",
        "ø",
        &"a".repeat(41),
    ] {
        assert!(
            matches!(
                parse(&with(|v| app(v)["id"] = json!(id))),
                Err(CatalogError::BadJson(_))
            ),
            "{id:?}"
        );
    }
    // The news item of the fixture names the app, so it follows the id.
    for id in ["a".repeat(40), "0-9-a".to_string()] {
        assert!(parse(&with(|v| {
            app(v)["id"] = json!(id);
            item(v, 0)["app_id"] = json!(id);
        }))
        .is_ok());
    }
}

#[test]
fn exe_name_with_path_is_invalid() {
    for name in [
        "..\\evil.exe",
        "sub\\app.exe",
        "sub/app.exe",
        "app.txt",
        "app.exe.bat",
        ".exe",
        "",
        "C:app.exe",
        "app:stream.exe",
        "a..b.exe",
        "app\n.exe",
    ] {
        invalid("exe_name", |v| {
            app(v)["platforms"]["windows_x86_64"]["exe_name"] = json!(name)
        });
    }
}

#[test]
fn app_name_with_traversal_is_invalid() {
    for name in [
        "../Evil.app",
        "..\\Evil.app",
        "a/b.app",
        "Evil.dmg",
        ".app",
        "",
        "a..b.app",
        "Evil.app/",
    ] {
        invalid("app_name", |v| {
            app(v)["platforms"]["darwin_universal"]["app_name"] = json!(name)
        });
    }
}

#[test]
fn bad_bundle_id_is_invalid() {
    for id in ["", "net opland", "net/opland", "net.opland.é", "a;b"] {
        invalid("bundle_id", |v| {
            app(v)["platforms"]["darwin_universal"]["bundle_id"] = json!(id)
        });
    }
}

#[test]
fn bad_display_name_is_invalid() {
    invalid("display_name", |v| {
        app(v)["platforms"]["windows_x86_64"]["display_name"] = json!("")
    });
    invalid("display_name", |v| {
        app(v)["platforms"]["windows_x86_64"]["display_name"] = json!("A\\B")
    });
}

#[test]
fn bad_msix_family_is_invalid() {
    invalid("msix_family", |v| {
        v["apps"][1]["platforms"]["windows_x86_64"]["msix_family"] = json!("a b/c")
    });
    invalid("msix_family", |v| {
        v["apps"][1]["platforms"]["windows_x86_64"]["msix_family"] = json!("")
    });
}

#[test]
fn missing_nb_text_is_invalid() {
    invalid("summary.nb", |v| app(v)["summary"]["nb"] = json!(""));
    invalid("summary.nb", |v| app(v)["summary"]["nb"] = json!("   "));
}

#[test]
fn missing_en_and_description_texts_are_invalid() {
    invalid("summary.en", |v| app(v)["summary"]["en"] = json!(""));
    invalid("description.en", |v| {
        app(v)["description"]["en"] = json!("")
    });
    invalid("description.nb", |v| {
        app(v)["description"]["nb"] = json!("")
    });
    invalid("screenshots.alt.nb", |v| {
        app(v)["screenshots"][0]["alt"]["nb"] = json!("")
    });
}

#[test]
fn empty_name_is_invalid() {
    invalid("name", |v| app(v)["name"] = json!(" "));
}

#[test]
fn a_missing_language_is_bad_json() {
    assert!(matches!(
        parse(&with(|v| {
            app(v)["summary"].as_object_mut().unwrap().remove("nb");
        })),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn bad_update_pubkey_is_invalid() {
    for key in [
        "",
        "REPLACE_WITH_APP_KEY",
        "bm9wZQ==",
        // A minisign key line without the file around it.
        "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
    ] {
        invalid("update_pubkey", |v| app(v)["update_pubkey"] = json!(key));
    }
}

#[test]
fn no_platform_is_invalid() {
    invalid("platforms", |v| app(v)["platforms"] = json!({}));
}

#[test]
fn no_apps_is_valid_but_empty() {
    // The news item of the fixture names an app, so the news goes too.
    assert!(parse(&with(|v| {
        v["apps"] = json!([]);
        v["news"] = json!([]);
    }))
    .unwrap()
    .apps
    .is_empty());
}

#[test]
fn revoked_key_ids_must_look_like_key_ids() {
    for id in ["", "xyz", "123", "0123456789abcdeg", "0123456789ABCDEF0"] {
        invalid("revoked_key_ids", |v| v["revoked_key_ids"] = json!([id]));
    }
    let c = parse(&with(|v| {
        v["revoked_key_ids"] = json!(["0123456789ABCDEF", "fedcba9876543210"])
    }))
    .unwrap();
    assert_eq!(c.revoked_key_ids.len(), 2);
}

#[test]
fn catalog_round_trips_through_json() {
    let c = parse(&fixture_bytes()).unwrap();
    let again = serde_json::to_vec(&c).unwrap();
    let c2 = parse(&again).unwrap();
    assert_eq!(c, c2);
}

#[test]
fn any_percent_escape_in_a_path_is_invalid() {
    for url in [
        "https://hedgerow.tools/i%20x.png",
        "https://hedgerow.tools/%252e%252e/i.png",
        "https://hedgerow.tools/a%41.png",
    ] {
        invalid("icon_url", |v| app(v)["icon_url"] = json!(url));
    }
}

#[test]
fn seq_may_follow_the_generation_time_but_not_run_ahead() {
    let generated: jiff::Timestamp = "2026-12-13T00:00:00Z".parse().unwrap();
    let base = generated.as_second() as u64;
    let week = 7 * 24 * 3600;
    assert!(parse(&with(|v| v["seq"] = base.into())).is_ok());
    assert!(parse(&with(|v| v["seq"] = (base + week).into())).is_ok());
    invalid("seq", |v| v["seq"] = (base + week + 1).into());
    invalid("seq", |v| v["seq"] = u64::MAX.into());
    assert!(parse(&with(|v| v["seq"] = 0.into())).is_ok());
}

#[test]
fn feature_ids_are_checked_and_unique() {
    for id in ["", "../x", "A", "a b", "a\u{0}x", &"a".repeat(41)] {
        invalid("features.id", |v| app(v)["features"][0]["id"] = json!(id));
    }
    invalid("features.id", |v| {
        app(v)["features"] = json!([
            { "id": "sync", "license": "free" },
            { "id": "sync", "license": "required" }
        ])
    });
    assert!(parse(&with(|v| {
        app(v)["features"] = json!([
            { "id": "sync", "license": "free" },
            { "id": "export-2", "license": "required" }
        ])
    }))
    .is_ok());
}

#[test]
fn names_with_hidden_characters_or_device_names_are_invalid() {
    for name in [
        "CON.exe",
        "nul.exe",
        "Com1.exe",
        "LPT9.exe",
        "app .exe",
        " app.exe",
        ".app.exe",
        "a\u{202e}fdp.exe",
        "a\u{200b}b.exe",
    ] {
        invalid("exe_name", |v| {
            app(v)["platforms"]["windows_x86_64"]["exe_name"] = json!(name)
        });
    }
    for name in ["CON.app", "app .app", "a\u{202e}b.app", "a\u{200d}b.app"] {
        invalid("app_name", |v| {
            app(v)["platforms"]["darwin_universal"]["app_name"] = json!(name)
        });
    }
    for name in ["A\nB", "A\u{200b}B", " A", "A ", "A\u{202e}B"] {
        invalid("display_name", |v| {
            app(v)["platforms"]["windows_x86_64"]["display_name"] = json!(name)
        });
    }
}

#[test]
fn bundle_ids_follow_reverse_dns_parts() {
    for id in ["-a", "net.-a", "net..opland", ".net", "net."] {
        invalid("bundle_id", |v| {
            app(v)["platforms"]["darwin_universal"]["bundle_id"] = json!(id)
        });
    }
    assert!(parse(&with(|v| {
        app(v)["platforms"]["darwin_universal"]["bundle_id"] = json!("net.opland.nimble-newt")
    }))
    .is_ok());
}

// ---- illustration and news ----------------------------------------------------------------

#[test]
fn illustration_and_news_are_optional() {
    let c = parse(&with(|v| {
        app(v).as_object_mut().unwrap().remove("illustration");
        v.as_object_mut().unwrap().remove("news");
    }))
    .unwrap();
    assert!(c.apps[0].illustration.is_none() && c.news.is_empty());
}

#[test]
fn absent_illustration_and_news_are_not_written_back() {
    let c = parse(&fixture_bytes()).unwrap();
    let value = serde_json::to_value(&c).unwrap();
    assert!(value["apps"][0].get("illustration").is_some());
    assert!(value["apps"][1].get("illustration").is_none());
    assert!(value.get("news").is_some());
    assert!(value["news"][0].get("link").is_none());
    assert!(value["news"][1].get("app_id").is_none());
    assert!(value["news"][1].get("illustration").is_none());
    let mut bare = c.clone();
    bare.news.clear();
    let value = serde_json::to_value(&bare).unwrap();
    assert!(value.get("news").is_none());
}

#[test]
fn illustration_needs_both_themes() {
    assert!(matches!(
        parse(&with(|v| {
            app(v)["illustration"]
                .as_object_mut()
                .unwrap()
                .remove("dark");
        })),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn illustration_on_foreign_host_is_invalid() {
    invalid("illustration.light", |v| {
        app(v)["illustration"]["light"] = json!("https://example.com/l.png")
    });
    invalid("illustration.dark", |v| {
        app(v)["illustration"]["dark"] = json!("https://example.com/d.png")
    });
}

const BAD_ASSET_URLS: [&str; 6] = [
    "http://hedgerow.tools/i.png",
    "https://hedgerow.tools.evil.example/i.png",
    "https://sub.hedgerow.tools/i.png",
    "https://hedgerow.tools:8443/i.png",
    "https://user:pw@hedgerow.tools/i.png",
    "https://hedgerow.tools/a%2e%2e/i.png",
];

#[test]
fn illustration_follows_the_same_url_rules_as_the_icon() {
    for url in BAD_ASSET_URLS {
        invalid("illustration.light", |v| {
            app(v)["illustration"]["light"] = json!(url)
        });
        invalid("illustration.dark", |v| {
            app(v)["illustration"]["dark"] = json!(url)
        });
    }
}

// ---- the news list ------------------------------------------------------------------------

fn item(v: &mut Value, n: usize) -> &mut Value {
    &mut v["news"][n]
}

#[test]
fn news_illustration_follows_the_url_rules() {
    invalid("illustration.dark", |v| {
        item(v, 0)["illustration"]["dark"] = json!("https://example.com/d.png")
    });
    for url in BAD_ASSET_URLS {
        invalid("illustration.light", |v| {
            item(v, 0)["illustration"]["light"] = json!(url)
        });
    }
}

#[test]
fn news_link_follows_the_url_rules_of_the_homepage() {
    assert!(parse(&with(|v| {
        item(v, 1)["link"] = json!("https://hedgerow.tools/Faithful-Ferret/")
    }))
    .is_ok());
    invalid("news.link", |v| {
        item(v, 1)["link"] = json!("https://example.com/")
    });
    for url in BAD_ASSET_URLS {
        invalid("news.link", |v| item(v, 1)["link"] = json!(url));
    }
}

#[test]
fn news_app_id_must_name_an_app_of_the_catalog() {
    invalid("news.app_id", |v| {
        item(v, 0)["app_id"] = json!("no-such-app")
    });
    assert!(parse(&with(|v| item(v, 0)["app_id"] = json!("patient-partridge"))).is_ok());
    // A string that is not an app id at all is bad JSON, like everywhere else.
    assert!(matches!(
        parse(&with(|v| item(v, 0)["app_id"] = json!("Not An Id"))),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn news_ids_are_plain_and_unique() {
    invalid("news.id", |v| item(v, 1)["id"] = json!("nn-new"));
    for id in ["", "A", "a b", "a_b", "é", &"a".repeat(41)] {
        invalid("news.id", |v| item(v, 0)["id"] = json!(id));
    }
    assert!(parse(&with(|v| item(v, 0)["id"] = json!("a".repeat(40)))).is_ok());
}

#[test]
fn news_has_at_most_12_items() {
    let many = |n: usize| {
        with(|v| {
            let first = item(v, 0).clone();
            let items: Vec<Value> = (0..n)
                .map(|i| {
                    let mut it = first.clone();
                    it["id"] = json!(format!("item-{i}"));
                    it
                })
                .collect();
            v["news"] = json!(items);
        })
    };
    assert_eq!(parse(&many(12)).unwrap().news.len(), 12);
    match parse(&many(13)) {
        Err(CatalogError::Invalid { field, .. }) => assert_eq!(field, "news"),
        other => panic!("expected Invalid for news, got {other:?}"),
    }
}

#[test]
fn news_app_name_is_1_to_40_characters_without_control_characters() {
    assert!(parse(&with(|v| item(v, 1)["app_name"] = json!("a".repeat(40)))).is_ok());
    assert!(parse(&with(
        |v| item(v, 1)["app_name"] = json!("\u{e6}".repeat(40))
    ))
    .is_ok());
    for name in [
        "".to_string(),
        "   ".to_string(),
        "a".repeat(41),
        "Vigilant\nVole".to_string(),
        "Vole\u{202e}".to_string(),
    ] {
        invalid("news.app_name", |v| item(v, 1)["app_name"] = json!(name));
    }
}

#[test]
fn news_title_and_text_must_not_be_empty() {
    for (part, lang) in [
        ("title", "en"),
        ("title", "nb"),
        ("text", "en"),
        ("text", "nb"),
    ] {
        // Empty, white space, and the characters that draw nothing: Hangul fillers and the blank
        // braille pattern.
        for value in [
            "",
            "   ",
            "\u{3164}",
            "\u{115F}\u{1160}",
            "\u{FFA0} \u{2800}",
            "\u{a0}\u{3000}",
        ] {
            invalid(&format!("news.{part}.{lang}"), |v| {
                item(v, 1)[part][lang] = json!(value)
            });
        }
    }
}

#[test]
fn news_title_is_at_most_60_characters_in_both_languages() {
    for lang in ["en", "nb"] {
        let ok = parse(&with(|v| item(v, 0)["title"][lang] = json!("a".repeat(60))));
        assert!(ok.is_ok(), "60 characters are allowed ({lang})");
        invalid(&format!("news.title.{lang}"), |v| {
            item(v, 0)["title"][lang] = json!("a".repeat(61))
        });
    }
}

#[test]
fn news_text_is_at_most_160_characters_in_both_languages() {
    for lang in ["en", "nb"] {
        let ok = parse(&with(|v| item(v, 0)["text"][lang] = json!("a".repeat(160))));
        assert!(ok.is_ok(), "160 characters are allowed ({lang})");
        invalid(&format!("news.text.{lang}"), |v| {
            item(v, 0)["text"][lang] = json!("a".repeat(161))
        });
    }
}

#[test]
fn news_length_counts_characters_not_bytes() {
    // 60 letters of two bytes each is 120 bytes but 60 characters.
    let title = "\u{e6}".repeat(60);
    assert!(parse(&with(|v| item(v, 0)["title"]["nb"] = json!(title))).is_ok());
    let text = "\u{f8}".repeat(160);
    assert!(parse(&with(|v| item(v, 0)["text"]["nb"] = json!(text))).is_ok());
    // One character too many is refused even when it is a single code point of four bytes.
    let title = format!("{}\u{1f33f}", "a".repeat(60));
    invalid("news.title.en", |v| {
        item(v, 0)["title"]["en"] = json!(title)
    });
}

#[test]
fn news_text_must_not_contain_control_or_invisible_characters() {
    for bad in [
        "line\nbreak",
        "tab\there",
        "nul\u{0}",
        "esc\u{1b}[0m",
        "del\u{7f}",
        "c1\u{85}",
        "zero\u{200b}width",
        "bidi\u{202e}text",
    ] {
        invalid("news.title.en", |v| item(v, 0)["title"]["en"] = json!(bad));
        invalid("news.text.nb", |v| item(v, 1)["text"]["nb"] = json!(bad));
    }
}

#[test]
fn news_may_not_be_published_after_the_catalog_was_generated() {
    // generated_at of the fixture is 2026-12-13T00:00:00Z.
    assert!(parse(&with(|v| {
        item(v, 0)["published_at"] = json!("2026-12-13T00:00:00Z")
    }))
    .is_ok());
    invalid("news.published_at", |v| {
        item(v, 0)["published_at"] = json!("2026-12-13T00:00:01Z")
    });
    invalid("news.published_at", |v| {
        item(v, 1)["published_at"] = json!("2027-01-01T00:00:00Z")
    });
}

#[test]
fn news_without_a_valid_time_is_bad_json() {
    assert!(matches!(
        parse(&with(|v| item(v, 0)["published_at"] = json!("yesterday"))),
        Err(CatalogError::BadJson(_))
    ));
    assert!(matches!(
        parse(&with(|v| {
            item(v, 0).as_object_mut().unwrap().remove("published_at");
        })),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn news_may_use_the_zero_width_joiner_for_emoji() {
    // A family and a technologist are emoji sequences joined with U+200D.
    let ok = parse(&with(|v| {
        item(v, 0)["title"]["en"] =
            json!("New \u{1f9d1}\u{200d}\u{1f4bb} and \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}");
        item(v, 0)["text"]["nb"] = json!("Hei \u{1f3f3}\u{fe0f}\u{200d}\u{1f308}");
    }));
    assert!(ok.is_ok(), "{ok:?}");
    // The other invisible characters stay refused, and so is the joiner in a name that is not news.
    invalid("news.title.en", |v| {
        item(v, 0)["title"]["en"] = json!("a\u{200c}b")
    });
    invalid("name", |v| app(v)["name"] = json!(" "));
}

#[test]
fn news_text_and_app_name_may_not_start_or_end_with_a_space() {
    for bad in [" a", "a ", "\u{a0}a", "a\u{3000}"] {
        invalid("news.title.en", |v| item(v, 0)["title"]["en"] = json!(bad));
        invalid("news.text.nb", |v| item(v, 1)["text"]["nb"] = json!(bad));
        invalid("news.app_name", |v| item(v, 1)["app_name"] = json!(bad));
    }
    assert!(parse(&with(|v| item(v, 0)["title"]["en"] = json!("two  words"))).is_ok());
}

#[test]
fn a_news_item_has_an_app_id_or_a_link_not_both() {
    invalid("news.link", |v| {
        item(v, 0)["link"] = json!("https://hedgerow.tools/Nimble-Newt/")
    });
    invalid("news.link", |v| item(v, 1)["app_id"] = json!("nimble-newt"));
}

#[test]
fn licence_identifier_is_optional_and_independent_of_access() {
    assert!(parse(&fixture_bytes()).unwrap().apps[0]
        .license_id
        .is_none());
    let c = parse(&with(|v| app(v)["license_id"] = json!("GPL-3.0-only"))).unwrap();
    assert_eq!(c.apps[0].license_id.as_deref(), Some("GPL-3.0-only"));
    assert_eq!(c.apps[0].license, License::Free);
}
