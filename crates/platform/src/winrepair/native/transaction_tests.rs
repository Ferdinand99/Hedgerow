//! The production Windows file transaction on disposable fixtures. The child
//! never installs, registers, or executes an app.

use super::*;
use serde_json::json;
use std::process::{Command, Output};

const CHILD: &str = "winrepair::native::transaction_tests::repair_interruption_child";
const FILE: &str = "nimble-newt.exe";
const VERSION: &str = "1.2.3";
const ORIGINAL: &[u8] = b"original test executable";
const USER_DATA: &[u8] = b"settings remain unchanged";
const LICENSE: &[u8] = b"test license";
const NOTICES: &[u8] = b"test notices";

fn candidate() -> [u8; 72] {
    let mut bytes = [0; 72];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60] = 64;
    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    bytes
}

fn prepare_package(fixture: &Path) {
    let replacement = candidate();
    let files: [&[u8]; 3] = [&replacement, LICENSE, NOTICES];
    let header = serde_json::to_vec(&json!({
        "app": "nimble-newt",
        "version": VERSION,
        "files": super::super::NEWT.files.iter().zip(files).map(|(name, bytes)| json!({
            "name": name,
            "length": bytes.len(),
            "sha256": lowercase_hex(&Sha256::digest(bytes))
        })).collect::<Vec<_>>()
    }))
    .unwrap();
    let mut package = b"HRPW1\n".to_vec();
    package.extend_from_slice(&(header.len() as u32).to_le_bytes());
    package.extend_from_slice(&header);
    for bytes in files {
        package.extend_from_slice(bytes);
    }

    // The disposable key belongs only to this synthetic payload. Tests do not
    // load a release key or write the private part to disk.
    let password = "native fixture";
    let (secret, public) = hedgerow_catalog::generate_keypair(password).unwrap();
    let name = super::super::ASSET;
    let signature = hedgerow_catalog::sign(
        &package,
        &secret,
        password,
        &format!("timestamp:1\tfile:{name}\tversion:{VERSION}"),
    )
    .unwrap();
    write_new(&fixture.join(name), &package).unwrap();
    write_new(&fixture.join("public"), public.as_bytes()).unwrap();
    write_new(&fixture.join("signature"), signature.as_bytes()).unwrap();
}

fn app(public: String) -> AppEntry {
    serde_json::from_value(json!({
        "id": "nimble-newt",
        "name": "Nimble Newt",
        "summary": {"en": "Fixture", "nb": "Fixture"},
        "description": {"en": "Fixture", "nb": "Fixture"},
        "icon_url": "https://hedgerow.tools/catalog/v1/icons/nimble-newt.png",
        "homepage": "https://hedgerow.tools/nimble-newt/",
        "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
        "update_pubkey": public,
        "latest_version": VERSION,
        "min_version": "0.1.0",
        "min_launcher_version": "0.1.0",
        "platforms": {
            "windows_x86_64": {"display_name": "Nimble Newt", "exe_name": FILE}
        },
        "license": "free"
    })).unwrap()
}

fn run_child(fixture: &Path, operation: &str) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", CHILD, "--nocapture"])
        .env("LOCALAPPDATA", fixture)
        .env("HEDGEROW_TEST_REPAIR_TRANSACTION", operation)
        .output()
        .unwrap()
}

fn settled(output: Output) {
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("finished native repair fixture"),
        "{output:?}"
    );
}

