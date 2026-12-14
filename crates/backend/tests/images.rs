//! The picture cache and the lock of the instance.

mod support;

use std::time::{Duration, SystemTime};

use hedgerow_backend::{
    acquire_instance_lock, ImageCache, OpErrorKind, MAX_IMAGE_BYTES, MAX_IMAGE_SIDE,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use support::tls_server::Reply;
use support::*;

const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";

fn hash(url: &url::Url) -> String {
    Sha256::digest(url.as_str().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[tokio::test]
async fn image_from_foreign_host_is_refused() {
    let routes = Routes::default();
    routes.set("/icon.png", Reply::Ok(PNG.to_vec()));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));
    for url in [
        "https://example.org/icon.png",
        "http://localhost/icon.png",
        // The test server's policy allows `localhost` and `127.0.0.1` only.
        "https://localhost.example.org/icon.png",
    ] {
        let err = cache.get(&net, &url.parse().unwrap()).await.unwrap_err();
        assert_eq!(err.kind, OpErrorKind::HostNotAllowed, "{url}: {err}");
    }
    assert!(!dir.path().join("images").exists() || names(&dir.path().join("images")).is_empty());
    assert_eq!(server.hits(), 0);
}

#[tokio::test]
async fn non_image_bytes_are_refused() {
    let routes = Routes::default();
    routes.set(
        "/page.png",
        Reply::Ok(b"<!DOCTYPE html><html><body>not a picture</body></html>".to_vec()),
    );
    routes.set("/gif.png", Reply::Ok(b"GIF89a....".to_vec()));
    routes.set("/empty.png", Reply::Ok(Vec::new()));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));
    for path in ["/page.png", "/gif.png", "/empty.png"] {
        let err = cache.get(&net, &server.url(path)).await.unwrap_err();
        assert_eq!(err.kind, OpErrorKind::Other, "{path}: {err}");
    }
    // Nothing was written.
    assert!(names(&dir.path().join("images")).is_empty());
}

#[tokio::test]
async fn a_png_is_kept_under_the_hash_of_its_address() {
    let routes = Routes::default();
    routes.set("/a.png", Reply::Ok(PNG.to_vec()));
    // The kind is told by the bytes, not by the name or by what the server says.
    routes.set("/b/icon", Reply::Ok(PNG.to_vec()));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));

    let png_url = server.url("/a.png");
    let png = cache.get(&net, &png_url).await.unwrap();
    assert_eq!(
        png,
        dir.path()
            .join("images")
            .join(format!("{}.png", hash(&png_url)))
    );
    assert_eq!(std::fs::read(&png).unwrap(), PNG);

    let other_url = server.url("/b/icon");
    let other = cache.get(&net, &other_url).await.unwrap();
    assert_eq!(
        other,
        dir.path()
            .join("images")
            .join(format!("{}.png", hash(&other_url)))
    );

    // A second time it comes from the disk.
    let hits = server.hits();
    assert_eq!(cache.get(&net, &png_url).await.unwrap(), png);
    assert_eq!(server.hits(), hits);
}

#[tokio::test]
async fn an_svg_is_refused_and_so_is_a_png_with_too_many_pixels() {
    let routes = Routes::default();
    routes.set("/icon.svg", Reply::Ok(SVG.to_vec()));
    let png_of = |w: u32, h: u32| {
        let mut bytes = PNG.to_vec();
        bytes[16..20].copy_from_slice(&w.to_be_bytes());
        bytes[20..24].copy_from_slice(&h.to_be_bytes());
        bytes
    };
    routes.set("/wide.png", Reply::Ok(png_of(MAX_IMAGE_SIDE + 1, 10)));
    routes.set("/huge.png", Reply::Ok(png_of(60000, 60000)));
    routes.set("/empty.png", Reply::Ok(png_of(0, 0)));
    routes.set(
        "/edge.png",
        Reply::Ok(png_of(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE)),
    );
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));
    for path in ["/icon.svg", "/wide.png", "/huge.png", "/empty.png"] {
        let err = cache.get(&net, &server.url(path)).await.unwrap_err();
        assert_eq!(err.kind, OpErrorKind::Other, "{path}: {err}");
    }
    // The largest that is allowed is kept; nothing else was written.
    assert!(cache.get(&net, &server.url("/edge.png")).await.is_ok());
    assert_eq!(names(&dir.path().join("images")).len(), 1);
}

