//! The catalog cache and the state that keeps an old catalog (or a revoked key) from coming back.

mod support;

use std::path::Path;

use hedgerow_backend::{CatalogSource, CatalogStore, OpErrorKind};
use hedgerow_catalog::{Freshness, SeenState};
use support::tls_server::Reply;
use support::*;

const CATALOG: &str = "/hedgerow.tools/catalog/v1/catalog.json";
const SIG: &str = "/hedgerow.tools/catalog/v1/catalog.json.sig";

/// Serves `value` signed with `key`.
fn serve(routes: &Routes, value: &serde_json::Value, key: &TestKey) -> Vec<u8> {
    let bytes = bytes_of(value);
    routes.set(CATALOG, Reply::Ok(bytes.clone()));
    routes.set(SIG, Reply::Ok(sign_catalog(&bytes, key).into_bytes()));
    bytes
}

fn store(dir: &Path, port: u16) -> CatalogStore {
    CatalogStore::new(dir).with_url_map(url_map(port))
}

fn seen(dir: &Path) -> SeenState {
    serde_json::from_slice(&std::fs::read(dir.join("seen.json")).unwrap()).unwrap()
}

#[tokio::test]
async fn cache_is_written_only_after_verification() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), server.port);

    // A signature of another key.
    serve(&routes, &catalog(1000), stranger());
    let err = store.refresh(&net, &keys(), now()).await.unwrap_err();
    assert_eq!(err.kind, OpErrorKind::SignatureInvalid, "{err}");
    assert_eq!(names(dir.path()), Vec::<String>::new());

    // Not even a signature.
    routes.set(CATALOG, Reply::Ok(bytes_of(&catalog(1000))));
    routes.set(SIG, Reply::Ok(b"garbage".to_vec()));
    let err = store.refresh(&net, &keys(), now()).await.unwrap_err();
    assert_eq!(err.kind, OpErrorKind::SignatureInvalid, "{err}");
    assert_eq!(names(dir.path()), Vec::<String>::new());

    // Signed by the right key, but not a catalog this version accepts.
    let mut broken = catalog(1000);
    broken["schema"] = 2.into();
    serve(&routes, &broken, primary());
    let err = store.refresh(&net, &keys(), now()).await.unwrap_err();
    assert_eq!(err.kind, OpErrorKind::CatalogInvalid, "{err}");
    assert_eq!(names(dir.path()), Vec::<String>::new());

    // A good one is kept, with the state that goes with it, and nothing else is left behind.
    let bytes = serve(&routes, &catalog(1000), primary());
    let verified = store.refresh(&net, &keys(), now()).await.unwrap();
    assert_eq!(verified.catalog().seq, 1000);
    assert_eq!(
        names(dir.path()),
        ["catalog.json", "catalog.json.sig", "seen.json"]
    );
    assert_eq!(
        std::fs::read(dir.path().join("catalog.json")).unwrap(),
        bytes
    );
    assert_eq!(seen(dir.path()).highest_seq, Some(1000));
}

#[tokio::test]
async fn a_failed_refresh_leaves_the_cache_as_it_was() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), server.port);
    serve(&routes, &catalog(1000), primary());
    store.refresh(&net, &keys(), now()).await.unwrap();
    let before = std::fs::read(dir.path().join("catalog.json")).unwrap();

    serve(&routes, &catalog(1001), stranger());
    store.refresh(&net, &keys(), now()).await.unwrap_err();
    routes.set(CATALOG, Reply::Status(500));
    store.refresh(&net, &keys(), now()).await.unwrap_err();
    assert_eq!(
        std::fs::read(dir.path().join("catalog.json")).unwrap(),
        before
    );
    assert_eq!(seen(dir.path()).highest_seq, Some(1000));
    assert_eq!(
        store.load_cached(&keys(), now()).unwrap().catalog().seq,
        1000
    );
}