#[test]
fn native_repair_recovers_after_process_stop_and_preserves_identity_acl_and_data() {
    for (operation, exit, after_swap, committed) in [
        ("stop-before-placement", 73, false, false),
        ("stop-before-commit", 74, true, false),
        ("stop-after-commit", 75, true, true),
    ] {
        let fixture = tempfile::Builder::new()
            .prefix("hedgerow-native-")
            .tempdir()
            .unwrap();
        let root = fixture.path().join("install");
        fs::create_dir(&root).unwrap();
        fs::create_dir(fixture.path().join("profile")).unwrap();
        let data = fixture.path().join("profile").join("preferences");
        write_new(&data, USER_DATA).unwrap();
        let live = root.join(FILE);
        write_new(&live, ORIGINAL).unwrap();
        let original_writer = OpenOptions::new().write(true).open(&live).unwrap();
        set_creation_time(&original_writer, 132_000_000_000_000_000).unwrap();
        drop(original_writer);
        write_new(&root.join("LICENSE"), LICENSE).unwrap();
        write_new(&root.join("THIRD-PARTY-NOTICES"), NOTICES).unwrap();
        prepare_package(fixture.path());

        let file_identity = || live_id(&live).unwrap().unwrap();
        let original = file_identity();
        let data_id = live_id(&data).unwrap();
        let access = Access::read(&live).unwrap().hash;
        let directory_access = Access::read(&root).unwrap().hash;
        let output = run_child(fixture.path(), operation);
        assert_eq!(output.status.code(), Some(exit), "{output:?}");
        assert!(pending(&root));
        let slots = Slots::new(&root, &root.join(WORK), FILE);
        if after_swap {
            assert_eq!(fs::read(&live).unwrap(), candidate());
            assert_eq!(live_id(&slots.original).unwrap(), Some(original.clone()));
            assert_ne!(file_identity(), original);
            assert_eq!(file_identity().created, original.created);
        } else {
            assert_eq!(fs::read(&live).unwrap(), ORIGINAL);
            assert_eq!(file_identity(), original);
            assert!(slots.candidate.is_file());
        }

        let interrupted_identity = file_identity();
        settled(run_child(fixture.path(), "recover"));
        assert!(!pending(&root));
        let replacement = candidate();
        let expected: &[u8] = if committed { &replacement } else { ORIGINAL };
        let restored = if committed {
            interrupted_identity
        } else {
            original.clone()
        };
        assert_eq!(file_identity(), restored);
        assert_eq!(fs::read(&live).unwrap(), expected);
        assert_eq!(Access::read(&live).unwrap().hash, access);

        settled(run_child(fixture.path(), "repair"));
        assert!(check_slots(&root).is_ok());
        assert_ne!(file_identity(), restored);
        assert_eq!(fs::read(&live).unwrap(), candidate());
        assert_eq!(Access::read(&live).unwrap().hash, access);
        assert_eq!(Access::read(&root).unwrap().hash, directory_access);
        assert_eq!(live_id(&data).unwrap(), data_id);
        assert_eq!(fs::read(&data).unwrap(), USER_DATA);
        assert_eq!(fs::read(root.join("LICENSE")).unwrap(), LICENSE);
        assert_eq!(fs::read(root.join("THIRD-PARTY-NOTICES")).unwrap(), NOTICES);
    }
}

#[test]
#[ignore = "child of the isolated Windows file transaction test"]
fn repair_interruption_child() {
    let fixture = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    assert!(fixture
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with("hedgerow-native-")));
    assert!(fixture
        .canonicalize()
        .unwrap()
        .starts_with(std::env::temp_dir().canonicalize().unwrap()));
    let operation = std::env::var("HEDGEROW_TEST_REPAIR_TRANSACTION").unwrap();
    let root = fixture.join("install");
    let installed = Installation {
        kind: InstallKind::NsisUser,
        managed: Managed::ByLauncher,
        version: Some(VERSION.parse().unwrap()),
        location: root.clone(),
    };
    let app = app(fs::read_to_string(fixture.join("public")).unwrap());
    let check_install = || {
        // Production uses this callback to recheck the registry and running
        // processes. Here only the disposable fixture is checked.
        let work = root.join(WORK);
        let slots = Slots::new(&root, &work, FILE);
        if pending(&root) {
            if operation == "stop-before-placement"
                && slots.candidate.exists()
                && !slots.original.exists()
            {
                std::process::exit(73);
            }
            if slots.original.exists() && slots.live.exists() {
                match operation.as_str() {
                    "stop-before-commit" => {
                        assert!(!work.join(COMPLETE).exists());
                        std::process::exit(74);
                    }
                    "stop-after-commit" => {
                        // Publish the same marker as production and stop before cleanup.
                        commit_marker(&work)?;
                        std::process::exit(75);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    };
    if operation == "recover" {
        assert_eq!(
            prepare(&app, &installed),
            Err(PlatformError::RepairCopyPresent)
        );
        recover_installation(&app, &installed, check_install).unwrap();
    } else {
        assert!(matches!(
            operation.as_str(),
            "repair" | "stop-before-placement" | "stop-before-commit" | "stop-after-commit"
        ));
        prepare(&app, &installed).unwrap();
        let signature = fs::read_to_string(fixture.join("signature")).unwrap();
        let artifact = hedgerow_core::verify_artifact(
            &fixture.join(super::super::ASSET),
            &signature,
            &app.update_pubkey,
            installed.version.as_ref().unwrap(),
            ArtifactKind::WindowsRepair,
        )
        .unwrap();
        assert_eq!(
            repair(&app, artifact, &signature, &installed, check_install).unwrap(),
            installed
        );
        assert_eq!(operation, "repair", "forgot to reach the interruption");
    }
    println!("finished native repair fixture");
}
