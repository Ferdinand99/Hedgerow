//! The network code against a local HTTPS server: the allowlist, redirects at every hop, size
//! limits, downloads that stop half way, timeouts and the certificate check.

mod support;

use std::path::Path;
use std::time::Duration;

use hedgerow_core::{Net, NetError, NetPolicy, MAX_SIGNATURE_BYTES};
use support::net_for;
use support::tls_server::{Reply, TlsServer};
use url::Url;

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn noop_download(net: &Net, url: &Url, dest: &Path, max: u64) -> Result<u64, NetError> {
    net.download_to(url, dest, max, &mut |_, _| {}).await
}

// ---- the allowlist -------------------------------------------------------------------------

#[tokio::test]
async fn http_url_is_refused_before_connecting() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5);
    let u = url(&format!("http://localhost:{}/x", server.port));
    assert!(matches!(
        net.get_small(&u, 10).await,
        Err(NetError::NotHttps)
    ));
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        noop_download(&net, &u, &dir.path().join("f"), 10).await,
        Err(NetError::NotHttps)
    ));
    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn host_outside_allowlist_is_refused() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5);
    let r = net.get_small(&url("https://example.com/x"), 10).await;
    assert!(matches!(r, Err(NetError::HostNotAllowed(ref h)) if h == "example.com"));
    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn host_that_only_starts_or_ends_like_an_allowed_one_is_refused() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5);
    for bad in [
        "https://localhost.example.com/x",
        "https://notlocalhost/x",
        "https://localhost./x",
        "https://[::1]/x",
        "https://127.0.0.2/x",
    ] {
        let r = net.get_small(&url(bad), 10).await;
        assert!(
            matches!(r, Err(NetError::HostNotAllowed(_))),
            "{bad}: {r:?}"
        );
    }
}

#[tokio::test]
async fn credentials_in_the_url_are_refused() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5);
    let u = url(&format!("https://user:secret@localhost:{}/x", server.port));
    assert!(matches!(
        net.get_small(&u, 10).await,
        Err(NetError::BadUrl(_))
    ));
    assert_eq!(server.connections(), 0);
}

#[test]
fn production_policies_are_exact() {
    assert_eq!(NetPolicy::catalog().allowed_hosts, ["hedgerow.tools"]);
    assert_eq!(NetPolicy::catalog().max_redirects, 0);
    assert_eq!(
        NetPolicy::releases().allowed_hosts,
        [
            "github.com",
            "api.github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com"
        ]
    );
    assert_eq!(NetPolicy::releases().max_redirects, 5);
}

#[test]
fn production_policy_accepts_only_the_default_port_of_an_allowed_host() {
    let p = NetPolicy::releases();
    assert_eq!(p.check_url(&url("https://github.com/a/b")), Ok(()));
    assert_eq!(p.check_url(&url("https://GitHub.com:443/a")), Ok(()));
    assert_eq!(
        p.check_url(&url("https://api.github.com/repos/x/y/releases/assets/1")),
        Ok(())
    );
    assert!(matches!(
        p.check_url(&url("https://github.com:8443/a")),
        Err(NetError::BadUrl(_))
    ));
    assert!(matches!(
        p.check_url(&url("http://github.com/a")),
        Err(NetError::NotHttps)
    ));
    assert!(matches!(
        p.check_url(&url("https://github.com.evil.example/a")),
        Err(NetError::HostNotAllowed(_))
    ));
    assert!(matches!(
        p.check_url(&url("https://evilgithub.com/a")),
        Err(NetError::HostNotAllowed(_))
    ));
    assert!(matches!(
        p.check_url(&url("https://hedgerow.tools/a")),
        Err(NetError::HostNotAllowed(_))
    ));
    assert!(matches!(
        p.check_url(&url("https://1.2.3.4/a")),
        Err(NetError::HostNotAllowed(_))
    ));
    assert!(matches!(
        p.check_url(&url("ftp://github.com/a")),
        Err(NetError::NotHttps)
    ));
}