#[tokio::test]
async fn a_seen_json_that_can_not_be_written_stops_the_refresh_and_keeps_the_floor() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let bytes = serve(&routes, &catalog(2000), primary());
    store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap();
    // The file is replaced by a folder: it can neither be read nor written.
    std::fs::remove_file(dir.path().join("seen.json")).unwrap();
    std::fs::create_dir(dir.path().join("seen.json")).unwrap();

    // The floor is still the one of the cached catalog: an older catalog is refused.
    serve(&routes, &catalog(1000), primary());
    let err = store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap_err();
    assert_eq!(err.kind, OpErrorKind::CatalogInvalid, "{err}");
    // A newer one is not kept without the state that goes with it: the cache stays as it was.
    serve(&routes, &catalog(2001), primary());
    let err = store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap_err();
    assert_eq!(err.kind, OpErrorKind::NotWritable, "{err}");
    assert_eq!(
        std::fs::read(dir.path().join("catalog.json")).unwrap(),
        bytes
    );
    assert_eq!(
        store(dir.path(), server.port)
            .load_cached(&keys(), now())
            .unwrap()
            .catalog()
            .seq,
        2000
    );
}

#[test]
fn cached_catalog_is_reverified_on_load() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = bytes_of(&catalog(1000));
    let sig = sign_catalog(&bytes, primary());
    std::fs::write(dir.path().join("catalog.json"), &bytes).unwrap();
    std::fs::write(dir.path().join("catalog.json.sig"), &sig).unwrap();
    let store = CatalogStore::new(dir.path());
    assert!(store.load_cached(&keys(), now()).is_some());

    // One byte of the catalog is changed on the disk (a version number, say).
    let mut changed = bytes.clone();
    let at = changed
        .windows(5)
        .position(|w| w == b"1.2.3")
        .expect("a version in the catalog");
    changed[at + 4] = b'4';
    std::fs::write(dir.path().join("catalog.json"), &changed).unwrap();
    assert!(store.load_cached(&keys(), now()).is_none());

    // The signature of another key, with the right catalog.
    std::fs::write(dir.path().join("catalog.json"), &bytes).unwrap();
    std::fs::write(
        dir.path().join("catalog.json.sig"),
        sign_catalog(&bytes, stranger()),
    )
    .unwrap();
    assert!(store.load_cached(&keys(), now()).is_none());

    // Files that are not there, or are far too large, give nothing and break nothing.
    std::fs::write(dir.path().join("catalog.json.sig"), vec![b'a'; 100_000]).unwrap();
    assert!(store.load_cached(&keys(), now()).is_none());
    std::fs::remove_file(dir.path().join("catalog.json.sig")).unwrap();
    assert!(store.load_cached(&keys(), now()).is_none());
    assert!(CatalogStore::new(dir.path().join("nothing"))
        .load_cached(&keys(), now())
        .is_none());
}

#[tokio::test]
async fn offline_start_uses_cache() {
    // Nobody listens at the address of the catalog.
    let (port, root) = dead_server().await;
    // The catalog of the last run is on the disk.
    let world_dir = tempfile::tempdir().unwrap();
    let data = world_dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let bytes = bytes_of(&catalog(1000));
    std::fs::write(data.join("catalog.json"), &bytes).unwrap();
    std::fs::write(
        data.join("catalog.json.sig"),
        sign_catalog(&bytes, primary()),
    )
    .unwrap();

    let net = |redirects| {
        hedgerow_core::Net::with_test_root(
            hedgerow_core::NetPolicy::for_test_server(&["localhost"], redirects),
            &root,
        )
        .unwrap()
    };
    let deps = hedgerow_backend::AppDeps {
        net_catalog: net(0),
        net_releases: net(5),
        keys: keys(),
        platform: Box::new(Fake::default()),
        data_dir: data.clone(),
        clock: Box::new(now),
        launcher_version: ver("1.0.0"),
        target: Some(hedgerow_core::Target::WindowsX64),
        instance_lock: hedgerow_backend::acquire_instance_lock(&data).unwrap(),
        self_update: hedgerow_backend::SelfUpdateDeps::disabled(),
        // The addresses lead to a port where nobody listens.
        url_map: Some(url_map(port)),
        mutation_timeout: None,
        before_install_admission: None,
    };
    let handle = hedgerow_backend::spawn_backend(deps);

    // The first state is the catalog of the disk, before the network was asked.
    let first = wait_state(&handle, |s| s.catalog.is_some()).await;
    let info = first.catalog.unwrap();
    assert_eq!(info.source, CatalogSource::Cache);
    assert_eq!(info.freshness, Freshness::Fresh);
    assert_eq!(first.apps.len(), 2);
    // The network did not answer: the cache stays, and the state says why.
    let later = wait_state(&handle, |s| {
        s.catalog.as_ref().is_some_and(|c| c.last_error.is_some())
    })
    .await;
    let info = later.catalog.unwrap();
    assert_eq!(info.source, CatalogSource::Cache);
    assert_eq!(info.last_error, Some(OpErrorKind::Offline));
    assert_eq!(later.apps.len(), 2);
}