#[tokio::test]
async fn a_picture_over_5_mib_is_refused() {
    let routes = Routes::default();
    let mut big = PNG.to_vec();
    big.resize(MAX_IMAGE_BYTES + 1, 0);
    routes.set("/big.png", Reply::Ok(big));
    let mut limit = PNG.to_vec();
    limit.resize(MAX_IMAGE_BYTES, 0);
    routes.set("/limit.png", Reply::Ok(limit));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));
    assert!(cache.get(&net, &server.url("/big.png")).await.is_err());
    assert!(cache.get(&net, &server.url("/limit.png")).await.is_ok());
    assert_eq!(names(&dir.path().join("images")).len(), 1);
}

#[tokio::test]
async fn an_old_picture_is_fetched_again_and_kept_when_the_server_is_gone() {
    let routes = Routes::default();
    routes.set("/a.png", Reply::Ok(PNG.to_vec()));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let cache = ImageCache::new(dir.path().join("images"));
    let url = server.url("/a.png");
    let path = cache.get(&net, &url).await.unwrap();

    // Two days old.
    let old = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let new_png = [PNG, b"newer"].concat();
    routes.set("/a.png", Reply::Ok(new_png.clone()));
    let hits = server.hits();
    assert_eq!(cache.get(&net, &url).await.unwrap(), path);
    assert_eq!(server.hits(), hits + 1);
    assert_eq!(std::fs::read(&path).unwrap(), new_png);

    // Old again, and the server is gone: the old file is better than none.
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    drop(server);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(cache.get(&net, &url).await.unwrap(), path);
    // A picture that was never fetched is not made up.
    assert!(cache
        .get(&net, &"https://localhost:1/never.png".parse().unwrap())
        .await
        .is_err());
}

#[test]
fn second_instance_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("data");
    let first = acquire_instance_lock(&d).unwrap();
    assert_eq!(
        acquire_instance_lock(&d).unwrap_err().kind,
        OpErrorKind::Busy
    );
    // When the first one ends, the next can start.
    drop(first);
    let _again = acquire_instance_lock(&d).unwrap();
}

#[test]
fn a_data_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    make_dir_link(&link, &real);
    let err = acquire_instance_lock(&link).unwrap_err();
    assert_eq!(err.kind, OpErrorKind::NotWritable, "{err}");
    assert!(names(&real).is_empty());
}

#[cfg(unix)]
#[test]
fn the_data_folder_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("data");
    let _lock = acquire_instance_lock(&d).unwrap();
    let mode = std::fs::metadata(&d).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[tokio::test]
async fn the_age_of_a_picture_is_judged_by_the_clock_that_was_given() {
    let routes = Routes::default();
    routes.set("/a.png", Reply::Ok(PNG.to_vec()));
    let server = server(&routes).await;
    let net = net_for(&server, 0);
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/a.png");

    // A day later by the clock of the program, though the file was written just now.
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(30);
    let cache = ImageCache::new(dir.path().join("images")).with_clock(Arc::new(move || later));
    cache.get(&net, &url).await.unwrap();
    let hits = server.hits();
    cache.get(&net, &url).await.unwrap();
    assert_eq!(server.hits(), hits + 1);

    // By the clock of the computer the same file is new.
    let cache = ImageCache::new(dir.path().join("images"));
    cache.get(&net, &url).await.unwrap();
    assert_eq!(server.hits(), hits + 1);
}
