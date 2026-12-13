//! Helpers of the tests: synthetic keys made at run time (no key is ever stored in the
//! repository), the valid fixture, and ways to change the fixture and sign the result.
#![allow(dead_code)]

use std::sync::OnceLock;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hedgerow_catalog::{generate_keypair, sign, TrustedKeys};
use jiff::Timestamp;
use serde_json::Value;

pub const PASSWORD: &str = "test";
pub const TRUSTED_COMMENT: &str = "timestamp:1\tfile:catalog.json";

/// A test key pair as the Tauri tooling stores them: both parts are base64 of the key file.
pub struct TestKey {
    pub secret: String,
    pub public: String,
}

fn generate() -> TestKey {
    let (secret, public) = generate_keypair(PASSWORD).expect("a key pair can be generated");
    TestKey { secret, public }
}

pub fn primary() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

pub fn reserve() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// A key that is not among the trusted ones.
pub fn other() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// The trusted keys of the tests: primary (active) and reserve, which may revoke.
pub fn keys() -> TrustedKeys {
    TrustedKeys::from_roles(&[&primary().public], &[&reserve().public])
}

/// The key id (hex) of a test key.
pub fn id_of(key: &TestKey) -> String {
    let ids = TrustedKeys::from_pub_texts(&[&key.public]).ids();
    assert_eq!(ids.len(), 1);
    ids.into_iter().next().unwrap()
}

pub fn sign_with(key: &TestKey, bytes: &[u8]) -> String {
    sign(bytes, &key.secret, PASSWORD, TRUSTED_COMMENT).expect("signing works")
}

/// 2026-12-14T00:00:00Z, one day after the fixture was generated.
pub fn now() -> Timestamp {
    "2026-12-14T00:00:00Z".parse().unwrap()
}

pub fn fixture_bytes() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/catalog-valid.json"
    ))
    .expect("the fixture exists")
}

pub fn fixture_json() -> Value {
    serde_json::from_slice(&fixture_bytes()).unwrap()
}

/// The fixture after `change` has edited its JSON.
pub fn with(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value = fixture_json();
    change(&mut value);
    serde_json::to_vec_pretty(&value).unwrap()
}

/// The text of a signature (the decoded base64) and back, to build broken signatures.
pub fn sig_text(sig_b64: &str) -> String {
    String::from_utf8(STANDARD.decode(sig_b64).unwrap()).unwrap()
}

pub fn sig_b64(text: &str) -> String {
    STANDARD.encode(text.as_bytes())
}
