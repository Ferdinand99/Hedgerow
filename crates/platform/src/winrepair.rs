//! A deliberately small package format for in-place, same-release Windows repair.

use hedgerow_catalog::AppEntry;

pub const ASSET: &str = "hedgerow-repair-windows-x64-v1.hrp";
pub const MAX_BYTES: u64 = 128 * 1024 * 1024 + 8192;

struct Recipe {
    repo: &'static str,
    executable: &'static str,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    files: &'static [&'static str],
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    replaced: usize,
}

const NEWT: Recipe = Recipe {
    repo: "Nimble-Newt",
    executable: "nimble-newt.exe",
    files: &["nimble-newt.exe", "LICENSE", "THIRD-PARTY-NOTICES"],
    replaced: 1,
};
#[cfg(any(windows, test))]
const PDFIUM_NOTICES: [&str; 18] =
    include!("../../../fixtures/windows-repair/pdfium-8125-notices.json");

const PARTRIDGE: Recipe = Recipe {
    repo: "Patient-Partridge",
    executable: "patient-partridge.exe",
    files: &[
        "patient-partridge.exe",
        "partridge-engine.exe",
        "partridge-signer.exe",
        "pdfium.dll",
        "LICENSE",
        "THIRD-PARTY-NOTICES",
        "pdfium-LICENSE",
    ],
    replaced: 4,
};

fn recipe(app: &AppEntry) -> Option<&'static Recipe> {
    let recipe = match app.id.as_str() {
        "nimble-newt" => &NEWT,
        "patient-partridge" => &PARTRIDGE,
        _ => return None,
    };
    let expected = format!(
        "https://github.com/Ferdinand99/{}/releases/latest/download/latest.json",
        recipe.repo
    );
    let target = app.platforms.windows_x86_64.as_ref()?;
    (target.exe_name == recipe.executable && app.latest_json_url.as_str() == expected)
        .then_some(recipe)
}

pub fn repository(app: &AppEntry) -> Option<&'static str> {
    Some(recipe(app)?.repo)
}

#[cfg(any(windows, test))]
fn lowercase_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(char::from(DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    output
}

#[cfg(any(windows, test))]
mod payload {
    use sha2::{Digest, Sha256};
    use std::io::{self, Read};

    use super::{lowercase_hex, Recipe, PDFIUM_NOTICES};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Header {
        app: String,
        version: String,
        files: Vec<Item>,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Item {
        name: String,
        length: u64,
        sha256: String,
    }

    pub(super) struct File {
        pub name: String,
        pub expected: String,
        pub replacement: Option<Vec<u8>>,
    }

    pub(super) fn read(
        mut reader: impl Read,
        app: &str,
        version: &str,
        recipe: &Recipe,
    ) -> io::Result<Vec<File>> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Windows repair inventory",
            )
        };
        let mut prefix = [0; 10];
        reader.read_exact(&mut prefix)?;
        if &prefix[..6] != b"HRPW1\n" {
            return Err(invalid());
        }
        let length = u32::from_le_bytes(prefix[6..].try_into().map_err(|_| invalid())?) as usize;
        if !(1..=8_000).contains(&length) {
            return Err(invalid());
        }
        let mut header = vec![0; length];
        reader.read_exact(&mut header)?;
        let header: Header = serde_json::from_slice(&header)?;
        let notices: &[&str] = if app == "patient-partridge" {
            &PDFIUM_NOTICES
        } else {
            &[]
        };
        let expected = recipe.files.iter().chain(notices);
        if header.app != app
            || header.version != version
            || header.files.len() != recipe.files.len() + notices.len()
        {
            return Err(invalid());
        }
        let mut total = 0u64;
        let mut files = Vec::with_capacity(header.files.len());
        for (index, (item, name)) in header.files.into_iter().zip(expected).enumerate() {
            if item.name != *name || item.length == 0 {
                return Err(invalid());
            }
            total = total.checked_add(item.length).ok_or_else(invalid)?;
            if total > 128 * 1024 * 1024 {
                return Err(invalid());
            }
            let mut bytes = vec![0; item.length as usize];
            reader.read_exact(&mut bytes)?;
            if lowercase_hex(&Sha256::digest(&bytes)) != item.sha256 {
                return Err(invalid());
            }
            let replace = index < recipe.replaced;
            if replace && !x64_pe(&bytes) {
                return Err(invalid());
            }
            files.push(File {
                name: item.name,
                expected: item.sha256,
                replacement: replace.then_some(bytes),
            });
        }
        if reader.read(&mut [0])? != 0 {
            return Err(invalid());
        }
        Ok(files)
    }

    fn x64_pe(bytes: &[u8]) -> bool {
        let Some(offset) = bytes
            .get(60..64)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
        else {
            return false;
        };
        let offset = offset as usize;
        bytes.starts_with(b"MZ")
            && bytes
                .get(offset..)
                .is_some_and(|pe| pe.starts_with(b"PE\0\0\x64\x86"))
    }
}

