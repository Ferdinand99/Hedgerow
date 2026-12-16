//! Helpers of the tests of `hedgerow-backend`: keys made at run time, a catalog and its releases
//! served by a local HTTPS server, a platform that records what it is asked to do, and a way to
//! drive the backend through its channels.
#![allow(dead_code)]

// The same local HTTPS server as the tests of hedgerow-core.
#[path = "../../../core/tests/support/tls_server.rs"]
pub mod tls_server;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use hedgerow_backend::{
    acquire_instance_lock, spawn_backend, AppDeps, BackendHandle, Command, Event, LauncherState,
    OpError, OpErrorKind, SelfUpdateDeps, UrlMap,
};
use hedgerow_catalog::{generate_keypair, sign, AppId, TrustedKeys};
use hedgerow_core::{
    ArtifactKind, InstallKind, Installation, Managed, Net, NetPolicy, Target, VerifiedArtifact,
};
use hedgerow_platform::{Platform, PlatformError};
use jiff::Timestamp;
use semver::Version;
use serde_json::{json, Value};
use tls_server::{Reply, Request, TlsServer};
use url::Url;

pub const PASSWORD: &str = "test";

pub fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

pub fn id(s: &str) -> AppId {
    AppId::new(s).unwrap()
}

// ---- keys ------------------------------------------------------------------------------------

/// A test key pair in the form the Tauri tooling writes (both parts base64 of the key file).
pub struct TestKey {
    pub secret: String,
    pub public: String,
}

fn generate() -> TestKey {
    let (secret, public) = generate_keypair(PASSWORD).expect("a key pair");
    TestKey { secret, public }
}

/// The key that signs the catalog (the active key).
pub fn primary() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// The reserve key: the only one that may revoke.
pub fn reserve() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// A key that is not trusted for the catalog.
pub fn stranger() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// The key that signs the files of the apps (its public half is `update_pubkey` in the catalog).
pub fn app_key() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

pub fn keys() -> TrustedKeys {
    TrustedKeys::from_roles(&[&primary().public], &[&reserve().public])
}

pub fn key_id(key: &TestKey) -> String {
    TrustedKeys::from_pub_texts(&[&key.public])
        .ids()
        .pop()
        .unwrap()
}

// ---- the catalog -----------------------------------------------------------------------------

/// 2026-12-14T00:00:00Z.
pub fn now() -> Timestamp {
    "2026-12-14T00:00:00Z".parse().unwrap()
}

const GENERATED: &str = "2026-12-13T00:00:00Z";
const EXPIRES: &str = "2027-01-12T00:00:00Z";

/// The GitHub repository of an app, as the catalog may name it.
pub fn repo_of(app: &str) -> &'static str {
    match app {
        "nimble-newt" => "Nimble-Newt",
        "patient-partridge" => "Patient-Partridge",
        other => panic!("no repository for {other}"),
    }
}

pub fn app_json(app: &str, min_launcher: &str) -> Value {
    json!({
        "id": app,
        "name": app,
        "summary": { "en": "a", "nb": "b" },
        "description": { "en": "a", "nb": "b" },
        "icon_url": format!("https://hedgerow.tools/catalog/v1/icons/{app}.png"),
        "screenshots": [{
            "url": format!("https://hedgerow.tools/catalog/v1/screenshots/{app}.png"),
            "alt": { "en": "a", "nb": "b" },
            "theme": "light",
        }],
        "homepage": format!("https://hedgerow.tools/{app}/"),
        "latest_json_url": format!(
            "https://github.com/Ferdinand99/{}/releases/latest/download/latest.json",
            repo_of(app)
        ),
        "update_pubkey": app_key().public,
        "latest_version": "1.2.3",
        "min_version": "0.1.0",
        "min_launcher_version": min_launcher,
        "platforms": {
            "windows_x86_64": { "display_name": "Nimble Newt", "exe_name": "nimble-newt.exe" },
            "darwin_universal": {
                "bundle_id": format!("net.opland.{}", app.replace('-', "")),
                "app_name": "Nimble Newt.app",
            },
        },
        "license": "free",
    })
}

pub fn catalog_value(seq: u64, generated: &str, expires: &str, apps: Vec<Value>) -> Value {
    json!({
        "schema": 1,
        "seq": seq,
        "generated_at": generated,
        "expires_at": expires,
        "revoked_key_ids": [],
        "apps": apps,
    })
}

