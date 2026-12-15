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

    use super::{lowercase_hex, Recipe};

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
        if header.app != app
            || header.version != version
            || header.files.len() < recipe.files.len()
            || header.files.len() > 64
            || (app != "patient-partridge" && header.files.len() != recipe.files.len())
        {
            return Err(invalid());
        }
        let extra = &header.files[recipe.files.len()..];
        if app == "patient-partridge"
            && (extra.len() < 5
                || !extra
                    .iter()
                    .any(|item| item.name == "pdfium-licenses/pdfium.txt")
                || extra.windows(2).any(|pair| pair[0].name >= pair[1].name)
                || extra.iter().any(|item| !notice_name(&item.name)))
        {
            return Err(invalid());
        }
        let mut total = 0u64;
        let mut files = Vec::with_capacity(header.files.len());
        for (index, item) in header.files.into_iter().enumerate() {
            if recipe
                .files
                .get(index)
                .is_some_and(|name| *name != item.name)
                || item.length == 0
            {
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

    fn notice_name(path: &str) -> bool {
        let Some(file) = path.strip_prefix("pdfium-licenses/") else {
            return false;
        };
        let Some(stem) = file.strip_suffix(".txt") else {
            return false;
        };
        stem.len() <= 51
            && stem
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && stem.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
            && !matches!(
                stem.split('.').next(),
                Some(
                    "con"
                        | "nul"
                        | "prn"
                        | "aux"
                        | "com1"
                        | "com2"
                        | "com3"
                        | "com4"
                        | "com5"
                        | "com6"
                        | "com7"
                        | "com8"
                        | "com9"
                        | "lpt1"
                        | "lpt2"
                        | "lpt3"
                        | "lpt4"
                        | "lpt5"
                        | "lpt6"
                        | "lpt7"
                        | "lpt8"
                        | "lpt9"
                )
            )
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
        let fixture = [
            "pdfium-licenses/a.txt",
            "pdfium-licenses/b.txt",
            "pdfium-licenses/c.txt",
            "pdfium-licenses/d.txt",
            "pdfium-licenses/pdfium.txt",
        ];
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
        let mut wrong = fixture;
        wrong[0] = "pdfium-licenses/../a.txt";
        assert!(payload::read(
            encode(&wrong).as_slice(),
            "patient-partridge",
            "1.2.3",
            &PARTRIDGE
        )
        .is_err());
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
        assert_eq!(parsed[0].replacement.as_ref().unwrap(), &exe);
        assert!(parsed[1].replacement.is_none());
        assert!(payload::read(bytes.as_slice(), "nimble-newt", "1.2.4", &NEWT).is_err());
        *bytes.last_mut().unwrap() ^= 1;
        assert!(payload::read(bytes.as_slice(), "nimble-newt", "1.2.3", &NEWT).is_err());
    }
}