#[test]
fn no_native_tls_and_no_openssl_in_the_dependency_tree() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        .args([
            "tree",
            "-p",
            "hedgerow-core",
            "-e",
            "normal,build",
            "--prefix",
            "none",
            "--locked",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo tree runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8_lossy(&out.stdout);
    for forbidden in [
        "native-tls",
        "openssl",
        "openssl-sys",
        "schannel",
        "security-framework",
        "rustls-native-certs",
        "rustls-platform-verifier",
        "aws-lc-rs",
        "aws-lc-sys",
    ] {
        assert!(
            !tree.lines().any(|l| l.split(' ').next() == Some(forbidden)),
            "{forbidden} is in the dependency tree of hedgerow-core"
        );
    }
    assert!(tree.lines().any(|l| l.starts_with("rustls ")));
    assert!(tree.lines().any(|l| l.starts_with("webpki-roots ")));
}

// ---- redirects -----------------------------------------------------------------------------

#[tokio::test]
async fn redirect_to_foreign_host_is_refused() {
    let server = TlsServer::start(|_| Reply::Redirect("https://example.com/evil".into())).await;
    let net = net_for(&server, 5);
    let r = net.get_small(&server.url("/r"), 100).await;
    assert!(
        matches!(r, Err(NetError::HostNotAllowed(ref h)) if h == "example.com"),
        "{r:?}"
    );
    assert_eq!(server.hits(), 1);
}

#[tokio::test]
async fn redirect_to_http_is_refused() {
    let server =
        TlsServer::start(|_| Reply::Redirect("http://localhost:{port}/plain".into())).await;
    let net = net_for(&server, 5);
    let r = net.get_small(&server.url("/r"), 100).await;
    assert!(matches!(r, Err(NetError::NotHttps)), "{r:?}");
    assert_eq!(server.hits(), 1);
}

#[tokio::test]
async fn redirect_to_another_port_of_an_allowed_host_is_refused_by_the_production_rule() {
    // The production policy only takes the default port; the test policy takes any port, so this
    // is the rule itself (see production_policy_accepts_only_the_default_port_of_an_allowed_host)
    // and here only that a redirect with credentials is refused as well.
    let server =
        TlsServer::start(|_| Reply::Redirect("https://user:pw@localhost:{port}/x".into())).await;
    let net = net_for(&server, 5);
    let r = net.get_small(&server.url("/r"), 100).await;
    assert!(matches!(r, Err(NetError::BadUrl(_))), "{r:?}");
}

#[tokio::test]
async fn too_many_redirects_is_refused() {
    let server =
        TlsServer::start(|_| Reply::Redirect("https://localhost:{port}/again".into())).await;
    let net = net_for(&server, 3);
    let r = net.get_small(&server.url("/start"), 100).await;
    assert!(matches!(r, Err(NetError::TooManyRedirects)), "{r:?}");
    // The first request and three followed redirects; the fourth is not followed.
    assert_eq!(server.hits(), 4);
}

#[tokio::test]
async fn no_redirect_at_all_with_the_catalog_rule() {
    let server =
        TlsServer::start(|_| Reply::Redirect("https://localhost:{port}/other".into())).await;
    let net = net_for(&server, 0);
    let r = net.get_small(&server.url("/start"), 100).await;
    assert!(matches!(r, Err(NetError::TooManyRedirects)), "{r:?}");
    assert_eq!(server.hits(), 1);
}

#[tokio::test]
async fn redirects_up_to_the_limit_are_followed() {
    let server = TlsServer::start(|req| match req.path.as_str() {
        "/a" => Reply::Redirect("https://localhost:{port}/b".into()),
        "/b" => Reply::Redirect("https://127.0.0.1:{port}/c".into()),
        _ => Reply::Ok(b"arrived".to_vec()),
    })
    .await;
    let net = net_for(&server, 2);
    assert_eq!(
        net.get_small(&server.url("/a"), 100).await.unwrap(),
        b"arrived"
    );
    let net = net_for(&server, 1);
    assert!(matches!(
        net.get_small(&server.url("/a"), 100).await,
        Err(NetError::TooManyRedirects)
    ));
}

#[tokio::test]
async fn every_hop_of_a_redirect_chain_is_checked() {
    let server = TlsServer::start(|req| match req.path.as_str() {
        "/a" => Reply::Redirect("https://127.0.0.1:{port}/b".into()),
        "/b" => Reply::Redirect("https://example.com/evil".into()),
        _ => Reply::Ok(b"never".to_vec()),
    })
    .await;
    let net = net_for(&server, 5);
    let r = net.get_small(&server.url("/a"), 100).await;
    assert!(
        matches!(r, Err(NetError::HostNotAllowed(ref h)) if h == "example.com"),
        "{r:?}"
    );
    assert_eq!(server.hits(), 2);
}

#[tokio::test]
async fn downloads_follow_the_same_redirect_rules() {
    let server = TlsServer::start(|_| Reply::Redirect("https://example.com/evil".into())).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let r = noop_download(&net, &server.url("/r"), &dir.path().join("f"), 100).await;
    assert!(matches!(r, Err(NetError::HostNotAllowed(_))), "{r:?}");
    assert!(files_in(dir.path()).is_empty());
}

// ---- size limits ---------------------------------------------------------------------------

#[tokio::test]
async fn body_over_limit_is_refused() {
    let server = TlsServer::start(|_| Reply::Ok(vec![b'a'; 4096])).await;
    let net = net_for(&server, 5);
    assert!(matches!(
        net.get_small(&server.url("/big"), 1024).await,
        Err(NetError::TooLarge)
    ));
}

#[tokio::test]
async fn a_declared_length_over_the_limit_is_refused_without_reading_the_body() {
    // The server promises 10 MB and sends 10 bytes: the answer is "too large" and not "ended early".
    let server = TlsServer::start(|_| Reply::Cut {
        declared: 10_000_000,
        sent: vec![b'a'; 10],
    })
    .await;
    let net = net_for(&server, 5);
    assert_eq!(
        net.get_small(&server.url("/big"), 1024).await,
        Err(NetError::TooLarge)
    );
    let dir = tempfile::tempdir().unwrap();
    let r = noop_download(&net, &server.url("/big"), &dir.path().join("f"), 1024).await;
    assert_eq!(r, Err(NetError::TooLarge));
    assert!(files_in(dir.path()).is_empty());
}

#[tokio::test]
async fn chunked_body_over_limit_is_refused_while_it_streams() {
    let server = TlsServer::start(|_| Reply::OkChunked(vec![b'a'; 8192])).await;
    let net = net_for(&server, 5);
    assert!(matches!(
        net.get_small(&server.url("/big"), 1024).await,
        Err(NetError::TooLarge)
    ));
}

#[tokio::test]
async fn body_exactly_at_the_limit_is_accepted() {
    let server = TlsServer::start(|req| {
        if req.path == "/chunked" {
            Reply::OkChunked(vec![b'a'; 1024])
        } else {
            Reply::Ok(vec![b'a'; 1024])
        }
    })
    .await;
    let net = net_for(&server, 5);
    assert_eq!(
        net.get_small(&server.url("/len"), 1024)
            .await
            .unwrap()
            .len(),
        1024
    );
    assert_eq!(
        net.get_small(&server.url("/chunked"), 1024)
            .await
            .unwrap()
            .len(),
        1024
    );
}

#[tokio::test]
async fn download_over_limit_leaves_no_file() {
    let server = TlsServer::start(|req| {
        if req.path == "/chunked" {
            Reply::OkChunked(vec![b'a'; 8192])
        } else {
            Reply::Ok(vec![b'a'; 8192])
        }
    })
    .await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    for path in ["/len", "/chunked"] {
        let r = noop_download(&net, &server.url(path), &dir.path().join("f.bin"), 1024).await;
        assert!(matches!(r, Err(NetError::TooLarge)), "{path}: {r:?}");
        assert!(files_in(dir.path()).is_empty(), "{path}");
    }
}

#[test]
fn signature_limit_is_about_four_kib() {
    assert_eq!(MAX_SIGNATURE_BYTES, 4096);
}

#[tokio::test]
async fn signature_download_is_capped_at_four_kib() {
    let server = TlsServer::start(|req| match req.path.as_str() {
        "/ok.sig" => Reply::Ok(b"untrusted comment: x\nRUQ...\n".to_vec()),
        "/chunked.sig" => Reply::OkChunked(vec![b'a'; MAX_SIGNATURE_BYTES + 1]),
        "/binary.sig" => Reply::Ok(vec![0xff, 0xfe, 0xfd]),
        _ => Reply::Ok(vec![b'a'; MAX_SIGNATURE_BYTES + 1]),
    })
    .await;
    let net = net_for(&server, 5);
    assert_eq!(
        net.get_signature(&server.url("/ok.sig")).await.unwrap(),
        "untrusted comment: x\nRUQ..."
    );
    assert!(matches!(
        net.get_signature(&server.url("/big.sig")).await,
        Err(NetError::TooLarge)
    ));
    assert!(matches!(
        net.get_signature(&server.url("/chunked.sig")).await,
        Err(NetError::TooLarge)
    ));
    assert!(matches!(
        net.get_signature(&server.url("/binary.sig")).await,
        Err(NetError::InvalidSignatureText)
    ));
}

// ---- downloads -----------------------------------------------------------------------------

#[tokio::test]
async fn download_writes_the_file_and_nothing_else() {
    let body: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let expected = body.clone();
    let server = TlsServer::start(move |_| Reply::Ok(body.clone())).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("app-1.0.0");
    let n = noop_download(&net, &server.url("/f"), &dest, 1 << 20)
        .await
        .unwrap();
    assert_eq!(n, 100_000);
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
    assert_eq!(files_in(dir.path()), ["app-1.0.0"]);
}

#[tokio::test]
async fn download_cut_midway_leaves_no_file() {
    let server = TlsServer::start(|req| {
        if req.path == "/chunked" {
            Reply::CutChunked {
                sent: vec![b'a'; 5000],
            }
        } else {
            Reply::Cut {
                declared: 100_000,
                sent: vec![b'a'; 5000],
            }
        }
    })
    .await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    for path in ["/len", "/chunked"] {
        let dest = dir.path().join("setup.exe");
        let r = noop_download(&net, &server.url(path), &dest, 1 << 20).await;
        assert!(r.is_err(), "{path}: {r:?}");
        assert!(!dest.exists());
        assert!(!dest.with_extension("partial").exists());
        assert!(
            files_in(dir.path()).is_empty(),
            "{path}: {:?}",
            files_in(dir.path())
        );
    }
}

#[tokio::test]
async fn failed_download_keeps_the_file_that_was_there() {
    let server = TlsServer::start(|_| Reply::Cut {
        declared: 9000,
        sent: vec![b'a'; 10],
    })
    .await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f");
    std::fs::write(&dest, b"old").unwrap();
    assert!(noop_download(&net, &server.url("/x"), &dest, 1 << 20)
        .await
        .is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"old");
    assert_eq!(files_in(dir.path()), ["f"]);
}

#[tokio::test]
async fn download_replaces_a_leftover_partial_file() {
    let server = TlsServer::start(|_| Reply::Ok(b"fresh".to_vec())).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f.partial"), b"junk from an earlier crash").unwrap();
    noop_download(&net, &server.url("/x"), &dir.path().join("f"), 100)
        .await
        .unwrap();
    assert_eq!(std::fs::read(dir.path().join("f")).unwrap(), b"fresh");
    assert_eq!(files_in(dir.path()), ["f"]);
}

#[tokio::test]
async fn download_with_error_status_leaves_no_file() {
    let server = TlsServer::start(|req| match req.path.as_str() {
        "/gone" => Reply::Status(404),
        _ => Reply::Status(500),
    })
    .await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let r = noop_download(&net, &server.url("/gone"), &dir.path().join("f"), 100).await;
    assert_eq!(r, Err(NetError::Status(404)));
    let r = noop_download(&net, &server.url("/boom"), &dir.path().join("f"), 100).await;
    assert_eq!(r, Err(NetError::Status(500)));
    assert!(matches!(
        net.get_small(&server.url("/gone"), 100).await,
        Err(NetError::Status(404))
    ));
    assert!(files_in(dir.path()).is_empty());
}

#[tokio::test]
async fn download_reports_progress_and_total() {
    let server = TlsServer::start(|_| Reply::Ok(vec![b'a'; 50_000])).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let mut seen: Vec<(u64, Option<u64>)> = Vec::new();
    let n = net
        .download_to(
            &server.url("/f"),
            &dir.path().join("f"),
            1 << 20,
            &mut |done, total| seen.push((done, total)),
        )
        .await
        .unwrap();
    assert_eq!(n, 50_000);
    assert_eq!(*seen.last().unwrap(), (50_000, Some(50_000)));
    assert!(
        seen.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress never goes back: {seen:?}"
    );
}

#[tokio::test]
async fn progress_without_content_length_has_no_total() {
    let server = TlsServer::start(|_| Reply::OkChunked(vec![b'a'; 3000])).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let mut last = (0, Some(1));
    net.download_to(
        &server.url("/f"),
        &dir.path().join("f"),
        1 << 20,
        &mut |d, t| last = (d, t),
    )
    .await
    .unwrap();
    assert_eq!(last, (3000, None));
}

#[tokio::test]
async fn requests_ask_for_the_raw_asset_and_say_who_they_are() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5);
    net.get_small(&server.url("/f"), 10).await.unwrap();
    let req = &server.requests()[0];
    // api.github.com/.../releases/assets/<id> gives JSON unless the client asks for the file.
    assert_eq!(req.header("accept"), Some("application/octet-stream"));
    assert!(req.header("user-agent").unwrap().starts_with("Hedgerow/"));
    assert_eq!(req.header("authorization"), None);
    assert_eq!(req.header("cookie"), None);
    assert_eq!(req.header("referer"), None);
}