/// A valid catalog of the usual two apps, generated the day before `now()`.
pub fn catalog(seq: u64) -> Value {
    catalog_value(
        seq,
        GENERATED,
        EXPIRES,
        vec![
            app_json("nimble-newt", "0.1.0"),
            app_json("patient-partridge", "0.1.0"),
        ],
    )
}

pub fn bytes_of(value: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(value).unwrap()
}

pub fn sign_catalog(bytes: &[u8], key: &TestKey) -> String {
    sign(
        bytes,
        &key.secret,
        PASSWORD,
        "timestamp:1\tfile:catalog.json",
    )
    .expect("signing works")
}

/// The signature of an app file, with the trusted comment the release tooling writes.
pub fn sign_app_file(bytes: &[u8], key: &TestKey, file: &str, version: &str) -> String {
    sign_app_comment(
        bytes,
        key,
        &format!("timestamp:1\tfile:{file}\tversion:{version}"),
    )
}

pub fn sign_app_comment(bytes: &[u8], key: &TestKey, comment: &str) -> String {
    sign(bytes, &key.secret, PASSWORD, comment).expect("signing works")
}

// ---- the server ------------------------------------------------------------------------------

/// What the server answers, by path. A path that is not set is a 404.
#[derive(Clone, Default)]
pub struct Routes(Arc<Mutex<HashMap<String, Reply>>>);

impl Routes {
    pub fn set(&self, path: &str, reply: Reply) {
        self.0.lock().unwrap().insert(path.to_string(), reply);
    }

    pub fn remove(&self, path: &str) {
        self.0.lock().unwrap().remove(path);
    }

    fn answer(&self, request: &Request) -> Reply {
        let path = request.path.split('?').next().unwrap_or("");
        self.0
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or(Reply::Status(404))
    }
}

pub async fn server(routes: &Routes) -> TlsServer {
    let routes = routes.clone();
    TlsServer::start(move |request| routes.answer(request)).await
}

/// `https://localhost:<port>/<host><path>`: where a test server stands in for a host.
pub fn url_map(port: u16) -> UrlMap {
    Arc::new(move |url: &Url| {
        Url::parse(&format!(
            "https://localhost:{port}/{}{}",
            url.host_str().unwrap_or("none"),
            url.path()
        ))
        .unwrap()
    })
}

/// A client that trusts only the root of `server` and allows it (and nothing else).
pub fn net_for(server: &TlsServer, max_redirects: usize) -> Net {
    Net::with_test_root(
        NetPolicy::for_test_server(&["localhost", "127.0.0.1"], max_redirects),
        &server.root_der,
    )
    .expect("a test client")
}

/// A server that has gone: its port refuses connections. (For a start without a network.)
pub async fn dead_server() -> (u16, Vec<u8>) {
    let routes = Routes::default();
    let server = server(&routes).await;
    let (port, root) = (server.port, server.root_der.clone());
    drop(server);
    tokio::time::sleep(Duration::from_millis(100)).await;
    (port, root)
}

/// The header of a PNG of 1 x 1 pixel (the tests only look at the header).
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0rest0000";

// ---- the platform ----------------------------------------------------------------------------

type DetectHook = dyn Fn(
        &hedgerow_catalog::AppEntry,
        Option<Installation>,
    ) -> Result<Option<Installation>, PlatformError>
    + Send
    + Sync;
type RepairNoticeHook = dyn Fn(Option<&Installation>) -> Result<Option<hedgerow_backend::RepairNotice>, PlatformError>
    + Send
    + Sync;
type InstallHook = dyn Fn(&AppId, &Version) -> Result<(), PlatformError> + Send + Sync;

#[derive(Default)]
pub struct FakeInner {
    pub installed: Mutex<Vec<Version>>,
    pub installed_names: Mutex<Vec<String>>,
    pub current: Mutex<Option<Installation>>,
    other_apps: Mutex<HashMap<AppId, Installation>>,
    running_apps: Mutex<HashSet<PathBuf>>,
    pub running: AtomicBool,
    pub uninstalls: AtomicUsize,
    pub opens: AtomicUsize,
    pub repairs_recovered: Mutex<Vec<Version>>,
    pub repair_notice: Mutex<Option<hedgerow_backend::RepairNotice>>,
    pub repair_notice_hook: Mutex<Option<Arc<RepairNoticeHook>>>,
    pub reveal_notice: Mutex<Option<hedgerow_backend::RepairNotice>>,
    pub reveal_calls: AtomicUsize,
    pub repair_preflight_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub repair_pending: AtomicBool,
    pub repair_stage_blocked: AtomicBool,
    pub fail_install: AtomicBool,
    pub keep_after_uninstall: AtomicBool,
    pub sweeps: Mutex<Vec<Vec<(String, String)>>>,
    pub detect_calls: AtomicUsize,
    pub fail_detect: AtomicBool,
    pub name_taken: AtomicBool,
    /// Called every time the platform is asked whether the app runs.
    pub running_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub detect_hook: Mutex<Option<Arc<DetectHook>>>,
    pub mutation_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub installed_version_override: Mutex<Option<Version>>,
    pub install_hook: Mutex<Option<Arc<InstallHook>>>,
}

