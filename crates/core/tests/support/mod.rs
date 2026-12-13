//! Helpers of the tests of `hedgerow-core`.
#![allow(dead_code)]

pub mod tls_server;

use std::sync::OnceLock;

use hedgerow_catalog::{generate_keypair, sign};
use hedgerow_core::{Net, NetPolicy};
use semver::Version;
use tls_server::TlsServer;

pub const PASSWORD: &str = "test";

pub fn ver(s: &str) -> Version {
    s.parse().unwrap()
}

/// A client that trusts only the root of `server` and accepts `localhost` and `127.0.0.1`.
pub fn net_for(server: &TlsServer, max_redirects: usize) -> Net {
    Net::with_test_root(
        NetPolicy::for_test_server(&["localhost", "127.0.0.1"], max_redirects),
        &server.root_der,
    )
    .expect("a test client")
}

/// A test key pair in the form the Tauri tooling writes (both parts base64 of the key file).
pub struct TestKey {
    pub secret: String,
    pub public: String,
}

fn generate() -> TestKey {
    let (secret, public) = generate_keypair(PASSWORD).expect("a key pair");
    TestKey { secret, public }
}

pub fn key() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

pub fn other_key() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(generate)
}

/// The signature of `bytes` with `key`, with this trusted comment.
pub fn sign_with(key: &TestKey, bytes: &[u8], trusted_comment: &str) -> String {
    sign(bytes, &key.secret, PASSWORD, trusted_comment).expect("signing works")
}
