//! The world of the tests of the self-update: a local server with a release of the launcher, a
//! program (a file in a temporary folder) to replace, and a backend that is pointed at both.
//! Included by tests/self_update.rs and tests/self_update_real.rs.
#![allow(dead_code)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hedgerow_backend::{
    acquire_instance_lock, spawn_backend, AppDeps, Command, Event, SelfUpdateDeps, SelfUpdateState,
    LAUNCHER_BUNDLE_ID,
};
use hedgerow_core::Target;
use serde_json::json;

use crate::support::tls_server::Reply;
use crate::support::*;

pub const OLD: &[u8] = b"MZ the old program";
pub const NEW: &[u8] = b"MZ the new program";
pub const LICENSE: &[u8] = b"the licence\n";
pub const NOTICES: &[u8] = b"the notices\n";

pub fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

pub fn old_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

pub fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub fn release_zip(exe: &[u8]) -> Vec<u8> {
    zip_of(&[
        ("hedgerow.exe", exe),
        ("LICENSE", LICENSE),
        ("THIRD-PARTY-NOTICES", NOTICES),
    ])
}

pub fn app_tar_gz(version: &str, program: &[u8]) -> Vec<u8> {
    app_tar_gz_of(LAUNCHER_BUNDLE_ID, version, program)
}