/// A platform that records what it is asked to do. It only ever installs a `VerifiedArtifact`,
/// like the real ones.
#[derive(Clone, Default)]
pub struct Fake(pub Arc<FakeInner>);

impl Fake {
    pub fn installed_versions(&self) -> Vec<Version> {
        self.0.installed.lock().unwrap().clone()
    }

    pub fn installed_names(&self) -> Vec<String> {
        self.0.installed_names.lock().unwrap().clone()
    }

    pub fn set_running(&self, running: bool) {
        self.0.running.store(running, Ordering::SeqCst);
    }

    pub fn set_installation(&self, inst: Option<Installation>) {
        *self.0.current.lock().unwrap() = inst;
    }

    pub fn current(&self) -> Option<Installation> {
        self.0.current.lock().unwrap().clone()
    }

    pub fn set_app_installation(&self, id: &AppId, inst: Option<Installation>) {
        if id.as_str() == "nimble-newt" {
            self.set_installation(inst);
        } else if let Some(inst) = inst {
            self.0.other_apps.lock().unwrap().insert(id.clone(), inst);
        } else {
            self.0.other_apps.lock().unwrap().remove(id);
        }
    }

    pub fn set_running_at(&self, location: PathBuf, running: bool) {
        let mut apps = self.0.running_apps.lock().unwrap();
        if running {
            apps.insert(location);
        } else {
            apps.remove(&location);
        }
    }

    pub fn uninstalls(&self) -> usize {
        self.0.uninstalls.load(Ordering::SeqCst)
    }

    pub fn opens(&self) -> usize {
        self.0.opens.load(Ordering::SeqCst)
    }

    pub fn sweeps(&self) -> Vec<Vec<(String, String)>> {
        self.0.sweeps.lock().unwrap().clone()
    }

    fn during_mutation(&self) {
        let hook = self.0.mutation_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

pub fn nsis_user(version: &str) -> Installation {
    Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: Some(ver(version)),
        location: PathBuf::from("/apps/nimble-newt"),
    }
}

/// Installed by the launcher, but its version can not be read.
pub fn nsis_user_unknown() -> Installation {
    Installation {
        version: None,
        ..nsis_user("0.0.0")
    }
}

pub fn msi(version: &str) -> Installation {
    Installation {
        kind: InstallKind::Msi,
        managed: Managed::ByApp,
        version: Some(ver(version)),
        location: PathBuf::from("/apps/nimble-newt"),
    }
}

impl Platform for Fake {
    fn detect(
        &self,
        app: &hedgerow_catalog::AppEntry,
    ) -> Result<Option<Installation>, PlatformError> {
        self.0.detect_calls.fetch_add(1, Ordering::SeqCst);
        if self.0.fail_detect.load(Ordering::SeqCst) {
            return Err(PlatformError::Io("the registry could not be read".into()));
        }
        if app.id.as_str() != "nimble-newt" {
            return Ok(self.0.other_apps.lock().unwrap().get(&app.id).cloned());
        }
        let found = self.current();
        let hook = self.0.detect_hook.lock().unwrap().clone();
        match hook {
            Some(hook) => hook(app, found),
            None => Ok(found),
        }
    }

    fn prepare_repair(
        &self,
        _app: &hedgerow_catalog::AppEntry,
        _installed: &Installation,
    ) -> Result<(), PlatformError> {
        let hook = self.0.repair_preflight_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook();
        }
        if self.0.repair_stage_blocked.load(Ordering::SeqCst) {
            Err(PlatformError::RepairCopyPresent)
        } else {
            Ok(())
        }
    }

    fn repair_notice(
        &self,
        _app: &hedgerow_catalog::AppEntry,
        installed: Option<&Installation>,
    ) -> Result<Option<hedgerow_backend::RepairNotice>, PlatformError> {
        let hook = self.0.repair_notice_hook.lock().unwrap().clone();
        match hook {
            Some(hook) => hook(installed),
            None => Ok(installed.and_then(|_| self.0.repair_notice.lock().unwrap().clone())),
        }
    }