#[tokio::test]
async fn seen_seq_survives_restart_and_blocks_rollback() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();

    serve(&routes, &catalog(2000), primary());
    store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap();

    // A new run: a new store, the same folder. An older catalog, correctly signed, is refused,
    // and the cache is not touched.
    let restarted = store(dir.path(), server.port);
    serve(&routes, &catalog(1000), primary());
    let err = restarted.refresh(&net, &keys(), now()).await.unwrap_err();
    assert_eq!(err.kind, OpErrorKind::CatalogInvalid, "{err}");
    assert_eq!(
        restarted.load_cached(&keys(), now()).unwrap().catalog().seq,
        2000
    );
    // The same number again is not a rollback.
    serve(&routes, &catalog(2000), primary());
    restarted.refresh(&net, &keys(), now()).await.unwrap();
    // A newer one is taken.
    serve(&routes, &catalog(2001), primary());
    restarted.refresh(&net, &keys(), now()).await.unwrap();
    assert_eq!(seen(dir.path()).highest_seq, Some(2001));
}

#[tokio::test]
async fn deleting_or_breaking_seen_json_does_not_lower_the_floor() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    for damage in ["delete", "garbage", "empty", "huge"] {
        let dir = tempfile::tempdir().unwrap();
        serve(&routes, &catalog(2000), primary());
        store(dir.path(), server.port)
            .refresh(&net, &keys(), now())
            .await
            .unwrap();
        let path = dir.path().join("seen.json");
        match damage {
            "delete" => std::fs::remove_file(&path).unwrap(),
            "garbage" => std::fs::write(&path, b"{ not json").unwrap(),
            "empty" => std::fs::write(&path, b"").unwrap(),
            _ => std::fs::write(&path, vec![b' '; 200_000]).unwrap(),
        }
        // The catalog of the cache is the proof of what was seen.
        serve(&routes, &catalog(1000), primary());
        let err = store(dir.path(), server.port)
            .refresh(&net, &keys(), now())
            .await
            .unwrap_err();
        assert_eq!(err.kind, OpErrorKind::CatalogInvalid, "{damage}: {err}");
        assert_eq!(seen(dir.path()).highest_seq, Some(2000), "{damage}");
    }
}

#[tokio::test]
async fn an_expired_cache_still_holds_the_floor_when_seen_json_is_lost() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    serve(&routes, &catalog(2000), primary());
    store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap();
    std::fs::remove_file(dir.path().join("seen.json")).unwrap();
    // Months later the cache is expired, and the file is still gone.
    let later: jiff::Timestamp = "2027-06-01T00:00:00Z".parse().unwrap();
    let cached = store(dir.path(), server.port)
        .load_cached(&keys(), later)
        .unwrap();
    assert_eq!(cached.freshness(), Freshness::Expired);
    assert_eq!(seen(dir.path()).highest_seq, Some(2000));
}