// ---- the bearer token (opt in; the launcher never uses it) ---------------------------------

const TOKEN: &str = "ghp_test_token_0123456789";

#[tokio::test]
async fn bearer_token_goes_to_its_host_only() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let net = net_for(&server, 5)
        .with_bearer_for_host("localhost", TOKEN)
        .unwrap();
    net.get_small(&server.url("/with"), 10).await.unwrap();
    net.get_small(&server.url_ip("/without"), 10).await.unwrap();
    let requests = server.requests();
    let with = requests.iter().find(|r| r.path == "/with").unwrap();
    let without = requests.iter().find(|r| r.path == "/without").unwrap();
    assert_eq!(
        with.header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    assert_eq!(without.header("authorization"), None);
}

#[tokio::test]
async fn bearer_token_is_not_sent_to_a_redirect_target_on_another_host() {
    // localhost asks for the token; the redirect leads to 127.0.0.1, another host of the same
    // server (as api.github.com redirects asset downloads to another host).
    let server = TlsServer::start(|req| {
        if req.path == "/asset" {
            Reply::Redirect("https://127.0.0.1:{port}/data".into())
        } else {
            Reply::Ok(b"payload".to_vec())
        }
    })
    .await;
    let net = net_for(&server, 5)
        .with_bearer_for_host("localhost", TOKEN)
        .unwrap();
    assert_eq!(
        net.get_small(&server.url("/asset"), 100).await.unwrap(),
        b"payload"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/asset");
    assert!(requests[0].header("authorization").is_some());
    assert_eq!(requests[1].path, "/data");
    assert_eq!(
        requests[1].header("authorization"),
        None,
        "the token must not follow a redirect to another host"
    );
    // The same for a download to a file.
    let dir = tempfile::tempdir().unwrap();
    noop_download(&net, &server.url("/asset"), &dir.path().join("f"), 100)
        .await
        .unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[2].header("authorization").is_some());
    assert_eq!(requests[3].header("authorization"), None);
}