    fn reveal_repair(
        &self,
        _app: &hedgerow_catalog::AppEntry,
    ) -> Result<hedgerow_backend::RepairNotice, PlatformError> {
        self.0.reveal_calls.fetch_add(1, Ordering::SeqCst);
        self.0
            .reveal_notice
            .lock()
            .unwrap()
            .clone()
            .ok_or(PlatformError::NotSupported)
    }

    fn is_running(&self, inst: &Installation) -> bool {
        let hook = self.0.running_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook();
        }
        self.0.running.load(Ordering::SeqCst)
            || self.0.running_apps.lock().unwrap().contains(&inst.location)
    }

    fn install(
        &self,
        app: &hedgerow_catalog::AppEntry,
        mut artifact: VerifiedArtifact,
        _existing: Option<&Installation>,
    ) -> Result<Installation, PlatformError> {
        // What was verified is a real file that can be read, under the name that was signed.
        let mut head = [0u8; 4];
        std::io::Read::read_exact(artifact.reader()?, &mut head)?;
        let kind = match artifact.kind() {
            ArtifactKind::NsisSetup => InstallKind::NsisUser,
            ArtifactKind::AppTarGz => InstallKind::MacApp,
            ArtifactKind::LauncherZip | ArtifactKind::WindowsRepair => {
                panic!("unexpected artifact for install")
            }
        };
        assert_eq!(
            artifact.path().file_name().and_then(|n| n.to_str()),
            Some(artifact.file_name())
        );
        self.during_mutation();
        let hook = self.0.install_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(&app.id, artifact.version())?;
        }
        self.0
            .installed
            .lock()
            .unwrap()
            .push(artifact.version().clone());
        self.0
            .installed_names
            .lock()
            .unwrap()
            .push(artifact.file_name().to_string());
        if self.0.name_taken.load(Ordering::SeqCst) {
            return Err(PlatformError::NameTaken {
                location: PathBuf::from("/Applications/Nimble Newt.app"),
                found: "com.example.other".into(),
            });
        }
        if self.0.fail_install.load(Ordering::SeqCst) {
            return Err(PlatformError::InstallerFailed(1));
        }
        let inst = Installation {
            kind,
            managed: Managed::ByLauncher,
            version: Some(artifact.version().clone()),
            location: PathBuf::from(format!("/apps/{}", app.id)),
        };
        let mut observed = inst.clone();
        if let Some(version) = self.0.installed_version_override.lock().unwrap().clone() {
            observed.version = Some(version);
        }
        self.set_app_installation(&app.id, Some(observed));
        Ok(inst)
    }

    fn recover_windows_repair(
        &self,
        _app: &hedgerow_catalog::AppEntry,
        installed: &Installation,
    ) -> Result<(), PlatformError> {
        if !self.0.repair_pending.load(Ordering::SeqCst) {
            return Err(PlatformError::NoInterruptedRepair);
        }
        self.0.repairs_recovered.lock().unwrap().push(
            installed
                .version
                .clone()
                .ok_or(PlatformError::NotSupported)?,
        );
        Ok(())
    }

    fn uninstall(
        &self,
        app: &hedgerow_catalog::AppEntry,
        _inst: &Installation,
    ) -> Result<(), PlatformError> {
        self.during_mutation();
        self.0.uninstalls.fetch_add(1, Ordering::SeqCst);
        if !self.0.keep_after_uninstall.load(Ordering::SeqCst) {
            self.set_app_installation(&app.id, None);
        }
        Ok(())
    }

    fn open(
        &self,
        _app: &hedgerow_catalog::AppEntry,
        _inst: &Installation,
    ) -> Result<(), PlatformError> {
        self.0.opens.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn sweep_leftovers(&self, apps: &[(&str, &str)]) {
        self.0.sweeps.lock().unwrap().push(
            apps.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        );
    }
}

// ---- the whole world -------------------------------------------------------------------------

/// What is done to the data folder before the backend starts.
pub type Prepare = Box<dyn FnOnce(&Path)>;