#[tokio::test]
async fn a_catalog_from_the_future_does_not_raise_the_floor() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    // The clock is months behind: the catalog looks like it comes from the future.
    let behind: jiff::Timestamp = "2026-06-01T00:00:00Z".parse().unwrap();
    serve(&routes, &catalog(5000), primary());
    let verified = store(dir.path(), server.port)
        .refresh(&net, &keys(), behind)
        .await
        .unwrap();
    assert_eq!(verified.freshness(), Freshness::ClockSuspect);
    assert_eq!(seen(dir.path()).highest_seq, None);
    // While the clock is still wrong, the catalogs that follow are not rollbacks of it: a
    // catalog from the future can not lock the launcher out of the ones after it.
    serve(&routes, &catalog(1000), primary());
    store(dir.path(), server.port)
        .refresh(&net, &keys(), behind)
        .await
        .unwrap();
    assert_eq!(seen(dir.path()).highest_seq, None);
}

#[tokio::test]
async fn revoked_key_list_is_persisted() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let trusted_keys = keys();

    // The reserve key revokes a key that the program trusts: the active key.
    let mut revoking = catalog(3000);
    revoking["revoked_key_ids"] = serde_json::json!([key_id(primary())]);
    serve(&routes, &revoking, reserve());
    let verified = store(dir.path(), server.port)
        .refresh(&net, &trusted_keys, now())
        .await
        .unwrap();
    assert!(verified.signed_by_reserve_key());
    assert_eq!(seen(dir.path()).revoked_key_ids, [key_id(primary())]);

    // After a restart the active key is still not trusted, though it is among the keys of the
    // program, and the catalog it signed is refused.
    serve(&routes, &catalog(3001), primary());
    let err = store(dir.path(), server.port)
        .refresh(&net, &trusted_keys, now())
        .await
        .unwrap_err();
    assert_eq!(err.kind, OpErrorKind::SignatureInvalid, "{err}");
    // The reserve key goes on working.
    serve(&routes, &catalog(3002), reserve());
    store(dir.path(), server.port)
        .refresh(&net, &trusted_keys, now())
        .await
        .unwrap();
    assert_eq!(seen(dir.path()).revoked_key_ids, [key_id(primary())]);
}

#[tokio::test]
async fn the_active_key_can_not_revoke() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let mut revoking = catalog(3000);
    revoking["revoked_key_ids"] = serde_json::json!([key_id(reserve())]);
    serve(&routes, &revoking, primary());
    store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap();
    assert!(seen(dir.path()).revoked_key_ids.is_empty());
}

#[tokio::test]
async fn a_signature_file_over_4_kib_is_refused() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let bytes = bytes_of(&catalog(1000));
    routes.set(CATALOG, Reply::Ok(bytes.clone()));
    let mut long = sign_catalog(&bytes, primary()).into_bytes();
    long.extend(std::iter::repeat_n(b' ', 5000));
    routes.set(SIG, Reply::Ok(long));
    let err = store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap_err();
    assert_eq!(err.kind, OpErrorKind::SignatureInvalid, "{err}");
    assert_eq!(names(dir.path()), Vec::<String>::new());
}

#[tokio::test]
async fn a_catalog_and_signature_that_do_not_belong_together_are_refused() {
    let routes = Routes::default();
    let (server, net, _) = store_world(&routes).await;
    let dir = tempfile::tempdir().unwrap();
    let old = bytes_of(&catalog(1000));
    let new = bytes_of(&catalog(1001));
    // The first answer is a new catalog with the old signature (the files were replaced
    // between the two requests); the server then answers properly.
    routes.set(CATALOG, Reply::Ok(new.clone()));
    routes.set(SIG, Reply::Ok(sign_catalog(&old, primary()).into_bytes()));
    let first = store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await;
    assert_eq!(first.unwrap_err().kind, OpErrorKind::SignatureInvalid);
    routes.set(SIG, Reply::Ok(sign_catalog(&new, primary()).into_bytes()));
    store(dir.path(), server.port)
        .refresh(&net, &keys(), now())
        .await
        .unwrap();
}
