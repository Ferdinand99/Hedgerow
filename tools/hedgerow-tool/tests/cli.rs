//! The command line of hedgerow-tool, end to end: the binary is run as a user (or the Pages job)
//! would run it. The network is a local HTTPS server that stands in for GitHub and the catalog
//! host (the tool is built with the feature `test-support`, which lets it trust the test root and
//! reach `localhost`). All keys are made while the tests run; no key is stored in the repository.

#[path = "../../../crates/core/tests/support/tls_server.rs"]
mod tls_server;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::OnceLock;

use assert_cmd::assert::OutputAssertExt;
use assert_cmd::Command;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_catalog::{generate_keypair, sign, Catalog};
use predicates::prelude::*;
use serde_json::Value;
use tls_server::{Reply, TlsServer};

const PASSWORD: &str = "test";
const NOW: &str = "2026-12-13T00:00:00Z";
/// 2026-12-13T00:00:00Z as seconds since 1970.
const NOW_UNIX: u64 = 1_797_120_000;

// ---- keys and files made for the tests -----------------------------------------------------

struct Key {
    secret: String,
    public: String,
}

fn make_key() -> Key {
    let (secret, public) = generate_keypair(PASSWORD).expect("a key pair");
    Key { secret, public }
}

/// The key of the fake app (`update_pubkey` in the source).
fn app_key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(make_key)
}

/// A key that is nobody's.
fn other_key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(make_key)
}

/// The key of the catalog (a test key; the real ones are not in the tests).
fn catalog_key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(make_key)
}

const WIN_BYTES: &[u8] = b"pretend this is a windows installer, long enough to be a file";
const MAC_BYTES: &[u8] = b"pretend this is a packed mac app, long enough to be a file too";

fn win_sig(key: &Key, version: &str) -> String {
    sign(
        WIN_BYTES,
        &key.secret,
        PASSWORD,
        &format!("timestamp:1\tfile:Nimble Newt_{version}_x64-setup.exe\tversion:{version}"),
    )
    .unwrap()
}

fn mac_sig(key: &Key, version: &str) -> String {
    sign(
        MAC_BYTES,
        &key.secret,
        PASSWORD,
        &format!("timestamp:1\tfile:Nimble Newt.app.tar.gz\tversion:{version}"),
    )
    .unwrap()
}

fn latest_json(version: &str, win: &str, mac: &str) -> String {
    serde_json::json!({
        "version": version,
        "notes": "notes",
        "pub_date": "2026-12-01T00:00:00Z",
        "platforms": {
            "windows-x86_64-nsis": {
                "signature": win,
                "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1"
            },
            "darwin-universal": {
                "signature": mac,
                "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/2"
            }
        }
    })
    .to_string()
}

const LATEST_PATH: &str =
    "/github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json";
const WIN_PATH: &str = "/api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1";
const MAC_PATH: &str = "/api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/2";

type Routes = HashMap<String, Reply>;

/// A correct release of version `version`, signed by the app key.
fn release(version: &str) -> Routes {
    release_signed_by(version, app_key())
}

fn release_signed_by(version: &str, signer: &Key) -> Routes {
    let latest = latest_json(
        version,
        &win_sig(signer, version),
        &mac_sig(signer, version),
    );
    HashMap::from([
        (LATEST_PATH.to_string(), Reply::Ok(latest.into_bytes())),
        (WIN_PATH.to_string(), Reply::Ok(WIN_BYTES.to_vec())),
        (MAC_PATH.to_string(), Reply::Ok(MAC_BYTES.to_vec())),
    ])
}

// ---- the environment of one test -----------------------------------------------------------

struct Env {
    dir: tempfile::TempDir,
    server: TlsServer,
    root_file: PathBuf,
}