/// How a [`World`] is set up.
pub struct Options {
    /// The version in `latest.json` of the apps.
    pub latest: &'static str,
    pub installed: Option<Installation>,
    pub partridge: Option<Installation>,
    pub min_launcher: &'static str,
    pub launcher: &'static str,
    /// Put into the data folder before the backend starts.
    pub before_start: Option<Prepare>,
    pub target: Option<Target>,
    pub catalog_seq: u64,
    /// The platform can not say what is installed.
    pub fail_detect: bool,
    /// The clock when the backend starts.
    pub clock: &'static str,
    pub mutation_timeout: Option<Duration>,
    pub before_install_admission: Option<Arc<dyn Fn() + Send + Sync>>,
    pub self_update: Option<SelfUpdateDeps>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            latest: "1.2.3",
            installed: None,
            partridge: None,
            min_launcher: "0.1.0",
            launcher: "1.0.0",
            before_start: None,
            target: Some(Target::WindowsX64),
            catalog_seq: 1000,
            fail_detect: false,
            clock: "2026-12-14T00:00:00Z",
            mutation_timeout: None,
            before_install_admission: None,
            self_update: None,
        }
    }
}

/// What the app files of the tests contain.
pub fn payload() -> Vec<u8> {
    (0..200_000u32)
        .map(|i| (i.wrapping_mul(31) % 253) as u8)
        .collect()
}

pub fn setup_name(version: &str) -> String {
    format!("Nimble Newt_{version}_x64-setup.exe")
}

pub struct World {
    pub server: TlsServer,
    pub routes: Routes,
    pub fake: Fake,
    pub dir: tempfile::TempDir,
    pub handle: BackendHandle,
    pub clock: Arc<Mutex<Timestamp>>,
}

impl World {
    pub async fn start(options: Options) -> World {
        Self::start_with_routes(options, |_| {}).await
    }

    pub async fn start_with_routes(
        options: Options,
        prepare_routes: impl FnOnce(&Routes),
    ) -> World {
        let routes = Routes::default();
        let server = server(&routes).await;
        let port = server.port;
        publish(&routes, port, &options);
        prepare_routes(&routes);

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        if let Some(prepare) = options.before_start {
            std::fs::create_dir_all(&data).unwrap();
            prepare(&data);
        }
        let instance_lock = {
            std::fs::create_dir_all(&data).unwrap();
            acquire_instance_lock(&data).unwrap()
        };
        let fake = Fake::default();
        fake.set_installation(options.installed);
        fake.set_app_installation(&id("patient-partridge"), options.partridge);
        fake.0
            .fail_detect
            .store(options.fail_detect, Ordering::SeqCst);
        let clock = Arc::new(Mutex::new(options.clock.parse::<Timestamp>().unwrap()));
        let deps = AppDeps {
            net_catalog: net_for(&server, 0),
            net_releases: net_for(&server, 5),
            keys: keys(),
            platform: Box::new(fake.clone()),
            data_dir: data,
            clock: {
                let clock = clock.clone();
                Box::new(move || *clock.lock().unwrap())
            },
            launcher_version: ver(options.launcher),
            target: options.target,
            instance_lock,
            self_update: options.self_update.unwrap_or_else(SelfUpdateDeps::disabled),
            url_map: Some(url_map(port)),
            mutation_timeout: options.mutation_timeout,
            before_install_admission: options.before_install_admission,
        };
        let handle = spawn_backend(deps);
        World {
            server,
            routes,
            fake,
            dir,
            handle,
            clock,
        }
    }

    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn downloads(&self) -> PathBuf {
        self.data().join("downloads")
    }

    pub fn set_clock(&self, to: &str) {
        *self.clock.lock().unwrap() = to.parse().unwrap();
    }

    pub fn send(&self, command: Command) {
        self.handle.commands.try_send(command).unwrap();
    }

    /// How many requests for app files (not for `latest.json`) the server has seen.
    pub fn download_hits(&self) -> usize {
        self.server
            .requests()
            .iter()
            .filter(|r| r.path.starts_with("/dl/"))
            .count()
    }

    /// Waits for a state in which the catalog came from the network and what the releases offer
    /// is known for the first app.
    pub async fn ready(&self) -> LauncherState {
        wait_state(&self.handle, |s| {
            s.catalog
                .as_ref()
                .is_some_and(|c| c.source == hedgerow_backend::CatalogSource::Network)
                && s.apps
                    .first()
                    .is_some_and(|a| a.view.status != hedgerow_core::AppStatus::Checking)
        })
        .await
    }

    /// All events up to and including the first `Done` or `Failed` of the app.
    pub async fn until_end(&self, app: &str) -> Vec<Event> {
        let app = id(app);
        collect_until(&self.handle, move |event| match event {
            Event::Done { id } | Event::RepairRecoveryAbsent(id) => *id == app,
            Event::Failed { id: Some(id), .. } | Event::AppActionRejected { id, .. } => *id == app,
            _ => false,
        })
        .await
    }