#[cfg(windows)]
pub(crate) mod native;

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn lowercase_hex_preserves_every_digit() {
        assert_eq!(
            lowercase_hex(&[0, 9, 10, 15, 16, 128, 255]),
            "00090a0f1080ff"
        );
    }

    #[test]
    fn partridge_requires_signed_notices_and_never_replaces_them() {
        let fixture = PDFIUM_NOTICES;
        let encode = |notices: &[&str]| {
            let mut body = Vec::new();
            let mut inventory = Vec::new();
            for (index, name) in PARTRIDGE.files.iter().chain(notices.iter()).enumerate() {
                let mut bytes = vec![0; 72];
                if index < PARTRIDGE.replaced {
                    bytes[..2].copy_from_slice(b"MZ");
                    bytes[60] = 64;
                    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
                }
                inventory.push(serde_json::json!({
                    "name": name, "length": bytes.len(), "sha256": lowercase_hex(&Sha256::digest(&bytes)),
                }));
                body.extend(bytes);
            }
            let header = serde_json::to_vec(&serde_json::json!({
                "app": "patient-partridge", "version": "1.2.3", "files": inventory,
            }))
            .unwrap();
            let mut bytes = b"HRPW1\n".to_vec();
            bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
            bytes.extend(header);
            bytes.extend(body);
            bytes
        };
        let valid = encode(&fixture);
        let files =
            payload::read(valid.as_slice(), "patient-partridge", "1.2.3", &PARTRIDGE).unwrap();
        assert_eq!(
            files
                .iter()
                .filter(|file| file.replacement.is_some())
                .count(),
            4
        );
        assert!(payload::read(
            encode(&fixture[..4]).as_slice(),
            "patient-partridge",
            "1.2.3",
            &PARTRIDGE
        )
        .is_err());
        assert!(files
            .iter()
            .skip(PARTRIDGE.files.len())
            .zip(fixture)
            .all(|(actual, name)| {
                actual.name == name
                    && actual.replacement.is_none()
                    && actual.expected == lowercase_hex(&Sha256::digest([0u8; 72]))
            }));
        for invalid in [
            "pdfium-licenses/../a.txt",
            "pdfium-licenses/ABSEIL.txt",
            "pdfium-licenses/CON.txt",
            "pdfium-licenses/unexpected.txt",
        ] {
            let mut wrong = fixture;
            wrong[0] = invalid;
            assert!(
                payload::read(
                    encode(&wrong).as_slice(),
                    "patient-partridge",
                    "1.2.3",
                    &PARTRIDGE
                )
                .is_err(),
                "{invalid}"
            );
        }
        let mut reordered = fixture;
        reordered.swap(0, 1);
        assert!(payload::read(
            encode(&reordered).as_slice(),
            "patient-partridge",
            "1.2.3",
            &PARTRIDGE
        )
        .is_err());
        let mut duplicate = fixture;
        duplicate[0] = duplicate[1];
        assert!(payload::read(
            encode(&duplicate).as_slice(),
            "patient-partridge",
            "1.2.3",
            &PARTRIDGE
        )
        .is_err());
    }

    /// Non-publishing interoperability check. Run explicitly with a producer's unsigned
    /// package, expected AppId and version; the production decoder still does the parsing.
    #[test]
    #[ignore = "requires HEDGEROW_REPAIR_PACKAGE, HEDGEROW_REPAIR_APP and HEDGEROW_REPAIR_VERSION"]
    fn reads_external_unsigned_repair_package() {
        let path = std::env::var_os("HEDGEROW_REPAIR_PACKAGE").expect("unsigned producer package");
        let app = std::env::var("HEDGEROW_REPAIR_APP").expect("expected app ID");
        let version = std::env::var("HEDGEROW_REPAIR_VERSION").expect("expected release version");
        let recipe = match app.as_str() {
            "nimble-newt" => &NEWT,
            "patient-partridge" => &PARTRIDGE,
            _ => panic!("unsupported producer"),
        };
        let file = std::fs::File::open(path).unwrap();
        assert!(file.metadata().unwrap().len() <= MAX_BYTES);
        let parsed =
            payload::read(file, &app, &version, recipe).expect("compatible producer package");
        assert_eq!(parsed[0].name, recipe.executable);
        assert!(parsed.iter().all(|file| file.expected.len() == 64));
    }

    #[test]
    fn verifies_exact_inventory_version_and_bytes() {
        let mut exe = vec![0; 72];
        exe[..2].copy_from_slice(b"MZ");
        exe[60] = 64;
        exe[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        let files = [&exe[..], &b"license"[..], &b"notices"[..]];
        let header = serde_json::to_vec(&serde_json::json!({
            "app": "nimble-newt", "version": "1.2.3",
            "files": NEWT.files.iter().zip(files).map(|(name, bytes)| serde_json::json!({
                "name": name, "length": bytes.len(), "sha256": lowercase_hex(&Sha256::digest(bytes)),
            })).collect::<Vec<_>>()
        })).unwrap();
        let mut bytes = b"HRPW1\n".to_vec();
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&header);
        for file in files {
            bytes.extend_from_slice(file);
        }
        let parsed = payload::read(bytes.as_slice(), "nimble-newt", "1.2.3", &NEWT).unwrap();
        assert_eq!(parsed[0].name, NEWT.executable);
        assert_eq!(
            parsed[1].expected,
            lowercase_hex(&Sha256::digest(b"license"))
        );
        assert_eq!(parsed[0].replacement.as_ref().unwrap(), &exe);
        assert!(parsed[1].replacement.is_none());
        assert!(payload::read(bytes.as_slice(), "nimble-newt", "1.2.4", &NEWT).is_err());
        *bytes.last_mut().unwrap() ^= 1;
        assert!(payload::read(bytes.as_slice(), "nimble-newt", "1.2.3", &NEWT).is_err());
    }
}