pub fn app_tar_gz_of(id: &str, version: &str, program: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut add = |path: &str, data: &[u8], mode: u32, dir: bool| {
        let mut header = tar::Header::new_gnu();
        header.set_path(path).unwrap();
        header.set_size(data.len() as u64);
        header.set_mode(mode);
        header.set_entry_type(if dir {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        header.set_cksum();
        builder.append(&header, data).unwrap();
    };
    add("Hedgerow.app/", b"", 0o755, true);
    add("Hedgerow.app/Contents/", b"", 0o755, true);
    add(
        "Hedgerow.app/Contents/Info.plist",
        info_plist(id, version).as_bytes(),
        0o644,
        false,
    );
    add("Hedgerow.app/Contents/MacOS/", b"", 0o755, true);
    add(
        "Hedgerow.app/Contents/MacOS/hedgerow",
        program,
        0o755,
        false,
    );
    let tar = builder.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

pub fn info_plist(id: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleExecutable</key><string>hedgerow</string>
</dict>
</plist>
"#
    )
}

/// What the release of the launcher is made of.
pub struct Release {
    pub version: &'static str,
    pub notes: &'static str,
    /// The file that is served, and what it is signed as.
    pub file: Vec<u8>,
    pub signed_name: String,
    pub signed_version: &'static str,
    pub key: &'static TestKey,
    /// Only for the Windows entry, and the Mac one.
    pub windows: bool,
    pub mac: bool,
}

impl Release {
    pub fn windows(version: &'static str) -> Release {
        Release {
            version,
            notes: "- a better launcher",
            file: release_zip(NEW),
            signed_name: format!("Hedgerow_{version}_windows_x86_64.zip"),
            signed_version: version,
            key: app_key(),
            windows: true,
            mac: false,
        }
    }

    pub fn mac(version: &'static str) -> Release {
        Release {
            version,
            notes: "- a better launcher",
            file: app_tar_gz(version, b"the new program"),
            signed_name: "Hedgerow.app.tar.gz".to_string(),
            signed_version: version,
            key: app_key(),
            windows: false,
            mac: true,
        }
    }

    pub fn latest(&self, port: u16, reply_url: &str) -> serde_json::Value {
        let signature = sign_app_file(&self.file, self.key, &self.signed_name, self.signed_version);
        let entry = json!({ "signature": signature, "url": format!("https://localhost:{port}{reply_url}") });
        let mut platforms = serde_json::Map::new();
        if self.windows {
            platforms.insert("windows-x86_64".into(), entry.clone());
        }
        if self.mac {
            for key in ["darwin-universal", "darwin-aarch64", "darwin-x86_64"] {
                platforms.insert(key.into(), entry.clone());
            }
        }
        json!({
            "version": self.version,
            "notes": self.notes,
            "pub_date": "2026-12-12T00:00:00Z",
            "platforms": platforms,
        })
    }
}

pub const LATEST_PATH: &str =
    "/github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json";
pub const FILE_PATH: &str = "/dl/launcher";

pub struct SelfWorld {
    pub fake: Fake,
    pub server: crate::support::tls_server::TlsServer,
    pub routes: Routes,
    pub dir: tempfile::TempDir,
    pub handle: hedgerow_backend::BackendHandle,
    /// The file of the running program.
    pub exe: PathBuf,
}

pub struct SelfOptions {
    pub target: Target,
    pub launcher: &'static str,
    pub key: Option<String>,
    pub schedule: Option<(Duration, Duration)>,
    /// The folder of the program, relative to the temporary folder, and its path of the exe
    /// inside.
    pub exe_rel: &'static str,
}

impl SelfOptions {
    pub fn windows() -> SelfOptions {
        SelfOptions {
            target: Target::WindowsX64,
            launcher: "1.0.0",
            key: Some(app_key().public.clone()),
            schedule: None,
            exe_rel: "program/hedgerow.exe",
        }
    }

    pub fn mac() -> SelfOptions {
        SelfOptions {
            target: Target::MacUniversal,
            exe_rel: "apps/Hedgerow.app/Contents/MacOS/hedgerow",
            ..SelfOptions::windows()
        }
    }
}

impl SelfWorld {
    pub async fn start(options: SelfOptions, release: Option<Release>) -> SelfWorld {
        let routes = Routes::default();
        let server = server(&routes).await;
        let port = server.port;
        if let Some(release) = &release {
            routes.set(
                LATEST_PATH,
                Reply::Ok(bytes_of(&release.latest(port, FILE_PATH))),
            );
            routes.set(FILE_PATH, Reply::Ok(release.file.clone()));
        }
        // The catalog of the apps is there too, so that only the update can go wrong.
        publish(&routes, port, &Options::default());
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(options.exe_rel);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        if options.target == Target::MacUniversal {
            let contents = exe.parent().unwrap().parent().unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                info_plist(LAUNCHER_BUNDLE_ID, options.launcher),
            )
            .unwrap();
        }
        std::fs::write(&exe, OLD).unwrap();
        let data = dir.path().join("data");
        let instance_lock = acquire_instance_lock(&data).unwrap();
        let fake = Fake::default();
        let deps = AppDeps {
            net_catalog: net_for(&server, 0),
            net_releases: net_for(&server, 5),
            keys: keys(),
            platform: Box::new(fake.clone()),
            data_dir: data,
            clock: Box::new(now),
            launcher_version: ver(options.launcher),
            target: Some(options.target),
            instance_lock,
            self_update: SelfUpdateDeps {
                key: options.key,
                exe: Some(exe.clone()),
                schedule: options.schedule,
            },
            url_map: Some(url_map(port)),
            mutation_timeout: None,
            before_install_admission: None,
        };
        let handle = spawn_backend(deps);
        SelfWorld {
            fake,
            server,
            routes,
            dir,
            handle,
            exe,
        }
    }

    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn send(&self, command: Command) {
        self.handle.commands.try_send(command).unwrap();
    }

    /// How many requests for `latest.json` and for the file the server has seen.
    pub fn hits(&self) -> (usize, usize) {
        let requests = self.server.requests();
        (
            requests.iter().filter(|r| r.path == LATEST_PATH).count(),
            requests.iter().filter(|r| r.path == FILE_PATH).count(),
        )
    }

    /// Every self-update state up to and including the first that `end` accepts.
    pub async fn states_until(
        &self,
        end: impl Fn(&SelfUpdateState) -> bool,
    ) -> Vec<SelfUpdateState> {
        let mut states = Vec::new();
        loop {
            if let Event::SelfUpdate(state) = next_event(&self.handle).await {
                let done = end(&state);
                states.push(state);
                if done {
                    return states;
                }
            }
        }
    }

    /// Asks as the user would, and gives the states up to the answer.
    pub async fn check(&self) -> Vec<SelfUpdateState> {
        self.send(Command::CheckSelfUpdate { manual: true });
        self.states_until(|s| *s != SelfUpdateState::Checking).await
    }

    /// Everything that comes for a short while, without waiting for anything in particular.
    pub async fn quiet_events(&self, wait: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(Ok(event)) = tokio::time::timeout(wait, self.handle.events.recv()).await {
            events.push(event);
        }
        events
    }

    pub fn self_events(events: &[Event]) -> Vec<SelfUpdateState> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::SelfUpdate(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    /// The answer to an install that ends before anything is downloaded: the first thing the
    /// backend says is that the install has begun, then comes how it ended.
    pub async fn answer_of_install(&self) -> SelfUpdateState {
        let first = self.states_until(|_| true).await;
        assert_eq!(
            first,
            [SelfUpdateState::Downloading {
                received: 0,
                total: None
            }]
        );
        self.states_until(|_| true).await.remove(0)
    }

    /// Checks, installs and gives all states of the install.
    pub async fn install(&self) -> Vec<SelfUpdateState> {
        let found = self.check().await;
        assert!(
            matches!(found.last(), Some(SelfUpdateState::Available { .. })),
            "{found:?}"
        );
        self.send(Command::InstallSelfUpdate);
        self.states_until(|s| matches!(s, SelfUpdateState::Ready | SelfUpdateState::Failed(_)))
            .await
    }

    /// The names in the folder of the program.
    pub fn program_dir(&self) -> Vec<String> {
        names(self.exe.parent().unwrap())
    }
}