#[tokio::test]
async fn a_client_without_a_bearer_token_sends_no_authorization() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    // Another host than the one of the request: set, but not for this address.
    let net = net_for(&server, 5)
        .with_bearer_for_host("api.github.com", TOKEN)
        .unwrap();
    net.get_small(&server.url("/f"), 10).await.unwrap();
    assert_eq!(server.requests()[0].header("authorization"), None);
}

#[tokio::test]
async fn bearer_token_is_not_in_debug_output_or_errors() {
    let server = TlsServer::start(|_| Reply::Status(403)).await;
    let net = net_for(&server, 5)
        .with_bearer_for_host("localhost", TOKEN)
        .unwrap();
    assert!(!format!("{net:?}").contains(TOKEN));
    let err = net.get_small(&server.url("/f"), 10).await.unwrap_err();
    assert_eq!(err, NetError::Status(403));
    assert!(!err.to_string().contains(TOKEN));
    // A token that is not a valid header value is refused without showing it.
    let bad = net_for(&server, 5).with_bearer_for_host("localhost", "bad\ntoken");
    let err = bad.expect_err("a token with a line break is refused");
    assert!(!err.to_string().contains("bad"));
}

// ---- time ----------------------------------------------------------------------------------

#[tokio::test]
async fn a_server_that_goes_quiet_times_out_and_leaves_no_file() {
    let server = TlsServer::start(|_| Reply::Stall).await;
    let net = Net::with_test_root_timeouts(
        NetPolicy::for_test_server(&["localhost"], 5),
        &server.root_der,
        Duration::from_millis(300),
        Duration::from_secs(20),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let r = noop_download(&net, &server.url("/f"), &dir.path().join("f"), 1 << 20).await;
    assert_eq!(r, Err(NetError::Timeout));
    assert!(files_in(dir.path()).is_empty());
    assert_eq!(
        net.get_small(&server.url("/f"), 100_000).await,
        Err(NetError::Timeout)
    );
}

#[tokio::test]
async fn small_downloads_have_a_total_deadline_even_when_bytes_keep_coming() {
    let server = TlsServer::start(|_| Reply::Drip).await;
    let net = Net::with_test_root_timeouts(
        NetPolicy::for_test_server(&["localhost"], 5),
        &server.root_der,
        Duration::from_secs(5),
        Duration::from_millis(400),
    )
    .unwrap();
    assert_eq!(
        net.get_small(&server.url("/f"), 1000).await,
        Err(NetError::Timeout)
    );
}

#[tokio::test]
async fn dropping_a_download_leaves_no_file() {
    let server = TlsServer::start(|_| Reply::Drip).await;
    let net = net_for(&server, 5);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("f");
    let r = tokio::time::timeout(
        Duration::from_millis(300),
        noop_download(&net, &server.url("/f"), &dest, 1 << 20),
    )
    .await;
    assert!(r.is_err(), "the download should still be running");
    // On Windows a file that is deleted while a handle is still closing stays visible for a moment.
    for _ in 0..40 {
        if files_in(dir.path()).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(files_in(dir.path()).is_empty());
}

#[tokio::test]
async fn nothing_listening_is_offline() {
    // A port that was free a moment ago.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let server = TlsServer::start(|_| Reply::Ok(vec![])).await;
    let net = net_for(&server, 5);
    let r = net
        .get_small(&url(&format!("https://localhost:{port}/x")), 10)
        .await;
    assert_eq!(r, Err(NetError::Offline));
}

// ---- the certificate -----------------------------------------------------------------------

#[tokio::test]
async fn a_certificate_from_an_unknown_root_is_refused() {
    let trusted = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    let stranger = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    // The client trusts only the root of `trusted`.
    let net = net_for(&trusted, 5);
    assert_eq!(net.get_small(&trusted.url("/x"), 10).await.unwrap(), b"x");
    let r = net.get_small(&stranger.url("/x"), 10).await;
    assert!(matches!(r, Err(NetError::Tls(_))), "{r:?}");
    assert_eq!(
        stranger.hits(),
        0,
        "no request is sent over a connection that is not trusted"
    );
}

#[tokio::test]
async fn the_production_client_does_not_trust_a_test_certificate() {
    let server = TlsServer::start(|_| Reply::Ok(b"x".to_vec())).await;
    // Same policy as the test client, but the built-in roots.
    let net = Net::new(NetPolicy::for_test_server(&["localhost"], 5)).unwrap();
    let r = net.get_small(&server.url("/x"), 10).await;
    assert!(matches!(r, Err(NetError::Tls(_))), "{r:?}");
    assert_eq!(server.hits(), 0);
}

#[test]
fn io_errors_are_told_apart() {
    use hedgerow_core::net_error_from_io;
    let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
    assert_eq!(net_error_from_io(&full), NetError::DiskFull);
    let other = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert!(matches!(
        net_error_from_io(&other),
        NetError::DownloadStorage(_)
    ));
}