    /// The error with which the operation on the app ended.
    pub async fn error_of(&self, app: &str) -> OpError {
        let events = self.until_end(app).await;
        match events.last() {
            Some(Event::Failed { err, .. } | Event::AppActionRejected { err, .. }) => err.clone(),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    pub async fn expect_error(&self, app: &str, kind: OpErrorKind) -> OpError {
        let err = self.error_of(app).await;
        assert_eq!(err.kind, kind, "{err}");
        err
    }
}

/// Publishes the catalog and the releases of the usual two apps on the routes.
pub fn publish(routes: &Routes, port: u16, options: &Options) {
    let apps = vec![
        app_json("nimble-newt", options.min_launcher),
        app_json("patient-partridge", options.min_launcher),
    ];
    let mut value = catalog_value(options.catalog_seq, GENERATED, EXPIRES, apps);
    value["news"] = json!([{
        "id": "family-news",
        "app_name": "Vigilant Vole",
        "title": { "en": "News", "nb": "Nytt" },
        "text": { "en": "Something happened.", "nb": "Noe skjedde." },
        "published_at": "2026-12-12T00:00:00Z",
        "link": "https://hedgerow.tools/news/family-news/"
    }]);
    let bytes = bytes_of(&value);
    routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json",
        Reply::Ok(bytes.clone()),
    );
    routes.set(
        "/hedgerow.tools/catalog/v1/catalog.json.sig",
        Reply::Ok(sign_catalog(&bytes, primary()).into_bytes()),
    );
    for app in ["nimble-newt", "patient-partridge"] {
        routes.set(
            &format!("/hedgerow.tools/catalog/v1/icons/{app}.png"),
            Reply::Ok(PNG.to_vec()),
        );
        routes.set(
            &format!("/hedgerow.tools/catalog/v1/screenshots/{app}.png"),
            Reply::Ok(PNG.to_vec()),
        );
        publish_release(routes, port, app, options.latest, app_key());
    }
}

/// `latest.json` of the app and the file it points to, signed with `key`.
pub fn publish_release(routes: &Routes, port: u16, app: &str, version: &str, key: &TestKey) {
    let file = payload();
    let signature = sign_app_file(&file, key, &setup_name(version), version);
    let latest = json!({
        "version": version,
        "notes": "",
        "pub_date": "2026-12-12T00:00:00Z",
        "platforms": {
            "windows-x86_64": {
                "signature": signature,
                "url": format!("https://localhost:{port}/dl/{app}/setup.exe"),
            },
        },
    });
    routes.set(
        &format!(
            "/github.com/Ferdinand99/{}/releases/latest/download/latest.json",
            repo_of(app)
        ),
        Reply::Ok(bytes_of(&latest)),
    );
    routes.set(&format!("/dl/{app}/setup.exe"), Reply::Ok(file));
}

// ---- events ----------------------------------------------------------------------------------

const WAIT: Duration = Duration::from_secs(60);

pub async fn next_event(handle: &BackendHandle) -> Event {
    tokio::time::timeout(WAIT, handle.events.recv())
        .await
        .expect("an event arrives in time")
        .expect("the backend is running")
}

/// The first state that `pred` accepts.
pub async fn wait_state(
    handle: &BackendHandle,
    pred: impl Fn(&LauncherState) -> bool,
) -> LauncherState {
    loop {
        if let Event::State(state) = next_event(handle).await {
            if pred(&state) {
                return state;
            }
        }
    }
}

/// Every event up to and including the first that `end` accepts.
pub async fn collect_until(handle: &BackendHandle, end: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut events = Vec::new();
    loop {
        let event = next_event(handle).await;
        let done = end(&event);
        events.push(event);
        if done {
            return events;
        }
    }
}

/// The directory listing, names only.
pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// A client for tests of the stores that fetch directly, with a server that stands in for
/// `hedgerow.tools` and GitHub.
pub async fn store_world(routes: &Routes) -> (TlsServer, Net, UrlMap) {
    let server = server(routes).await;
    let net = net_for(&server, 0);
    let map = url_map(server.port);
    (server, net, map)
}

/// Makes `link` a link to the folder `target`: a symbolic link on Unix, a junction on Windows
/// (which needs no rights). Either is a way for a folder of the launcher to lead somewhere else.
pub fn make_dir_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