impl Env {
    async fn start(routes: Routes) -> Env {
        let server = TlsServer::start(move |req| {
            routes.get(&req.path).cloned().unwrap_or(Reply::Status(404))
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let root_file = dir.path().join("test-root.der");
        std::fs::write(&root_file, &server.root_der).unwrap();
        Env {
            dir,
            server,
            root_file,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// The tool, pointed at the test server.
    fn tool(&self) -> Command {
        let mut cmd = tool();
        cmd.env("HEDGEROW_TOOL_TEST_ROOT", &self.root_file)
            .env("HEDGEROW_TOOL_TEST_PORT", self.server.port.to_string());
        cmd
    }

    /// The source file of the fixture, with the key of the fake app and `tweak` applied.
    fn source(&self, tweak: impl FnOnce(&mut Value)) -> PathBuf {
        let text = include_str!("fixtures/apps.json").replace("__APP_PUBKEY__", &app_key().public);
        let mut value: Value = serde_json::from_str(&text).unwrap();
        tweak(&mut value);
        let path = self.path("apps.json");
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        path
    }

    fn build(&self, source: &Path) -> Command {
        let mut cmd = self.tool();
        cmd.args(["catalog", "build", "--source"])
            .arg(source)
            .arg("--out")
            .arg(self.path("catalog.json"))
            .args(["--now", NOW]);
        cmd
    }

    fn built(&self) -> Catalog {
        serde_json::from_slice(&std::fs::read(self.path("catalog.json")).unwrap()).unwrap()
    }
}

fn tool() -> Command {
    let mut cmd = Command::cargo_bin("hedgerow-tool").unwrap();
    for var in [
        "CATALOG_SIGNING_KEY",
        "CATALOG_SIGNING_KEY_PASSWORD",
        "GITHUB_TOKEN",
        "HEDGEROW_TOOL_TEST_ROOT",
        "HEDGEROW_TOOL_TEST_PORT",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

/// Runs the command without blocking the runtime that the test server lives on.
async fn run(mut cmd: Command) -> Output {
    tokio::task::spawn_blocking(move || cmd.output().expect("the tool starts"))
        .await
        .unwrap()
}

fn minimal_catalog() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/catalog/tests/fixtures/catalog-valid.json"
    ))
    .unwrap()
}

// ---- catalog build -------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn build_fills_versions_and_expiry() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| v["apps"][0]["license_id"] = serde_json::json!("MIT"));
    let out = run(env.build(&source)).await;
    out.assert().success();
    let c = env.built();
    assert_eq!(c.generated_at.to_string(), "2026-12-13T00:00:00Z");
    assert_eq!(c.expires_at.to_string(), "2027-01-12T00:00:00Z");
    assert_eq!(c.apps[0].latest_version, "0.3.0".parse().unwrap());
    assert_eq!(c.apps[0].id.as_str(), "nimble-newt");
    assert_eq!(c.apps[0].license_id.as_deref(), Some("MIT"));
    let platforms = &c.apps[0].platforms;
    assert_eq!(
        platforms.windows_x86_64.as_ref().unwrap().download_bytes,
        Some(WIN_BYTES.len() as u64)
    );
    assert_eq!(
        platforms.darwin_universal.as_ref().unwrap().download_bytes,
        Some(MAC_BYTES.len() as u64)
    );
    assert_eq!(
        c.seq, NOW_UNIX,
        "without a previous catalog the clock is the sequence number"
    );
    // Both installers were fetched and checked.
    let paths: Vec<String> = env.server.requests().into_iter().map(|r| r.path).collect();
    assert!(paths.contains(&WIN_PATH.to_string()) && paths.contains(&MAC_PATH.to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_seq_increases_over_previous() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    // A previous catalog from this very second: the number must still go up.
    let prev = NOW_UNIX + 5;
    let previous = env.path("previous.json");
    std::fs::write(&previous, format!(r#"{{"schema":1,"seq":{prev}}}"#)).unwrap();
    let mut cmd = env.build(&source);
    cmd.arg("--previous").arg(&previous);
    run(cmd).await.assert().success();
    assert_eq!(env.built().seq, prev + 1);

    // A previous catalog from long ago: the clock wins.
    std::fs::write(&previous, r#"{"schema":1,"seq":7}"#).unwrap();
    let mut cmd = env.build(&source);
    cmd.arg("--previous").arg(&previous);
    run(cmd).await.assert().success();
    assert_eq!(env.built().seq, NOW_UNIX);
}

#[tokio::test(flavor = "multi_thread")]
async fn build_reads_previous_from_the_catalog_host() {
    let mut routes = release("0.3.0");
    routes.insert(
        "/hedgerow.tools/catalog/v1/catalog.json".into(),
        Reply::Ok(format!(r#"{{"schema":1,"seq":{}}}"#, NOW_UNIX + 9).into_bytes()),
    );
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.args([
        "--previous",
        "https://hedgerow.tools/catalog/v1/catalog.json",
    ]);
    run(cmd).await.assert().success();
    assert_eq!(env.built().seq, NOW_UNIX + 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn build_without_a_published_catalog_yet_uses_the_clock() {
    // The first run: the catalog host answers 404.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.args([
        "--previous",
        "https://hedgerow.tools/catalog/v1/catalog.json",
    ]);
    run(cmd).await.assert().success();
    assert_eq!(env.built().seq, NOW_UNIX);
}

#[tokio::test(flavor = "multi_thread")]
async fn build_stops_when_previous_is_unreadable() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.arg("--previous").arg(env.path("missing.json"));
    run(cmd)
        .await
        .assert()
        .failure()
        .stderr(contains("previous"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_previous_seq_far_in_the_future() {
    // A seq far above the clock would make every later catalog look like a rollback; the format
    // refuses it, so the build does too.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let previous = env.path("previous.json");
    std::fs::write(
        &previous,
        format!(r#"{{"schema":1,"seq":{}}}"#, NOW_UNIX + 30 * 86400),
    )
    .unwrap();
    let mut cmd = env.build(&source);
    cmd.arg("--previous").arg(&previous);
    run(cmd).await.assert().failure().stderr(contains("seq"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_fails_when_artifact_signature_is_wrong() {
    // The installers are signed with a key that is not the one in the source.
    let env = Env::start(release_signed_by("0.3.0", other_key())).await;
    let source = env.source(|_| {});
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .code(1)
        .stderr(contains("nimble-newt"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_fails_when_the_signed_version_is_not_the_announced_one() {
    // latest.json says 0.3.0 but the files carry the signature of an older release.
    let latest = latest_json(
        "0.3.0",
        &win_sig(app_key(), "0.2.0"),
        &mac_sig(app_key(), "0.2.0"),
    );
    let mut routes = release("0.3.0");
    routes.insert(LATEST_PATH.into(), Reply::Ok(latest.into_bytes()));
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("nimble-newt"))
        .stderr(contains("0.2.0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_fails_when_latest_is_below_min_version() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| v["apps"][0]["min_version"] = "0.4.0".into());
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("min_version"))
        .stderr(contains("nimble-newt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_fails_when_one_app_fails() {
    // The second app has no release at all (404): the whole run stops, nothing is written.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| {
        let mut second = v["apps"][0].clone();
        second["id"] = "patient-partridge".into();
        second["name"] = "Patient Partridge".into();
        second["latest_json_url"] =
            "https://github.com/Ferdinand99/Patient-Partridge/releases/latest/download/latest.json"
                .into();
        v["apps"].as_array_mut().unwrap().push(second);
    });
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("patient-partridge"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_build_leaves_the_old_output_alone() {
    let env = Env::start(release_signed_by("0.3.0", other_key())).await;
    let source = env.source(|_| {});
    std::fs::write(env.path("catalog.json"), b"the catalog of yesterday").unwrap();
    run(env.build(&source)).await.assert().failure();
    assert_eq!(
        std::fs::read(env.path("catalog.json")).unwrap(),
        b"the catalog of yesterday"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_without_artifacts_fetches_only_latest_json() {
    // The pull-request check of the hub repository: no installer is downloaded, and even a
    // wrong signature does not matter.
    let env = Env::start(release_signed_by("0.3.0", other_key())).await;
    let source = env.source(|v| {
        let platforms = &mut v["apps"][0]["platforms"];
        platforms["windows_x86_64"]["download_bytes"] = 123.into();
        platforms["darwin_universal"]["download_bytes"] = 456.into();
    });
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    run(cmd).await.assert().success();
    let catalog = env.built();
    assert_eq!(catalog.apps[0].latest_version, "0.3.0".parse().unwrap());
    let platforms = &catalog.apps[0].platforms;
    assert!(platforms
        .windows_x86_64
        .as_ref()
        .unwrap()
        .download_bytes
        .is_none());
    assert!(platforms
        .darwin_universal
        .as_ref()
        .unwrap()
        .download_bytes
        .is_none());
    let paths: Vec<String> = env.server.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, vec![LATEST_PATH.to_string()]);
}

const TOKEN: &str = "ghp_test_token_0123456789";

fn authorization_of(env: &Env, path: &str) -> Vec<Option<String>> {
    env.server
        .requests()
        .into_iter()
        .filter(|r| r.path == path)
        .map(|r| r.header("authorization").map(String::from))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn build_sends_github_token_to_the_api_host_only() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.env("GITHUB_TOKEN", TOKEN);
    let out = run(cmd).await;
    out.clone().assert().success();
    let bearer = Some(format!("Bearer {TOKEN}"));
    // The installers are asked for at api.github.com; latest.json is at github.com.
    assert_eq!(authorization_of(&env, WIN_PATH), vec![bearer.clone()]);
    assert_eq!(authorization_of(&env, MAC_PATH), vec![bearer]);
    assert_eq!(authorization_of(&env, LATEST_PATH), vec![None]);
    // And the token is not shown anywhere.
    assert!(!String::from_utf8_lossy(&out.stdout).contains(TOKEN));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_without_a_github_token_sends_no_authorization() {
    for token in [None, Some(""), Some("  ")] {
        let env = Env::start(release("0.3.0")).await;
        let source = env.source(|_| {});
        let mut cmd = env.build(&source);
        if let Some(token) = token {
            cmd.env("GITHUB_TOKEN", token);
        }
        run(cmd).await.assert().success();
        for request in env.server.requests() {
            assert_eq!(request.header("authorization"), None, "{}", request.path);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_github_token_does_not_follow_a_redirect_to_another_host() {
    // api.github.com redirects the download of an asset to another host. Here that is 127.0.0.1,
    // another host of the test server.
    let mut routes = release("0.3.0");
    routes.insert(
        WIN_PATH.to_string(),
        Reply::Redirect("https://127.0.0.1:{port}/storage/win".into()),
    );
    routes.insert("/storage/win".to_string(), Reply::Ok(WIN_BYTES.to_vec()));
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.env("GITHUB_TOKEN", TOKEN);
    run(cmd).await.assert().success();
    assert_eq!(
        authorization_of(&env, WIN_PATH),
        vec![Some(format!("Bearer {TOKEN}"))]
    );
    assert_eq!(authorization_of(&env, "/storage/win"), vec![None]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_the_api_host_tells_about_the_token() {
    for status in [403, 429] {
        let mut routes = release("0.3.0");
        routes.insert(WIN_PATH.to_string(), Reply::Status(status));
        let env = Env::start(routes).await;
        let source = env.source(|_| {});

        // Without a token: say that it is probably the limit, and what to do.
        let out = run(env.build(&source)).await;
        out.clone().assert().failure();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(stderr.contains(&format!("status {status}")), "{stderr}");
        assert!(stderr.contains("limit"), "{stderr}");
        assert!(stderr.contains("Set GITHUB_TOKEN"), "{stderr}");

        // With one: do not tell to set it again, and never show it.
        let mut cmd = env.build(&source);
        cmd.env("GITHUB_TOKEN", TOKEN);
        let out = run(cmd).await;
        out.clone().assert().failure();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(stderr.contains("GITHUB_TOKEN is set"), "{stderr}");
        assert!(!stderr.contains("Set GITHUB_TOKEN"), "{stderr}");
        assert!(!stderr.contains(TOKEN), "{stderr}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_github_dot_com_does_not_tell_to_set_the_token() {
    // latest.json is at github.com, which never gets the token.
    for status in [403, 429] {
        let mut routes = release("0.3.0");
        routes.insert(LATEST_PATH.to_string(), Reply::Status(status));
        let env = Env::start(routes).await;
        let source = env.source(|_| {});
        for token in [None, Some(TOKEN)] {
            let mut cmd = env.build(&source);
            if let Some(token) = token {
                cmd.env("GITHUB_TOKEN", token);
            }
            let out = run(cmd).await;
            out.clone().assert().failure();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(stderr.contains(&format!("status {status}")), "{stderr}");
            assert!(stderr.contains("rate limit"), "{stderr}");
            assert!(stderr.contains("only sent to api.github.com"), "{stderr}");
            assert!(stderr.contains("try again later"), "{stderr}");
            assert!(!stderr.contains("Set GITHUB_TOKEN"), "{stderr}");
            assert!(!stderr.contains("GITHUB_TOKEN is set"), "{stderr}");
            assert!(!stderr.contains(TOKEN), "{stderr}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_that_the_api_host_does_not_accept_is_called_wrong_or_expired() {
    let mut routes = release("0.3.0");
    routes.insert(WIN_PATH.to_string(), Reply::Status(401));
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.env("GITHUB_TOKEN", TOKEN);
    let out = run(cmd).await;
    out.clone().assert().failure();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains("status 401"), "{stderr}");
    assert!(stderr.contains("wrong or has expired"), "{stderr}");
    assert!(!stderr.contains(TOKEN), "{stderr}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_github_token_that_is_not_text_is_an_error() {
    use std::os::unix::ffi::OsStrExt;
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.env("GITHUB_TOKEN", std::ffi::OsStr::from_bytes(b"abc\xffdef"));
    let out = run(cmd).await;
    out.clone().assert().failure();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.contains("GITHUB_TOKEN is set but is not valid text"),
        "{stderr}"
    );
    assert!(!stderr.contains("abc"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_token_that_is_not_a_header_value_is_refused_without_showing_it() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.env("GITHUB_TOKEN", "abc\u{1}def");
    let out = run(cmd).await;
    out.clone().assert().failure();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");
    assert!(!stderr.contains("abc"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_checks_only_the_platforms_the_app_has() {
    // A Windows-only app does not need a macOS file.
    let latest = serde_json::json!({
        "version": "0.3.0",
        "platforms": { "windows-x86_64-nsis": {
            "signature": win_sig(app_key(), "0.3.0"),
            "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1" } }
    });
    let mut routes = release("0.3.0");
    routes.insert(
        LATEST_PATH.into(),
        Reply::Ok(latest.to_string().into_bytes()),
    );
    let env = Env::start(routes).await;
    let source = env.source(|v| {
        v["apps"][0]["platforms"]
            .as_object_mut()
            .unwrap()
            .remove("darwin_universal");
    });
    run(env.build(&source)).await.assert().success();
}

#[tokio::test(flavor = "multi_thread")]
async fn build_fails_when_a_declared_platform_has_no_file() {
    let latest = serde_json::json!({
        "version": "0.3.0",
        "platforms": { "windows-x86_64-nsis": {
            "signature": win_sig(app_key(), "0.3.0"),
            "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1" } }
    });
    let mut routes = release("0.3.0");
    routes.insert(
        LATEST_PATH.into(),
        Reply::Ok(latest.to_string().into_bytes()),
    );
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("nimble-newt"))
        .stderr(contains("macOS"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_source_that_sets_latest_version() {
    // The version comes from the release, never from the source.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| v["apps"][0]["latest_version"] = "9.9.9".into());
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("latest_version"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_source_with_a_misspelled_field() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| {
        let app = v["apps"][0].as_object_mut().unwrap();
        let features = app.remove("features").unwrap();
        app.insert("featurs".into(), features);
    });
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("featurs"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_validates_what_it_writes() {
    // An address outside the allowed host passes the source parser and is stopped by the rules
    // of the catalog format before anything is written.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| v["apps"][0]["icon_url"] = "https://example.com/icon.svg".into());
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("icon_url"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_copies_illustration_and_news_newest_first() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    run(cmd).await.assert().success();
    let c = env.built();
    let illustration = c.apps[0].illustration.as_ref().expect("an illustration");
    assert_eq!(
        illustration.light.as_str(),
        "https://hedgerow.tools/assets/apps/nimble-newt-illustration-light.png"
    );
    assert_eq!(
        illustration.dark.as_str(),
        "https://hedgerow.tools/assets/apps/nimble-newt-illustration-dark.png"
    );
    assert_eq!(c.news.len(), 2);
    // Newest nn: the item of 11 December comes before the one of 10 December.
    let nn = &c.news[1];
    assert_eq!(nn.id, "nn-new");
    assert_eq!(nn.app_name, "Nimble Newt");
    assert_eq!(nn.app_id.as_ref().unwrap().as_str(), "nimble-newt");
    assert_eq!(nn.title.en, "Something new");
    assert_eq!(nn.title.nb, "Noe nytt");
    assert_eq!(nn.text.en, "A short line about it.");
    assert_eq!(nn.text.nb, "En kort linje om det.");
    assert_eq!(nn.published_at.to_string(), "2026-12-10T12:00:00Z");
    let art = nn.illustration.as_ref().expect("news illustration");
    assert!(art.light.path().ends_with("-illustration-light.png"));
    assert!(art.dark.path().ends_with("-illustration-dark.png"));
    assert!(nn.link.is_none());
    let vv = &c.news[0];
    assert_eq!(vv.app_name, "Vigilant Vole");
    assert!(vv.app_id.is_none());
    assert_eq!(
        vv.link.as_ref().unwrap().as_str(),
        "https://hedgerow.tools/Vigilant-Vole/"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_leaves_out_illustration_and_news_when_the_source_has_none() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| {
        v["apps"][0].as_object_mut().unwrap().remove("illustration");
        v.as_object_mut().unwrap().remove("news");
    });
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    run(cmd).await.assert().success();
    let text = std::fs::read_to_string(env.path("catalog.json")).unwrap();
    assert!(
        !text.contains("illustration") && !text.contains("news"),
        "{text}"
    );
    let c = env.built();
    assert!(c.apps[0].illustration.is_none() && c.news.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_an_illustration_on_a_foreign_host() {
    let env = Env::start(release("0.3.0")).await;
    let source =
        env.source(|v| v["apps"][0]["illustration"]["dark"] = "https://example.com/d.png".into());
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("illustration.dark"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_news_that_breaks_the_rules() {
    for (field, change) in [
        (
            "news.published_at",
            Box::new(|v: &mut Value| v["news"][0]["published_at"] = "2026-12-13T00:00:01Z".into())
                as Box<dyn FnOnce(&mut Value)>,
        ),
        (
            "news.title.nb",
            Box::new(|v: &mut Value| v["news"][0]["title"]["nb"] = "x".repeat(61).into()),
        ),
        (
            "news.app_id",
            Box::new(|v: &mut Value| v["news"][0]["app_id"] = "no-such-app".into()),
        ),
        (
            "news.link",
            Box::new(|v: &mut Value| v["news"][1]["link"] = "https://example.com/".into()),
        ),
    ] {
        let env = Env::start(release("0.3.0")).await;
        let source = env.source(change);
        run(env.build(&source))
            .await
            .assert()
            .failure()
            .stderr(contains(field));
        assert!(!env.path("catalog.json").exists(), "{field}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_misspelled_field_in_a_news_item() {
    for change in [
        Box::new(|v: &mut Value| {
            let item = v["news"][1].as_object_mut().unwrap();
            let link = item.remove("link").unwrap();
            item.insert("lnik".into(), link);
        }) as Box<dyn FnOnce(&mut Value)>,
        Box::new(|v: &mut Value| v["news"][0]["title"]["fr"] = "Quelque chose".into()),
        Box::new(|v: &mut Value| v["news"][0]["illustration"]["darkk"] = "x".into()),
        Box::new(|v: &mut Value| v["apps"][0]["illustration"]["ligth"] = "x".into()),
    ] {
        let env = Env::start(release("0.3.0")).await;
        let source = env.source(change);
        run(env.build(&source))
            .await
            .assert()
            .failure()
            .stderr(contains("not valid"));
        assert!(!env.path("catalog.json").exists());
    }
}

// ---- news from releases --------------------------------------------------------------------

const VOLE_BODY: &str = "## [0.19.0](https://github.com/Ferdinand99/Vigilant-Vole/compare/v0.18.1...v0.19.0) (2026-12-12)\n\n\n### Features\n\n* **kit:** move vole-kit and Vigilant Vole to jiff 1 ([#124](https://github.com/Ferdinand99/Vigilant-Vole/issues/124)) ([bbded34](https://github.com/Ferdinand99/Vigilant-Vole/commit/bbded341d64ef90fc858389890a6bea956dc339a))\n* the Hedgerow side menu and Ferret-style pages ([#126](https://github.com/Ferdinand99/Vigilant-Vole/issues/126)) ([3ad7695](https://github.com/Ferdinand99/Vigilant-Vole/commit/3ad7695fd43d4e8b6f83a22b0c9cdbf13943a1af))\n\n\n### Bug Fixes\n\n* **kit:** stop a stranger from holding back a user's sign-in code ([#114](https://github.com/Ferdinand99/Vigilant-Vole/issues/114))";
const FERRET_BODY: &str = "## [0.15.0](https://github.com/Ferdinand99/Faithful-Ferret/compare/v0.14.0...v0.15.0) (2026-12-03)\n\n\n### Features\n\n* share single items between accounts ([#354](https://github.com/Ferdinand99/Faithful-Ferret/issues/354)) ([d866aef](https://github.com/Ferdinand99/Faithful-Ferret/commit/d866aef9f4859cabd84c95a5478471980e116493))";
const FIXES_BODY: &str = "## [0.3.1](https://github.com/Ferdinand99/Keen-Kestrel/compare/v0.3.0...v0.3.1) (2026-11-02)\n\n\n### Bug Fixes\n\n* **api:** keep the order of the events ([#12](https://github.com/Ferdinand99/Keen-Kestrel/issues/12))";

fn releases_path(repo: &str) -> String {
    format!("/api.github.com/repos/Ferdinand99/{repo}/releases?per_page=30")
}

/// One release as the GitHub API lists it (more fields than the tool reads).
fn gh_release(tag: &str, published: &str, body: &str, draft: bool, prerelease: bool) -> Value {
    serde_json::json!({
        "id": 1, "tag_name": tag, "name": tag, "draft": draft, "prerelease": prerelease,
        "created_at": published, "published_at": published, "body": body,
        "author": { "login": "someone" }, "assets": [ { "name": "x.zip", "size": 3 } ],
    })
}

fn releases_reply(releases: Vec<Value>) -> Reply {
    Reply::Ok(serde_json::to_vec(&releases).unwrap())
}

fn vole_releases() -> Reply {
    releases_reply(vec![
        gh_release("v0.20.0", "2026-12-13T09:00:00Z", "pre", false, true),
        gh_release(
            "vole-kit-v0.11.0",
            "2026-12-12T14:28:49Z",
            "kit",
            false,
            false,
        ),
        gh_release("v0.19.0", "2026-12-12T14:04:32Z", VOLE_BODY, false, false),
        gh_release("v0.18.1", "2026-11-19T19:08:24Z", "old", false, false),
    ])
}

fn source_entry(id: &str, name: &str, repo: &str) -> Value {
    serde_json::json!({
        "id": id, "app_name": name, "repo": format!("Ferdinand99/{repo}"), "tag_prefix": "v",
        "app_id": null,
        "illustration": {
            "light": format!("https://hedgerow.tools/assets/apps/{id}-illustration-light.png"),
            "dark": format!("https://hedgerow.tools/assets/apps/{id}-illustration-light.png"),
        },
        "link": null,
    })
}

/// The fixture without its hand-written news, with these news sources.
fn with_sources(v: &mut Value, sources: Vec<Value>) {
    v.as_object_mut().unwrap().remove("news");
    v["news_sources"] = Value::Array(sources);
}

async fn build_news(routes: Routes, tweak: impl FnOnce(&mut Value)) -> (Env, Output) {
    let mut all = release("0.3.0");
    all.extend(routes);
    let env = Env::start(all).await;
    let source = env.source(tweak);
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    let out = run(cmd).await;
    (env, out)
}

/// Like [`build_news`], with a previous catalog (a file) that has these news items.
async fn build_news_after(
    routes: Routes,
    previous_news: Vec<Value>,
    tweak: impl FnOnce(&mut Value),
) -> (Env, Output) {
    let mut all = release("0.3.0");
    all.extend(routes);
    let env = Env::start(all).await;
    let source = env.source(tweak);
    let previous = env.path("previous.json");
    let text = serde_json::json!({ "schema": 1, "seq": 5, "news": previous_news });
    std::fs::write(&previous, serde_json::to_vec(&text).unwrap()).unwrap();
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts").arg("--previous").arg(&previous);
    let out = run(cmd).await;
    (env, out)
}

fn old_item(id: &str, published: &str) -> Value {
    serde_json::json!({
        "id": id, "app_name": "Vigilant Vole",
        "title": { "en": "Vigilant Vole 0.18.1", "nb": "Vigilant Vole 0.18.1" },
        "text": { "en": "Bug fixes and improvements.", "nb": "Feilrettinger og forbedringer." },
        "published_at": published,
    })
}

/// A change to a JSON value, for a table of cases.
type Tweak = Box<dyn FnOnce(&mut Value)>;

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn build_makes_news_from_the_latest_releases() {
    let routes = HashMap::from([
        (releases_path("Vigilant-Vole"), vole_releases()),
        (
            releases_path("Faithful-Ferret"),
            releases_reply(vec![gh_release(
                "v0.15.0",
                "2026-12-03T13:47:24Z",
                FERRET_BODY,
                false,
                false,
            )]),
        ),
    ]);
    let (env, out) = build_news(routes, |v| {
        let mut ferret = source_entry("faithful-ferret", "Faithful Ferret", "Faithful-Ferret");
        ferret["link"] = "https://hedgerow.tools/Faithful-Ferret/".into();
        with_sources(
            v,
            vec![
                source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole"),
                ferret,
            ],
        );
    })
    .await;
    out.clone().assert().success();
    let c = env.built();
    assert_eq!(c.news.len(), 2, "{}", stderr_of(&out));
    // Newest first.
    let vole = &c.news[0];
    assert_eq!(vole.id, "vigilant-vole-0-19-0");
    assert_eq!(vole.app_name, "Vigilant Vole");
    assert_eq!(vole.title.en, "Vigilant Vole 0.19.0");
    assert_eq!(vole.title.nb, "Vigilant Vole 0.19.0");
    assert_eq!(
        vole.text.en,
        "The Hedgerow side menu and Ferret-style pages."
    );
    assert_eq!(vole.text.nb, vole.text.en);
    assert_eq!(vole.published_at.to_string(), "2026-12-12T14:04:32Z");
    assert!(vole.app_id.is_none() && vole.link.is_none());
    assert!(vole.illustration.is_some());
    let ferret = &c.news[1];
    assert_eq!(ferret.id, "faithful-ferret-0-15-0");
    assert_eq!(ferret.text.en, "Share single items between accounts.");
    assert_eq!(
        ferret.link.as_ref().unwrap().as_str(),
        "https://hedgerow.tools/Faithful-Ferret/"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_without_a_feature_says_bug_fixes_in_each_language() {
    let routes = HashMap::from([(
        releases_path("Keen-Kestrel"),
        releases_reply(vec![
            gh_release("v0.3.1", "2026-11-02T10:00:00Z", FIXES_BODY, false, false),
            gh_release("v0.3.0", "2026-11-01T10:00:00Z", "", false, false),
        ]),
    )]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry("keen-kestrel", "Keen Kestrel", "Keen-Kestrel")],
        );
    })
    .await;
    out.assert().success();
    let item = &env.built().news[0];
    assert_eq!(item.text.en, "Bug fixes and improvements.");
    assert_eq!(item.text.nb, "Feilrettinger og forbedringer.");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_from_a_body_with_no_sections_or_no_body() {
    let mut no_body = gh_release("v1.0.0", "2026-11-02T10:00:00Z", "", false, false);
    no_body["body"] = Value::Null;
    let routes = HashMap::from([
        (
            releases_path("Keen-Kestrel"),
            releases_reply(vec![gh_release(
                "v0.3.1",
                "2026-11-02T10:00:00Z",
                "Just words.",
                false,
                false,
            )]),
        ),
        (releases_path("Wise-Wren"), releases_reply(vec![no_body])),
    ]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![
                source_entry("keen-kestrel", "Keen Kestrel", "Keen-Kestrel"),
                source_entry("wise-wren", "Wise Wren", "Wise-Wren"),
            ],
        );
    })
    .await;
    out.assert().success();
    let c = env.built();
    assert_eq!(c.news.len(), 2);
    assert!(c
        .news
        .iter()
        .all(|n| n.text.en == "Bug fixes and improvements."));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_override_replaces_the_text_of_that_version_only() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let over = |version: &str| {
        serde_json::json!([{
            "source": "vigilant-vole", "version": version,
            "title": { "en": "A new menu", "nb": "En ny meny" },
            "text": { "en": "Find your way faster.", "nb": "Finn fram raskere." },
        }])
    };
    let (env, out) = build_news(routes.clone(), |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news_overrides"] = over("0.19.0");
    })
    .await;
    out.assert().success();
    let item = &env.built().news[0];
    assert_eq!(item.id, "vigilant-vole-0-19-0");
    assert_eq!(item.title.nb, "En ny meny");
    assert_eq!(item.text.en, "Find your way faster.");
    assert_eq!(item.text.nb, "Finn fram raskere.");
    // An override for another version is not used.
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news_overrides"] = over("0.18.1");
    })
    .await;
    out.assert().success();
    assert_eq!(env.built().news[0].title.en, "Vigilant Vole 0.19.0");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_stops_for_an_override_that_breaks_a_rule() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news_overrides"] = serde_json::json!([{
            "source": "vigilant-vole", "version": "0.19.0",
            "title": { "en": "x".repeat(61), "nb": "ok" },
            "text": { "en": "ok", "nb": "ok" },
        }]);
    })
    .await;
    out.assert().failure().stderr(contains("news.title.en"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_leaves_out_a_source_that_cannot_be_read_and_goes_on() {
    // Ferret: 404. Kestrel: not JSON. Wren: no matching tag (silently). Vole: fine.
    let routes = HashMap::from([
        (releases_path("Vigilant-Vole"), vole_releases()),
        (
            releases_path("Keen-Kestrel"),
            Reply::Ok(b"<html>not json</html>".to_vec()),
        ),
        (
            releases_path("Wise-Wren"),
            releases_reply(vec![gh_release(
                "wren-v1.0.0",
                "2026-11-02T10:00:00Z",
                "x",
                false,
                false,
            )]),
        ),
    ]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![
                source_entry("faithful-ferret", "Faithful Ferret", "Faithful-Ferret"),
                source_entry("keen-kestrel", "Keen Kestrel", "Keen-Kestrel"),
                source_entry("wise-wren", "Wise Wren", "Wise-Wren"),
                source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole"),
            ],
        );
    })
    .await;
    out.clone()
        .assert()
        .success()
        .stderr(contains("news source faithful-ferret"))
        .stderr(contains("news source keen-kestrel"))
        .stderr(contains("it is left out"));
    assert!(!stderr_of(&out).contains("news source wise-wren"));
    let c = env.built();
    assert_eq!(c.news.len(), 1);
    assert_eq!(c.news[0].id, "vigilant-vole-0-19-0");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_stops_for_a_news_source_that_breaks_a_rule() {
    // Written by hand, so a mistake stops the build even when the releases could not be read.
    let changes: Vec<Tweak> = vec![
        Box::new(|s: &mut Value| s["app_id"] = "no-such-app".into()),
        Box::new(|s: &mut Value| s["app_name"] = "x".repeat(41).into()),
        Box::new(|s: &mut Value| s["app_name"] = " padded ".into()),
        Box::new(|s: &mut Value| s["link"] = "https://example.com/".into()),
        Box::new(|s: &mut Value| s["illustration"]["dark"] = "https://example.com/d.png".into()),
        Box::new(|s: &mut Value| {
            s["app_id"] = "nimble-newt".into();
            s["link"] = "https://hedgerow.tools/Nimble-Newt/".into();
        }),
    ];
    for change in changes {
        let (env, out) = build_news(HashMap::new(), |v| {
            let mut source = source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole");
            change(&mut source);
            with_sources(v, vec![source]);
        })
        .await;
        out.assert()
            .failure()
            .stderr(contains("news_sources vigilant-vole"));
        assert!(!env.path("catalog.json").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn build_stops_for_an_override_that_breaks_a_rule_even_for_a_version_not_out_yet() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news_overrides"] = serde_json::json!([{
            "source": "vigilant-vole", "version": "9.9.9",
            "title": { "en": "ok", "nb": "x".repeat(61) },
            "text": { "en": "ok", "nb": "ok" },
        }]);
    })
    .await;
    out.assert()
        .failure()
        .stderr(contains("news_overrides vigilant-vole 9.9.9"))
        .stderr(contains("news.title.nb"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_stops_for_hand_written_news_that_breaks_a_rule() {
    let item = |i: usize| {
        serde_json::json!({
            "id": format!("manual-{i:02}"), "app_name": "Someone",
            "title": { "en": "t", "nb": "t" }, "text": { "en": "t", "nb": "t" },
            "published_at": format!("2026-12-{:02}T00:00:00Z", i + 1),
        })
    };
    let cases: Vec<(&str, Tweak)> = vec![
        (
            "13 items",
            Box::new(move |v: &mut Value| v["news"] = Value::Array((0..13).map(item).collect())),
        ),
        (
            "listed twice",
            Box::new(move |v: &mut Value| v["news"] = Value::Array(vec![item(1), item(1)])),
        ),
        // The oldest item breaks a rule and would have been cut off if nothing checked it.
        (
            "news.title.en",
            Box::new(move |v: &mut Value| {
                let mut items: Vec<Value> = (1..12).map(item).collect();
                let mut bad = item(0);
                bad["title"]["en"] = "x".repeat(61).into();
                items.push(bad);
                v["news"] = Value::Array(items);
            }),
        ),
    ];
    for (needle, change) in cases {
        let (env, out) = build_news(HashMap::new(), |v| {
            with_sources(v, vec![]);
            change(v);
        })
        .await;
        out.assert().failure().stderr(contains(needle));
        assert!(!env.path("catalog.json").exists(), "{needle}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn build_leaves_out_an_item_whose_text_comes_from_a_release_that_breaks_a_rule() {
    // The app name is fine, but with the version the title is longer than 60 characters.
    let name = "n".repeat(40);
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry("vigilant-vole", &name, "Vigilant-Vole")],
        );
    })
    .await;
    // "<40 characters> 0.19.0" is 47: fits. Use a version that does not.
    out.assert().success();
    assert_eq!(env.built().news.len(), 1);
    let routes = HashMap::from([(
        releases_path("Vigilant-Vole"),
        releases_reply(vec![gh_release(
            "v1000000000.1000000000.1000000000",
            "2026-12-12T00:00:00Z",
            "",
            false,
            false,
        )]),
    )]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry("vigilant-vole", &name, "Vigilant-Vole")],
        );
    })
    .await;
    out.clone()
        .assert()
        .success()
        .stderr(contains("breaks a rule"));
    assert!(env.built().news.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_skips_a_reply_over_the_size_limit() {
    let too_big = Reply::Ok(vec![b' '; (4 << 20) + 1]);
    let routes = HashMap::from([
        (releases_path("Faithful-Ferret"), too_big),
        (releases_path("Vigilant-Vole"), vole_releases()),
    ]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![
                source_entry("faithful-ferret", "Faithful Ferret", "Faithful-Ferret"),
                source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole"),
            ],
        );
    })
    .await;
    out.assert()
        .success()
        .stderr(contains("news source faithful-ferret"));
    let c = env.built();
    assert_eq!(c.news.len(), 1);
    assert_eq!(c.news[0].id, "vigilant-vole-0-19-0");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_keeps_the_item_of_the_previous_catalog_when_the_releases_cannot_be_read() {
    // Ferret: 404 now, an item before. Kestrel: 404 now, an item before that breaks a rule.
    // Wren: 404 now, nothing before. Vole: readable, so the old item is not used.
    let mut bad_old = old_item("keen-kestrel-0-3-0", "2026-11-01T00:00:00Z");
    bad_old["title"]["en"] = "x".repeat(61).into();
    let previous = vec![
        old_item("faithful-ferret-0-14-0", "2026-11-01T00:00:00Z"),
        old_item("faithful-ferret-0-13-0", "2026-10-01T00:00:00Z"),
        // Another source whose id only starts with this one's, and one that is not a version.
        old_item("faithful-ferret-kit-0-1-0", "2026-11-20T00:00:00Z"),
        bad_old,
        old_item("vigilant-vole-0-18-1", "2026-11-19T19:08:24Z"),
    ];
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news_after(routes, previous, |v| {
        with_sources(
            v,
            vec![
                source_entry("faithful-ferret", "Faithful Ferret", "Faithful-Ferret"),
                source_entry("keen-kestrel", "Keen Kestrel", "Keen-Kestrel"),
                source_entry("wise-wren", "Wise Wren", "Wise-Wren"),
                source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole"),
            ],
        );
    })
    .await;
    out.clone().assert().success().stderr(contains(
        "the item faithful-ferret-0-14-0 of the previous catalog is kept",
    ));
    let ids: Vec<String> = env.built().news.iter().map(|n| n.id.clone()).collect();
    assert_eq!(
        ids,
        vec!["vigilant-vole-0-19-0", "faithful-ferret-0-14-0"],
        "{}",
        stderr_of(&out)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_belongs_to_an_app_of_the_catalog_when_it_names_one() {
    let routes = HashMap::from([(
        releases_path("Nimble-Newt"),
        releases_reply(vec![gh_release(
            "v0.3.0",
            "2026-12-01T00:00:00Z",
            FERRET_BODY,
            false,
            false,
        )]),
    )]);
    let (env, out) = build_news(routes, |v| {
        let mut source = source_entry("nimble-newt", "Nimble Newt", "Nimble-Newt");
        source["app_id"] = "nimble-newt".into();
        with_sources(v, vec![source]);
    })
    .await;
    out.assert().success();
    assert_eq!(
        env.built().news[0].app_id.as_ref().unwrap().as_str(),
        "nimble-newt"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_clamps_a_release_time_in_the_future_to_the_build_time() {
    let routes = HashMap::from([(
        releases_path("Vigilant-Vole"),
        releases_reply(vec![gh_release(
            "v0.19.0",
            "2027-06-01T00:00:00Z",
            VOLE_BODY,
            false,
            false,
        )]),
    )]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
    })
    .await;
    out.assert().success();
    assert_eq!(env.built().news[0].published_at.to_string(), NOW);
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_mixes_hand_written_items_and_cuts_to_twelve() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        let items: Vec<Value> = (0..12)
            .map(|i| {
                serde_json::json!({
                    "id": format!("manual-{i:02}"), "app_name": "Someone",
                    "title": { "en": "t", "nb": "t" }, "text": { "en": "t", "nb": "t" },
                    "published_at": format!("2026-12-{:02}T00:00:00Z", i + 1),
                })
            })
            .collect();
        v["news"] = Value::Array(items);
    })
    .await;
    out.assert().success();
    let c = env.built();
    assert_eq!(c.news.len(), 12);
    // The release of 12 December 14:04 is newer than every hand-written item, and manual-11 (12 Dec 00:00) comes next.
    assert_eq!(c.news[0].id, "vigilant-vole-0-19-0");
    assert_eq!(c.news[1].id, "manual-11");
    // The oldest hand-written item no longer fits.
    assert!(c.news.iter().all(|n| n.id != "manual-00"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_keeps_a_hand_written_item_with_the_id_of_a_generated_one() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let (env, out) = build_news(routes, |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news"] = serde_json::json!([{
            "id": "vigilant-vole-0-19-0", "app_name": "Vigilant Vole",
            "title": { "en": "Mine", "nb": "Min" }, "text": { "en": "By hand.", "nb": "For hånd." },
            "published_at": "2026-12-01T00:00:00Z",
        }]);
    })
    .await;
    out.assert().success();
    let c = env.built();
    assert_eq!(c.news.len(), 1);
    assert_eq!(c.news[0].title.en, "Mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_news_source_outside_the_account_of_the_apps() {
    for repo in ["Someone/Vigilant-Vole", "Ferdinand99/../x"] {
        let (env, out) = build_news(HashMap::new(), |v| {
            let mut source = source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole");
            source["repo"] = repo.into();
            with_sources(v, vec![source]);
        })
        .await;
        out.assert().failure().stderr(contains("repo must be"));
        assert!(!env.path("catalog.json").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_misspelled_field_in_a_news_source_or_override() {
    let (_, out) = build_news(HashMap::new(), |v| {
        let mut source = source_entry("vigilant-vole", "Vigilant Vole", "Vigilant-Vole");
        let prefix = source
            .as_object_mut()
            .unwrap()
            .remove("tag_prefix")
            .unwrap();
        source["tag_prefx"] = prefix;
        with_sources(v, vec![source]);
    })
    .await;
    out.assert().failure().stderr(contains("tag_prefx"));
    let (_, out) = build_news(HashMap::new(), |v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
        v["news_overrides"] = serde_json::json!([{
            "source": "vigilant-vole", "version": "0.19.0", "titel": {},
            "title": { "en": "a", "nb": "b" }, "text": { "en": "a", "nb": "b" },
        }]);
    })
    .await;
    out.assert().failure().stderr(contains("titel"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_asks_for_the_list_of_releases_as_json_and_for_installers_as_files() {
    // The API of GitHub answers a list of releases with 415 to the media type that a file is
    // asked for, so the two requests must differ.
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let mut all = release("0.3.0");
    all.extend(routes);
    let env = Env::start(all).await;
    let source = env.source(|v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
    });
    run(env.build(&source)).await.assert().success();
    let accept_of = |path: &str| -> Vec<Option<String>> {
        env.server
            .requests()
            .into_iter()
            .filter(|r| r.path == path)
            .map(|r| r.header("accept").map(String::from))
            .collect()
    };
    assert_eq!(
        accept_of(&releases_path("Vigilant-Vole")),
        vec![Some("application/vnd.github+json".to_string())]
    );
    let file = Some("application/octet-stream".to_string());
    assert_eq!(accept_of(WIN_PATH), vec![file.clone()]);
    assert_eq!(accept_of(LATEST_PATH), vec![file]);
}

#[tokio::test(flavor = "multi_thread")]
async fn build_news_sends_the_token_to_the_api_host_like_the_other_requests() {
    let routes = HashMap::from([(releases_path("Vigilant-Vole"), vole_releases())]);
    let mut all = release("0.3.0");
    all.extend(routes);
    let env = Env::start(all).await;
    let source = env.source(|v| {
        with_sources(
            v,
            vec![source_entry(
                "vigilant-vole",
                "Vigilant Vole",
                "Vigilant-Vole",
            )],
        );
    });
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts").env("GITHUB_TOKEN", TOKEN);
    let out = run(cmd).await;
    out.clone().assert().success();
    assert_eq!(
        authorization_of(&env, &releases_path("Vigilant-Vole")),
        vec![Some(format!("Bearer {TOKEN}"))]
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains(TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_takes_revoked_keys_from_the_source() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| v["revoked_key_ids"] = serde_json::json!(["E7620F1842B4E81F"]));
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    run(cmd).await.assert().success();
    assert_eq!(
        env.built().revoked_key_ids,
        vec!["E7620F1842B4E81F".to_string()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn build_refuses_a_release_host_outside_the_allowlist() {
    // The source points `latest.json` at a host that the release policy does not know.
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|v| {
        v["apps"][0]["latest_json_url"] = "https://example.com/Ferdinand99/x/latest.json".into()
    });
    run(env.build(&source)).await.assert().failure();
    assert!(env.server.requests().is_empty());
}

// ---- catalog sign and verify ---------------------------------------------------------------

fn signed_catalog(dir: &Path, key: &Key) -> (PathBuf, PathBuf) {
    let catalog = dir.join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    let sig = dir.join("catalog.json.sig");
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(&sig)
        .env("CATALOG_SIGNING_KEY", &key.secret)
        .env("CATALOG_SIGNING_KEY_PASSWORD", PASSWORD)
        .assert()
        .success();
    (catalog, sig)
}

fn write_pub(dir: &Path, key: &Key) -> PathBuf {
    let path = dir.join("test.pub");
    std::fs::write(&path, format!("{}\n", key.public)).unwrap();
    path
}

#[test]
fn sign_then_verify_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), catalog_key());
    let public = write_pub(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .success()
        .stdout(contains("seq 1000"));
}

#[test]
fn sign_writes_seq_and_file_name_into_the_trusted_comment() {
    let dir = tempfile::tempdir().unwrap();
    let (_, sig) = signed_catalog(dir.path(), catalog_key());
    let text = String::from_utf8(
        STANDARD
            .decode(std::fs::read_to_string(sig).unwrap().trim())
            .unwrap(),
    )
    .unwrap();
    let comment = text
        .lines()
        .find_map(|l| l.strip_prefix("trusted comment: "))
        .expect("a trusted comment");
    let fields: Vec<&str> = comment.split('\t').collect();
    assert_eq!(fields.len(), 3, "{comment}");
    assert!(fields[0]
        .strip_prefix("timestamp:")
        .unwrap()
        .parse::<u64>()
        .is_ok());
    assert_eq!(fields[1], "file:catalog.json");
    assert_eq!(fields[2], "seq:1000");
}

#[test]
fn verify_rejects_tampered_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), catalog_key());
    let public = write_pub(dir.path(), catalog_key());
    let mut bytes = std::fs::read(&catalog).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&catalog, bytes).unwrap();
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .failure()
        .code(1);
}

#[test]
fn verify_rejects_a_signature_of_another_key() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), other_key());
    let public = write_pub(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .failure()
        .stderr(contains("not trusted"));
}

#[test]
fn verify_rejects_a_signed_catalog_that_breaks_the_rules() {
    // Correctly signed, but the format refuses it: the signature alone is not enough.
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    let mut value: Value = serde_json::from_slice(&minimal_catalog()).unwrap();
    value["apps"][0]["icon_url"] = "https://example.com/icon.png".into();
    let bytes = serde_json::to_vec(&value).unwrap();
    std::fs::write(&catalog, &bytes).unwrap();
    let sig = dir.path().join("catalog.json.sig");
    std::fs::write(
        &sig,
        sign(
            &bytes,
            &catalog_key().secret,
            PASSWORD,
            "timestamp:1\tfile:catalog.json",
        )
        .unwrap(),
    )
    .unwrap();
    let public = write_pub(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .failure()
        .stderr(contains("icon_url"));
}

#[test]
fn verify_embedded_rejects_a_catalog_signed_with_a_test_key() {
    // The embedded keys are the real public keys; a test key is not one of them.
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--embedded")
        .assert()
        .failure()
        .code(1);
}

#[test]
fn verify_needs_a_key_source() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .assert()
        .failure()
        .code(2);
}

#[test]
fn verify_pubkey_file_that_is_not_a_key_fails_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let (catalog, sig) = signed_catalog(dir.path(), catalog_key());
    let public = dir.path().join("placeholder.pub");
    std::fs::write(&public, "REPLACE_WITH_CATALOG_PRIMARY_KEY").unwrap();
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .failure()
        .stderr(contains("placeholder"));
}

#[test]
fn sign_without_key_env_fails_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("catalog.json.sig"))
        .env("CATALOG_SIGNING_KEY_PASSWORD", PASSWORD)
        .assert()
        .failure()
        .stderr(contains("CATALOG_SIGNING_KEY"));
    assert!(!dir.path().join("catalog.json.sig").exists());
}

#[test]
fn sign_without_password_env_fails_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("catalog.json.sig"))
        .env("CATALOG_SIGNING_KEY", &catalog_key().secret)
        .assert()
        .failure()
        .stderr(contains("CATALOG_SIGNING_KEY_PASSWORD"));
}

#[test]
fn sign_with_wrong_password_fails_without_showing_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    let assert = tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("catalog.json.sig"))
        .env("CATALOG_SIGNING_KEY", &catalog_key().secret)
        .env("CATALOG_SIGNING_KEY_PASSWORD", "not the password")
        .assert()
        .failure()
        .stderr(contains("password"));
    let output = assert.get_output();
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(&catalog_key().secret));
        assert!(!text.contains("not the password"));
    }
}

#[test]
fn sign_refuses_a_catalog_that_breaks_the_rules() {
    // Nothing is signed that the launcher would refuse anyway.
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, br#"{"schema":2}"#).unwrap();
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("catalog.json.sig"))
        .env("CATALOG_SIGNING_KEY", &catalog_key().secret)
        .env("CATALOG_SIGNING_KEY_PASSWORD", PASSWORD)
        .assert()
        .failure();
    assert!(!dir.path().join("catalog.json.sig").exists());
}

// ---- sign-file and verify-file -------------------------------------------------------------

const ZIP_NAME: &str = "Hedgerow_0.1.0_windows_x86_64.zip";

fn write_release_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let bytes: Vec<u8> = (0..70_000u32)
        .map(|i| (i.wrapping_mul(31) % 251) as u8)
        .collect();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn sign_file(file: &Path, version: &str, key: &Key) -> Command {
    let mut cmd = tool();
    cmd.args(["sign-file", "--in"])
        .arg(file)
        .args(["--version", version, "--key-env", "HEDGEROW_TEST_KEY"])
        .env("HEDGEROW_TEST_KEY", &key.secret)
        .env("HEDGEROW_TEST_KEY_PASSWORD", PASSWORD);
    cmd
}

fn verify_file(file: &Path, version: &str, kind: &str, public: &Path) -> Command {
    let mut cmd = tool();
    let mut sig = file.as_os_str().to_owned();
    sig.push(".sig");
    cmd.args(["verify-file", "--in"])
        .arg(file)
        .arg("--sig")
        .arg(sig)
        .args(["--version", version, "--kind", kind])
        .arg("--pubkey-file")
        .arg(public);
    cmd
}

#[test]
fn sign_file_writes_version_into_trusted_comment() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    let public = write_pub(dir.path(), catalog_key());
    sign_file(&file, "0.1.0", catalog_key()).assert().success();

    let sig_path = dir.path().join(format!("{ZIP_NAME}.sig"));
    let text = String::from_utf8(
        STANDARD
            .decode(std::fs::read_to_string(sig_path).unwrap().trim())
            .unwrap(),
    )
    .unwrap();
    let comment = text
        .lines()
        .find_map(|l| l.strip_prefix("trusted comment: "))
        .unwrap();
    let fields: Vec<&str> = comment.split('\t').collect();
    assert!(fields[0].starts_with("timestamp:"));
    assert_eq!(fields[1], format!("file:{ZIP_NAME}"));
    assert_eq!(fields[2], "version:0.1.0");

    verify_file(&file, "0.1.0", "launcher-zip", &public)
        .assert()
        .success()
        .stdout(contains(ZIP_NAME));
    verify_file(&file, "0.1.1", "launcher-zip", &public)
        .assert()
        .failure()
        .code(1)
        .stderr(contains("version"));
}

#[test]
fn verify_file_rejects_the_wrong_kind_of_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    let public = write_pub(dir.path(), catalog_key());
    sign_file(&file, "0.1.0", catalog_key()).assert().success();
    for kind in ["nsis", "app"] {
        verify_file(&file, "0.1.0", kind, &public)
            .assert()
            .failure();
    }
}

#[test]
fn verify_file_rejects_a_changed_file_and_another_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    let public = write_pub(dir.path(), catalog_key());
    let other_public = dir.path().join("other.pub");
    std::fs::write(&other_public, &other_key().public).unwrap();
    sign_file(&file, "0.1.0", catalog_key()).assert().success();

    verify_file(&file, "0.1.0", "launcher-zip", &other_public)
        .assert()
        .failure();

    let mut bytes = std::fs::read(&file).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&file, bytes).unwrap();
    verify_file(&file, "0.1.0", "launcher-zip", &public)
        .assert()
        .failure();
}

#[test]
fn verify_file_accepts_the_three_kinds_by_their_file_names() {
    let dir = tempfile::tempdir().unwrap();
    let public = write_pub(dir.path(), catalog_key());
    // The two kinds that the launcher's own releases are made of are signed by the tool.
    for (name, kind) in [
        ("Hedgerow_0.2.0_windows_x86_64.zip", "launcher-zip"),
        ("Hedgerow.app.tar.gz", "app"),
    ] {
        let file = write_release_file(dir.path(), name);
        sign_file(&file, "0.2.0", catalog_key()).assert().success();
        verify_file(&file, "0.2.0", kind, &public)
            .assert()
            .success();
    }
    // The installer of an app is signed by the app's own key (here: made by hand) and is only
    // verified by the tool.
    let file = write_release_file(dir.path(), "Fake App_0.2.0_x64-setup.exe");
    let bytes = std::fs::read(&file).unwrap();
    let sig = sign(
        &bytes,
        &catalog_key().secret,
        PASSWORD,
        "timestamp:1\tfile:Fake App_0.2.0_x64-setup.exe\tversion:0.2.0",
    )
    .unwrap();
    std::fs::write(dir.path().join("Fake App_0.2.0_x64-setup.exe.sig"), sig).unwrap();
    verify_file(&file, "0.2.0", "nsis", &public)
        .assert()
        .success();
}

#[test]
fn sign_file_does_not_sign_app_installers() {
    // The update key signs what the launcher updates itself with, and no installer of an app.
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), "Fake App_0.2.0_x64-setup.exe");
    sign_file(&file, "0.2.0", catalog_key())
        .assert()
        .failure()
        .stderr(contains("not the name of a release file"));
    assert!(!dir.path().join("Fake App_0.2.0_x64-setup.exe.sig").exists());
}

#[test]
fn sign_file_refuses_a_file_name_that_is_no_release_file() {
    // The key signs release files, not whatever it is asked to sign.
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), "notes.txt");
    sign_file(&file, "0.1.0", catalog_key())
        .assert()
        .failure()
        .stderr(contains("notes.txt"));
    assert!(!dir.path().join("notes.txt.sig").exists());
    let file = write_release_file(dir.path(), "catalog.json");
    sign_file(&file, "0.1.0", catalog_key()).assert().failure();
}

#[test]
fn sign_file_refuses_a_bad_version() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    sign_file(&file, "not-a-version", catalog_key())
        .assert()
        .failure()
        .stderr(contains("version"));
}

#[test]
fn sign_file_without_key_env_fails_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    let mut cmd = sign_file(&file, "0.1.0", catalog_key());
    cmd.env_remove("HEDGEROW_TEST_KEY");
    cmd.assert().failure().stderr(contains("HEDGEROW_TEST_KEY"));
}

#[test]
fn verify_file_with_launcher_key_rejects_a_foreign_signature() {
    // `--launcher-embedded` checks against the launcher's real update key; a test key is not it.
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    sign_file(&file, "0.1.0", catalog_key()).assert().success();
    let mut sig = file.as_os_str().to_owned();
    sig.push(".sig");
    tool()
        .args(["verify-file", "--in"])
        .arg(&file)
        .arg("--sig")
        .arg(sig)
        .args([
            "--version",
            "0.1.0",
            "--kind",
            "launcher-zip",
            "--launcher-embedded",
        ])
        .assert()
        .failure()
        .code(1);
}

// ---- keygen --------------------------------------------------------------------------------

#[test]
fn keygen_output_signs_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("generated");
    let assert = tool()
        .args(["keygen", "--out"])
        .arg(&prefix)
        .args(["--password-env", "KEYGEN_PASSWORD"])
        .env("KEYGEN_PASSWORD", "a made up password")
        .assert()
        .success();
    let secret = std::fs::read_to_string(dir.path().join("generated.key")).unwrap();
    let public = dir.path().join("generated.pub");
    assert!(public.exists());
    // Nothing secret is printed.
    let output = assert.get_output();
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(secret.trim()));
        assert!(!text.contains("a made up password"));
    }

    let file = write_release_file(dir.path(), ZIP_NAME);
    tool()
        .args(["sign-file", "--in"])
        .arg(&file)
        .args(["--version", "1.0.0", "--key-env", "GENERATED_KEY"])
        .env("GENERATED_KEY", secret.trim())
        .env("GENERATED_KEY_PASSWORD", "a made up password")
        .assert()
        .success();
    verify_file(&file, "1.0.0", "launcher-zip", &public)
        .assert()
        .success();
}

#[test]
fn keygen_refuses_to_overwrite_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("generated");
    let keygen = |prefix: &Path| {
        let mut cmd = tool();
        cmd.args(["keygen", "--out"])
            .arg(prefix)
            .args(["--password-env", "KEYGEN_PASSWORD"])
            .env("KEYGEN_PASSWORD", "pw");
        cmd
    };
    keygen(&prefix).assert().success();
    let first = std::fs::read(dir.path().join("generated.key")).unwrap();
    keygen(&prefix)
        .assert()
        .failure()
        .stderr(contains("exists"));
    assert_eq!(
        std::fs::read(dir.path().join("generated.key")).unwrap(),
        first
    );
}

#[test]
fn keygen_refuses_an_empty_password() {
    let dir = tempfile::tempdir().unwrap();
    tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("generated"))
        .args(["--password-env", "KEYGEN_PASSWORD"])
        .env("KEYGEN_PASSWORD", "")
        .assert()
        .failure()
        .stderr(contains("password"));
    assert!(!dir.path().join("generated.key").exists());
}

#[test]
fn keygen_makes_keys_that_the_catalog_reads() {
    // The public file is accepted by `catalog verify --pubkey-file` as it is.
    let dir = tempfile::tempdir().unwrap();
    tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("catalog-test"))
        .args(["--password-env", "KEYGEN_PASSWORD"])
        .env("KEYGEN_PASSWORD", "pw")
        .assert()
        .success();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    let sig = dir.path().join("catalog.json.sig");
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(&sig)
        .env(
            "CATALOG_SIGNING_KEY",
            std::fs::read_to_string(dir.path().join("catalog-test.key"))
                .unwrap()
                .trim(),
        )
        .env("CATALOG_SIGNING_KEY_PASSWORD", "pw")
        .assert()
        .success();
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(dir.path().join("catalog-test.pub"))
        .assert()
        .success();
}

// ---- later review: names of variables, key files, platforms, warnings -----------------------

#[tokio::test(flavor = "multi_thread")]
async fn build_without_artifacts_still_needs_every_declared_platform() {
    // The pull-request check does not download installers, but a platform that the app declares
    // and the release lacks is found there and not only when the catalog is deployed.
    let latest = serde_json::json!({
        "version": "0.3.0",
        "platforms": { "windows-x86_64-nsis": {
            "signature": win_sig(app_key(), "0.3.0"),
            "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1" } }
    });
    let mut routes = release("0.3.0");
    routes.insert(
        LATEST_PATH.into(),
        Reply::Ok(latest.to_string().into_bytes()),
    );
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    let mut cmd = env.build(&source);
    cmd.arg("--no-artifacts");
    run(cmd).await.assert().failure().stderr(contains("macOS"));
}

#[tokio::test(flavor = "multi_thread")]
async fn build_does_not_take_an_architecture_specific_mac_build_for_universal() {
    // Only `darwin-universal` counts for a universal app; a build per architecture does not.
    let latest = serde_json::json!({
        "version": "0.3.0",
        "platforms": {
            "windows-x86_64-nsis": {
                "signature": win_sig(app_key(), "0.3.0"),
                "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/1" },
            "darwin-aarch64": {
                "signature": mac_sig(app_key(), "0.3.0"),
                "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/2" },
            "darwin-x86_64": {
                "signature": mac_sig(app_key(), "0.3.0"),
                "url": "https://api.github.com/repos/Ferdinand99/Nimble-Newt/releases/assets/2" }
        }
    });
    let mut routes = release("0.3.0");
    routes.insert(
        LATEST_PATH.into(),
        Reply::Ok(latest.to_string().into_bytes()),
    );
    let env = Env::start(routes).await;
    let source = env.source(|_| {});
    run(env.build(&source))
        .await
        .assert()
        .failure()
        .stderr(contains("macOS"));
    assert!(!env.path("catalog.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn build_writes_generated_at_in_whole_seconds() {
    let env = Env::start(release("0.3.0")).await;
    let source = env.source(|_| {});
    let mut cmd = env.tool();
    cmd.args(["catalog", "build", "--no-artifacts", "--source"])
        .arg(&source)
        .arg("--out")
        .arg(env.path("catalog.json"))
        .args(["--now", "2026-12-13T00:00:00.123456789Z"]);
    run(cmd).await.assert().success();
    let c = env.built();
    assert_eq!(c.generated_at.to_string(), "2026-12-13T00:00:00Z");
    assert_eq!(c.expires_at.to_string(), "2027-01-12T00:00:00Z");
    assert_eq!(c.seq, NOW_UNIX);
}

#[test]
fn a_secret_passed_where_a_variable_name_belongs_is_never_echoed() {
    // `--key-env "$SECRET"` is a mistake that happens; the value must not end up in the output.
    let secret = &catalog_key().secret;
    let dir = tempfile::tempdir().unwrap();
    let file = write_release_file(dir.path(), ZIP_NAME);
    let assert = tool()
        .args(["sign-file", "--in"])
        .arg(&file)
        .args(["--version", "0.1.0", "--key-env", secret])
        .assert()
        .failure()
        .stderr(contains("environment variable"));
    let output = assert.get_output();
    assert!(!String::from_utf8_lossy(&output.stderr).contains(secret.as_str()));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(secret.as_str()));

    let assert = tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("k"))
        .args(["--password-env", "a made up password"])
        .assert()
        .failure()
        .stderr(contains("environment variable"));
    assert!(!String::from_utf8_lossy(&assert.get_output().stderr).contains("a made up password"));
    assert!(!dir.path().join("k.key").exists());

    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    let assert = tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("catalog.json.sig"))
        .args(["--password-env", "hunter2 is my password"])
        .env("CATALOG_SIGNING_KEY", secret)
        .assert()
        .failure();
    assert!(!String::from_utf8_lossy(&assert.get_output().stderr).contains("hunter2"));
}

#[test]
fn catalog_sign_reads_a_key_file_and_a_password_variable() {
    // The offline machine: no secrets in the environment, the key from a file.
    let dir = tempfile::tempdir().unwrap();
    tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("reserve"))
        .args(["--password-env", "OFFLINE_PASSWORD"])
        .env("OFFLINE_PASSWORD", "offline password")
        .assert()
        .success();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(&catalog, minimal_catalog()).unwrap();
    let sig = dir.path().join("catalog.json.sig");
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(&sig)
        .arg("--key-file")
        .arg(dir.path().join("reserve.key"))
        .args(["--password-env", "OFFLINE_PASSWORD"])
        .env("OFFLINE_PASSWORD", "offline password")
        .assert()
        .success();
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(dir.path().join("reserve.pub"))
        .assert()
        .success();
    // The wrong password fails, and a missing key file does too.
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("other.sig"))
        .arg("--key-file")
        .arg(dir.path().join("reserve.key"))
        .args(["--password-env", "OFFLINE_PASSWORD"])
        .env("OFFLINE_PASSWORD", "not it")
        .assert()
        .failure()
        .stderr(contains("password"));
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(dir.path().join("other.sig"))
        .arg("--key-file")
        .arg(dir.path().join("missing.key"))
        .args(["--password-env", "OFFLINE_PASSWORD"])
        .env("OFFLINE_PASSWORD", "offline password")
        .assert()
        .failure();
}

#[test]
fn verify_warns_when_the_active_key_signed_a_catalog_that_revokes() {
    // Such a catalog verifies and revokes nothing: launchers only believe the reserve key.
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("catalog.json");
    let mut value: Value = serde_json::from_slice(&minimal_catalog()).unwrap();
    value["revoked_key_ids"] = serde_json::json!(["E7620F1842B4E81F"]);
    std::fs::write(&catalog, serde_json::to_vec(&value).unwrap()).unwrap();
    let sig = dir.path().join("catalog.json.sig");
    tool()
        .args(["catalog", "sign", "--in"])
        .arg(&catalog)
        .arg("--out")
        .arg(&sig)
        .env("CATALOG_SIGNING_KEY", &catalog_key().secret)
        .env("CATALOG_SIGNING_KEY_PASSWORD", PASSWORD)
        .assert()
        .success();
    let public = write_pub(dir.path(), catalog_key());
    tool()
        .args(["catalog", "verify", "--in"])
        .arg(&catalog)
        .arg("--sig")
        .arg(&sig)
        .arg("--pubkey-file")
        .arg(&public)
        .assert()
        .success()
        .stderr(contains("revoked_key_ids"));
}

#[cfg(unix)]
#[test]
fn keygen_makes_the_secret_key_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("generated"))
        .args(["--password-env", "KEYGEN_PASSWORD"])
        .env("KEYGEN_PASSWORD", "pw")
        .assert()
        .success();
    let mode = std::fs::metadata(dir.path().join("generated.key"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn keygen_leaves_no_half_pair_when_the_secret_file_can_not_be_made() {
    // A dangling link where the secret key should go: the file can not be created, and the public
    // file that was written first is removed again, so a retry is not blocked.
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(dir.path().join("nowhere"), dir.path().join("generated.key"))
        .unwrap();
    tool()
        .args(["keygen", "--out"])
        .arg(dir.path().join("generated"))
        .args(["--password-env", "KEYGEN_PASSWORD"])
        .env("KEYGEN_PASSWORD", "pw")
        .assert()
        .failure();
    assert!(!dir.path().join("generated.pub").exists());
    assert!(
        !dir.path().join("nowhere").exists(),
        "the link was not followed"
    );
}

fn contains(s: &str) -> predicates::str::ContainsPredicate {
    predicate::str::contains(s)
}
