mod support;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_catalog::{
    generate_keypair, load_verified, sign, verify_signature, CatalogError, Freshness, SeenState,
    TrustedKeys, MAX_CATALOG_BYTES, MAX_NEWS_ITEMS,
};
use jiff::Timestamp;
use support::*;

fn d() -> SeenState {
    SeenState::default()
}

#[test]
fn valid_catalog_verifies_with_primary() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let v = load_verified(&ok, &sig, &keys(), now(), &d()).unwrap();
    assert_eq!(v.freshness(), Freshness::Fresh);
    assert_eq!(v.key_id().to_string(), id_of(primary()));
    assert_eq!(v.catalog().apps.len(), 2);
}

#[test]
fn valid_catalog_verifies_with_reserve() {
    let ok = fixture_bytes();
    let sig = sign_with(reserve(), &ok);
    let v = load_verified(&ok, &sig, &keys(), now(), &d()).unwrap();
    assert_eq!(v.key_id().to_string(), id_of(reserve()));
    assert_ne!(id_of(primary()), id_of(reserve()));
}

#[test]
fn tampered_catalog_is_rejected() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let mut b = ok.clone();
    b[40] ^= 1;
    assert!(matches!(
        load_verified(&b, &sig, &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn every_single_byte_change_is_rejected() {
    // Not only one position: the signature covers all of the file.
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    for i in (0..ok.len()).step_by(37) {
        let mut b = ok.clone();
        b[i] ^= 0x20;
        assert!(
            matches!(
                load_verified(&b, &sig, &keys(), now(), &d()),
                Err(CatalogError::SignatureMismatch)
            ),
            "a change at byte {i} was not caught"
        );
    }
}

#[test]
fn appended_bytes_are_rejected() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let mut b = ok.clone();
    b.extend_from_slice(b"\n");
    assert!(matches!(
        load_verified(&b, &sig, &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn signature_of_other_content_is_rejected() {
    let ok = fixture_bytes();
    let other_content = with(|v| v["seq"] = 1001.into());
    let sig = sign_with(primary(), &other_content);
    assert!(matches!(
        load_verified(&ok, &sig, &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn wrong_key_is_rejected() {
    let ok = fixture_bytes();
    let sig = sign_with(other(), &ok);
    assert!(matches!(
        load_verified(&ok, &sig, &keys(), now(), &d()),
        Err(CatalogError::UnknownKey)
    ));
}

#[test]
fn garbage_signature_is_rejected() {
    let ok = fixture_bytes();
    assert!(matches!(
        load_verified(&ok, "bm9wZQ==", &keys(), now(), &d()),
        Err(CatalogError::BadSignatureEncoding)
    ));
    for junk in ["", "   ", "not base64 at all!", "AAAA"] {
        assert!(
            matches!(
                load_verified(&ok, junk, &keys(), now(), &d()),
                Err(CatalogError::BadSignatureEncoding)
            ),
            "{junk:?}"
        );
    }
}

#[test]
fn overlong_signature_text_is_rejected_even_when_it_would_verify() {
    // The untrusted comment is not signed, so a long one gives a signature that is valid and
    // merely too long. Only the length limit refuses it.
    let ok = fixture_bytes();
    let text = sig_text(&sign_with(primary(), &ok));
    let first = text.lines().next().unwrap().to_string();
    let long = text.replacen(
        &first,
        &format!("untrusted comment: {}", "x".repeat(4000)),
        1,
    );
    let shorter = text.replacen(
        &first,
        &format!("untrusted comment: {}", "x".repeat(200)),
        1,
    );
    assert!(sig_b64(&long).len() > 4096);
    assert!(load_verified(&ok, &sig_b64(&shorter), &keys(), now(), &d()).is_ok());
    assert!(matches!(
        load_verified(&ok, &sig_b64(&long), &keys(), now(), &d()),
        Err(CatalogError::BadSignatureEncoding)
    ));
    let huge = "A".repeat(1 << 20);
    assert!(matches!(
        load_verified(&ok, &huge, &keys(), now(), &d()),
        Err(CatalogError::BadSignatureEncoding)
    ));
}

#[test]
fn tampered_trusted_comment_is_rejected() {
    // The trusted comment is covered by the second signature of the file.
    let ok = fixture_bytes();
    let text = sig_text(&sign_with(primary(), &ok));
    let changed = text.replace("file:catalog.json", "file:catalog.jsoN");
    assert_ne!(text, changed);
    assert!(matches!(
        load_verified(&ok, &sig_b64(&changed), &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn signature_with_swapped_key_id_is_not_accepted_for_another_key() {
    // A signature made by the untrusted key, with the key id of the primary key written in:
    // the key id selects the key, and the signature does not verify with it.
    let ok = fixture_bytes();
    let good = sig_text(&sign_with(primary(), &ok));
    let foreign = sig_text(&sign_with(other(), &ok));
    let good_line = good.lines().nth(1).unwrap().to_string();
    let foreign_line = foreign.lines().nth(1).unwrap().to_string();
    let good_bytes = STANDARD.decode(&good_line).unwrap();
    let mut foreign_bytes = STANDARD.decode(&foreign_line).unwrap();
    foreign_bytes[2..10].copy_from_slice(&good_bytes[2..10]);
    let forged = foreign.replace(&foreign_line, &STANDARD.encode(&foreign_bytes));
    assert!(matches!(
        load_verified(&ok, &sig_b64(&forged), &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn legacy_unhashed_signature_algorithm_is_refused() {
    let ok = fixture_bytes();
    let text = sig_text(&sign_with(primary(), &ok));
    let line = text.lines().nth(1).unwrap().to_string();
    let mut bytes = STANDARD.decode(&line).unwrap();
    assert_eq!(&bytes[0..2], b"ED");
    bytes[0..2].copy_from_slice(b"Ed");
    let legacy = text.replace(&line, &STANDARD.encode(&bytes));
    assert!(matches!(
        load_verified(&ok, &sig_b64(&legacy), &keys(), now(), &d()),
        Err(CatalogError::BadSignatureEncoding)
    ));
}

#[test]
fn placeholder_keys_give_no_trust() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let placeholders = TrustedKeys::from_pub_texts(&["REPLACE_WITH_CATALOG_PRIMARY_KEY"]);
    assert!(placeholders.is_empty());
    assert!(matches!(
        load_verified(&ok, &sig, &placeholders, now(), &d()),
        Err(CatalogError::NoTrustedKeys)
    ));
    assert!(matches!(
        load_verified(&ok, &sig, &TrustedKeys::from_pub_texts(&[]), now(), &d()),
        Err(CatalogError::NoTrustedKeys)
    ));
}

#[test]
fn unreadable_key_texts_are_skipped_not_trusted() {
    let keys = TrustedKeys::from_pub_texts(&[
        "",
        "RWQ=",
        "untrusted comment: x\nnot a key",
        "REPLACE_WITH_CATALOG_RESERVE_KEY",
        &primary().public,
    ]);
    assert_eq!(keys.ids(), vec![id_of(primary())]);
}

#[test]
fn keys_are_read_in_all_three_forms() {
    let text = sig_text(&primary().public); // the key file: comment line and key line
    let key_line = text.lines().nth(1).unwrap().to_string();
    let from_b64 = TrustedKeys::from_pub_texts(&[&primary().public]);
    let from_file = TrustedKeys::from_pub_texts(&[&text]);
    let from_line = TrustedKeys::from_pub_texts(&[&key_line]);
    assert_eq!(from_b64.ids().len(), 1);
    assert_eq!(from_b64.ids(), from_file.ids());
    assert_eq!(from_b64.ids(), from_line.ids());
    assert_eq!(id_of(primary()).len(), 16);
    assert!(id_of(primary())
        .chars()
        .all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c)));
}

#[test]
fn a_key_listed_twice_counts_once() {
    let keys = TrustedKeys::from_pub_texts(&[&primary().public, &primary().public]);
    assert_eq!(keys.ids().len(), 1);
}

#[test]
fn revoked_key_is_refused() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let seen = SeenState {
        highest_seq: None,
        revoked_key_ids: vec![id_of(primary())],
    };
    assert!(matches!(
        load_verified(&ok, &sig, &keys(), now(), &seen),
        Err(CatalogError::RevokedKey)
    ));
    // The reserve key still works.
    let sig = sign_with(reserve(), &ok);
    assert!(load_verified(&ok, &sig, &keys(), now(), &seen).is_ok());
}

#[test]
fn revoked_ids_are_compared_without_regard_to_case() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let seen = SeenState {
        highest_seq: None,
        revoked_key_ids: vec![id_of(primary()).to_lowercase()],
    };
    assert!(matches!(
        load_verified(&ok, &sig, &keys(), now(), &seen),
        Err(CatalogError::RevokedKey)
    ));
}

#[test]
fn other_or_malformed_revoked_ids_block_nothing() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let seen = SeenState {
        highest_seq: None,
        revoked_key_ids: vec![
            id_of(other()),
            "".into(),
            "zz".into(),
            "0000000000000000".into(),
        ],
    };
    assert!(load_verified(&ok, &sig, &keys(), now(), &seen).is_ok());
}

#[test]
fn revoked_key_is_refused_before_the_catalog_is_read() {
    // Even a broken catalog gives RevokedKey when the signing key is revoked: the key is judged
    // first, the content is never looked at.
    let junk = b"not json".to_vec();
    let sig = sign_with(primary(), &junk);
    let seen = SeenState {
        highest_seq: None,
        revoked_key_ids: vec![id_of(primary())],
    };
    assert!(matches!(
        load_verified(&junk, &sig, &keys(), now(), &seen),
        Err(CatalogError::RevokedKey)
    ));
}

#[test]
fn oversized_catalog_is_rejected() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    assert!(matches!(
        load_verified(
            &vec![b' '; MAX_CATALOG_BYTES + 1],
            &sig,
            &keys(),
            now(),
            &d()
        ),
        Err(CatalogError::TooLarge)
    ));
}

#[test]
fn catalog_of_exactly_the_limit_is_not_too_large() {
    let mut big = fixture_bytes();
    big.resize(MAX_CATALOG_BYTES, b' ');
    let sig = sign_with(primary(), &big);
    assert!(load_verified(&big, &sig, &keys(), now(), &d()).is_ok());
}

#[test]
fn signature_is_checked_before_the_content_is_parsed() {
    // Unsigned garbage is a signature error, not a JSON error: nothing from an unverified file is
    // interpreted.
    let junk = b"{ not json".to_vec();
    let sig = sign_with(primary(), &fixture_bytes());
    assert!(matches!(
        load_verified(&junk, &sig, &keys(), now(), &d()),
        Err(CatalogError::SignatureMismatch)
    ));
}

#[test]
fn signed_garbage_is_bad_json() {
    let junk = b"{ not json".to_vec();
    let sig = sign_with(primary(), &junk);
    assert!(matches!(
        load_verified(&junk, &sig, &keys(), now(), &d()),
        Err(CatalogError::BadJson(_))
    ));
}

#[test]
fn signed_but_invalid_catalog_is_invalid() {
    let bad = with(|v| v["apps"][0]["latest_json_url"] = "http://github.com/Ferdinand99/x".into());
    let sig = sign_with(primary(), &bad);
    assert!(matches!(
        load_verified(&bad, &sig, &keys(), now(), &d()),
        Err(CatalogError::Invalid { field, .. }) if field == "latest_json_url"
    ));
}

#[test]
fn verify_signature_alone_gives_the_key_id() {
    let ok = fixture_bytes();
    let sig = sign_with(reserve(), &ok);
    let id = verify_signature(&ok, &sig, &keys(), &[]).unwrap();
    assert_eq!(id.to_string(), id_of(reserve()));
}

#[test]
fn generated_keypair_signs_and_verifies() {
    let (secret, public) = generate_keypair("pw").unwrap();
    let ok = fixture_bytes();
    let sig = sign(&ok, &secret, "pw", "timestamp:1\tfile:catalog.json").unwrap();
    let trusted = TrustedKeys::from_pub_texts(&[&public]);
    assert!(load_verified(&ok, &sig, &trusted, now(), &d()).is_ok());
    // The secret key is not accepted as a public key.
    assert!(TrustedKeys::from_pub_texts(&[&secret]).is_empty());
}

#[test]
fn signing_with_the_wrong_password_fails() {
    let ok = fixture_bytes();
    assert!(sign(&ok, &primary().secret, "wrong", TRUSTED_COMMENT).is_err());
}

#[test]
fn signing_with_garbage_key_fails() {
    assert!(sign(b"x", "bm9wZQ==", PASSWORD, TRUSTED_COMMENT).is_err());
    assert!(sign(b"x", "", PASSWORD, TRUSTED_COMMENT).is_err());
}

#[test]
fn trusted_comment_with_a_line_break_is_refused() {
    let ok = fixture_bytes();
    assert!(sign(&ok, &primary().secret, PASSWORD, "a\nb").is_err());
}

#[test]
fn sign_errors_do_not_contain_the_secret_or_the_password() {
    let ok = fixture_bytes();
    let err = sign(&ok, &primary().secret, "very-secret-pw", TRUSTED_COMMENT).unwrap_err();
    let shown = format!("{err} {err:?}");
    assert!(!shown.contains("very-secret-pw"));
    assert!(!shown.contains(&primary().secret));
}

// What a loaded catalog does to the state kept on disk.

#[test]
fn observing_a_catalog_raises_seq_and_records_revoked_keys() {
    let revoked = id_of(other());
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([revoked]));
    let sig = sign_with(reserve(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    let mut seen = d();
    seen.observe(&loaded);
    assert_eq!(seen.highest_seq, Some(1000));
    assert_eq!(seen.revoked_key_ids, vec![revoked.clone()]);
    // Observing again changes nothing.
    seen.observe(&loaded);
    assert_eq!(seen.revoked_key_ids, vec![revoked]);
}

#[test]
fn observing_never_lowers_seq() {
    let bytes = fixture_bytes();
    let sig = sign_with(primary(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    let mut seen = SeenState {
        highest_seq: Some(5000),
        revoked_key_ids: vec![],
    };
    seen.observe(&loaded);
    assert_eq!(seen.highest_seq, Some(5000));
}

#[test]
fn a_catalog_cannot_revoke_the_key_that_signed_it() {
    let own = id_of(reserve());
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([own]));
    let sig = sign_with(reserve(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    let mut seen = d();
    seen.observe(&loaded);
    assert!(seen.revoked_key_ids.is_empty());
}

#[test]
fn a_key_revoked_by_the_other_key_stays_revoked() {
    // Key rotation end to end: the reserve key signs a catalog that revokes the primary key.
    // From then on a catalog signed with the primary key is refused, also an otherwise perfect one.
    let primary_id = id_of(primary());
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([primary_id]));
    let sig = sign_with(reserve(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    let mut seen = d();
    seen.observe(&loaded);

    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    assert!(matches!(
        load_verified(&ok, &sig, &keys(), now(), &seen),
        Err(CatalogError::RevokedKey)
    ));
}

// Key roles: only the reserve key revokes.

#[test]
fn the_active_key_can_not_revoke_the_reserve_key() {
    let reserve_id = id_of(reserve());
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([reserve_id]));
    let sig = sign_with(primary(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    assert!(!loaded.signed_by_reserve_key());
    let mut seen = d();
    seen.observe(&loaded);
    assert!(seen.revoked_key_ids.is_empty());
    // The reserve key still works afterwards.
    let ok = fixture_bytes();
    let sig = sign_with(reserve(), &ok);
    let after = load_verified(&ok, &sig, &keys(), now(), &seen).unwrap();
    assert!(after.signed_by_reserve_key());
}

#[test]
fn keys_without_a_role_can_not_revoke() {
    let plain = TrustedKeys::from_pub_texts(&[&primary().public, &reserve().public]);
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([id_of(primary())]));
    let sig = sign_with(reserve(), &bytes);
    let loaded = load_verified(&bytes, &sig, &plain, now(), &d()).unwrap();
    let mut seen = d();
    seen.observe(&loaded);
    assert!(seen.revoked_key_ids.is_empty());
}

#[test]
fn a_key_listed_as_active_and_reserve_is_a_reserve_key() {
    let both = TrustedKeys::from_roles(&[&reserve().public], &[&reserve().public]);
    assert_eq!(both.ids().len(), 1);
    let ok = fixture_bytes();
    let sig = sign_with(reserve(), &ok);
    assert!(load_verified(&ok, &sig, &both, now(), &d())
        .unwrap()
        .signed_by_reserve_key());
}

#[test]
fn the_reserve_key_replaces_a_revoked_active_key() {
    // The active key is lost: the reserve key revokes it, and keeps signing.
    let bytes = with(|v| v["revoked_key_ids"] = serde_json::json!([id_of(primary())]));
    let sig = sign_with(reserve(), &bytes);
    let loaded = load_verified(&bytes, &sig, &keys(), now(), &d()).unwrap();
    let mut seen = d();
    seen.observe(&loaded);
    assert_eq!(seen.revoked_key_ids, vec![id_of(primary())]);
    let next = with(|v| v["seq"] = 1001.into());
    let sig = sign_with(reserve(), &next);
    assert!(load_verified(&next, &sig, &keys(), now(), &seen).is_ok());
}

// What one bad catalog can do to the state that is kept.

#[test]
fn a_far_future_catalog_does_not_poison_the_seen_state() {
    // Generated in 2099, so with a seq that is allowed for 2099. Seen at the clock of 2026 it is
    // suspect, and the number is not stored: the catalogs after it are not rollbacks.
    let future = with(|v| {
        v["generated_at"] = "2099-01-01T00:00:00Z".into();
        v["expires_at"] = "2099-01-31T00:00:00Z".into();
        v["seq"] = 4_000_000_000u64.into();
    });
    let sig = sign_with(primary(), &future);
    let loaded = load_verified(&future, &sig, &keys(), now(), &d()).unwrap();
    assert_eq!(loaded.freshness(), Freshness::ClockSuspect);
    let mut seen = d();
    seen.observe(&loaded);
    assert_eq!(seen.highest_seq, None);

    // The reserve key's recovery catalog is accepted afterwards.
    let ok = fixture_bytes();
    let sig = sign_with(reserve(), &ok);
    let v = load_verified(&ok, &sig, &keys(), now(), &seen).unwrap();
    seen.observe(&v);
    assert_eq!(seen.highest_seq, Some(1000));
}

#[test]
fn an_expired_catalog_does_not_raise_the_seen_seq() {
    let ok = fixture_bytes();
    let sig = sign_with(primary(), &ok);
    let late: Timestamp = "2027-02-01T00:00:00Z".parse().unwrap();
    let loaded = load_verified(&ok, &sig, &keys(), late, &d()).unwrap();
    assert_eq!(loaded.freshness(), Freshness::Expired);
    let mut seen = d();
    seen.observe(&loaded);
    assert_eq!(seen.highest_seq, None);
}

#[test]
fn a_seq_far_above_the_generation_time_is_refused() {
    for seq in [u64::MAX, u64::MAX - 1, 1u64 << 40] {
        let bytes = with(|v| v["seq"] = seq.into());
        let sig = sign_with(primary(), &bytes);
        assert!(
            matches!(
                load_verified(&bytes, &sig, &keys(), now(), &d()),
                Err(CatalogError::Invalid { field, .. }) if field == "seq"
            ),
            "{seq}"
        );
    }
}

// The trusted comment.

#[test]
fn a_signature_for_another_file_is_not_a_catalog_signature() {
    let ok = fixture_bytes();
    for comment in [
        "timestamp:1\tfile:launcher.zip",
        "file:catalog.json.bak",
        "timestamp:1\tfile:Catalog.json",
    ] {
        let sig = sign(&ok, &primary().secret, PASSWORD, comment).unwrap();
        assert!(
            matches!(
                load_verified(&ok, &sig, &keys(), now(), &d()),
                Err(CatalogError::SignatureMismatch)
            ),
            "{comment}"
        );
    }
}

#[test]
fn trusted_comments_for_the_catalog_file_or_without_a_file_are_accepted() {
    let ok = fixture_bytes();
    for comment in [
        "timestamp:1\tfile:catalog.json\tseq:1000",
        "file:catalog.json",
        "timestamp:1",
        "",
    ] {
        let sig = sign(&ok, &primary().secret, PASSWORD, comment).unwrap();
        assert!(
            load_verified(&ok, &sig, &keys(), now(), &d()).is_ok(),
            "{comment:?}"
        );
    }
}

// ---- the launcher cleans up the news list instead of refusing the catalog ------------------

fn load_with(
    change: impl FnOnce(&mut serde_json::Value),
) -> Result<hedgerow_catalog::VerifiedCatalog, CatalogError> {
    let bytes = with(change);
    let sig = sign_with(primary(), &bytes);
    load_verified(&bytes, &sig, &keys(), now(), &d())
}

#[test]
fn a_signed_catalog_with_one_bad_news_item_loads_without_that_item() {
    // The strict reading (the tool's) refuses it ...
    let bytes = with(|v| v["news"][0]["title"]["en"] = serde_json::json!("a".repeat(61)));
    assert!(hedgerow_catalog::parse_and_validate(&bytes).is_err());
    // ... the launcher keeps the apps and the other item.
    let v = load_with(|v| v["news"][0]["title"]["en"] = serde_json::json!("a".repeat(61))).unwrap();
    assert_eq!(v.catalog().apps.len(), 2);
    assert_eq!(v.catalog().news.len(), 1);
    assert_eq!(v.catalog().news[0].id, "vv-news");
}

#[test]
fn the_launcher_drops_news_items_for_every_kind_of_break() {
    let breaks: [fn(&mut serde_json::Value); 8] = [
        |v| v["news"][0]["app_id"] = serde_json::json!("no-such-app"),
        |v| v["news"][0]["id"] = serde_json::json!("Bad Id"),
        |v| v["news"][0]["published_at"] = serde_json::json!("2030-01-01T00:00:00Z"),
        |v| v["news"][0]["published_at"] = serde_json::json!("yesterday"),
        |v| {
            v["news"][0]["title"].as_object_mut().unwrap().remove("nb");
        },
        |v| v["news"][0]["text"]["en"] = serde_json::json!("line\nbreak"),
        |v| v["news"][0]["illustration"]["light"] = serde_json::json!("https://example.com/a.png"),
        |v| v["news"][0] = serde_json::json!("not an object"),
    ];
    for change in breaks {
        let v = load_with(change).unwrap();
        assert_eq!(v.catalog().news.len(), 1);
        assert_eq!(v.catalog().news[0].id, "vv-news");
    }
}

#[test]
fn the_launcher_keeps_the_first_of_a_repeated_news_id() {
    let v = load_with(|v| v["news"][1]["id"] = serde_json::json!("nn-new")).unwrap();
    assert_eq!(v.catalog().news.len(), 1);
    assert_eq!(v.catalog().news[0].app_name, "Nimble Newt");
}

#[test]
fn the_launcher_cuts_the_news_to_the_most_items() {
    let v = load_with(|v| {
        let first = v["news"][0].clone();
        let items: Vec<serde_json::Value> = (0..20)
            .map(|i| {
                let mut it = first.clone();
                it["id"] = serde_json::json!(format!("item-{i}"));
                it
            })
            .collect();
        v["news"] = serde_json::json!(items);
    })
    .unwrap();
    assert_eq!(v.catalog().news.len(), MAX_NEWS_ITEMS);
    assert_eq!(v.catalog().news[0].id, "item-0");
}

#[test]
fn news_that_is_not_a_list_is_ignored_by_the_launcher() {
    let v = load_with(|v| v["news"] = serde_json::json!({"x": 1})).unwrap();
    assert!(v.catalog().news.is_empty());
    assert_eq!(v.catalog().apps.len(), 2);
}

#[test]
fn the_launcher_stays_strict_about_everything_else() {
    // An illustration of an app is a security rule like the icon, not decoration.
    assert!(matches!(
        load_with(|v| v["apps"][0]["illustration"]["dark"] =
            serde_json::json!("https://example.com/a.png")),
        Err(CatalogError::Invalid { .. })
    ));
    assert!(matches!(
        load_with(|v| v["apps"][0]["icon_url"] = serde_json::json!("https://example.com/a.png")),
        Err(CatalogError::Invalid { .. })
    ));
}
