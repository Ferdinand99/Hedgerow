//! HTTPS to a short list of hosts.
//!
//! Everything the launcher fetches goes through [`Net`]: the catalog, `latest.json`, signatures,
//! icons and the installers themselves. The rules are in the type and not left to the callers:
//!
//! - Only `https`. The client is also built with `https_only`, so a plain `http` request is
//!   refused twice.
//! - Only the hosts of the [`NetPolicy`], on the default port, without a user name or password.
//!   A host that merely looks like an allowed one (`github.com.example.org`, `localhost.`) is
//!   another host.
//! - A redirect is checked against the same rules at every hop, before the next request is sent,
//!   and a redirect chain has a length limit. The first address is checked before anything is
//!   sent, and the address that finally answered is checked once more.
//! - Every body has a size limit, checked against `Content-Length` before the body is read and
//!   against the bytes that actually arrive. Nothing is decompressed.
//! - TLS is rustls with the Mozilla roots built into the program. The roots of the operating
//!   system are not used and there is no way to add a root, except in tests (the feature
//!   `test-support`), where the client trusts the test root and nothing else.
//! - A download is written to `<file>.partial` and given its name only when the whole body has
//!   arrived. Whatever stops it (an error, a full disk, the caller dropping the future) removes
//!   the partial file, and a file that was already there is left alone.
//! - No credentials, cookies or referrer are sent, and no cookie is kept. Only the connections are
//!   reused. The one exception is opt-in and made by [`Net::with_bearer_for_host`], which the
//!   launcher never calls: a bearer token for one exact host, sent to that host only. It is
//!   marked sensitive, so it is not shown in debug output, and it is dropped when a redirect
//!   leaves the host.

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderValue, ACCEPT, AUTHORIZATION};
use reqwest::redirect::Policy;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::AsyncWriteExt;
use url::{Host, Url};

/// The longest signature file that is downloaded. A signature is a few hundred bytes.
pub const MAX_SIGNATURE_BYTES: usize = 4096;

/// What a request for a file asks for. api.github.com/.../releases/assets/<id>, the address that
/// tauri-action writes in latest.json, answers with JSON about the asset unless the file itself is
/// asked for.
const ACCEPT_FILE: &str = "application/octet-stream";

const USER_AGENT: &str = concat!("Hedgerow/", env!("CARGO_PKG_VERSION"));
/// How long a connection may take to be made.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection may be silent before the request is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a small download (catalog, `latest.json`, signature) may take in all, however
/// slowly the bytes come.
const SMALL_TOTAL_TIMEOUT: Duration = Duration::from_secs(120);

/// Why a request was not made or did not give a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// The address (or a redirect) is not `https`.
    NotHttps,
    /// The host is not on the list of the policy.
    HostNotAllowed(String),
    /// The address has a user name or password, or a port that is not the default one.
    BadUrl(String),
    /// More redirects than the policy allows.
    TooManyRedirects,
    /// The body is larger than the limit.
    TooLarge,
    /// A signature file was not valid UTF-8.
    InvalidSignatureText,
    /// The server answered with this status.
    Status(u16),
    /// The server could not be reached.
    Offline,
    /// The server was silent for too long, or the download took too long.
    Timeout,
    /// The certificate of the server was not accepted (or the TLS handshake failed).
    Tls(String),
    /// The disk is full.
    DiskFull,
    /// The shared download directory could not be written.
    DownloadStorage(String),
    /// Anything else: the connection broke, the body ended early, a file could not be written.
    Io(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::NotHttps => write!(f, "only https addresses are used"),
            NetError::HostNotAllowed(h) => write!(f, "the host {h:?} is not allowed"),
            NetError::BadUrl(why) => write!(f, "the address is not accepted: {why}"),
            NetError::TooManyRedirects => write!(f, "too many redirects"),
            NetError::TooLarge => write!(f, "the download is larger than the limit"),
            NetError::InvalidSignatureText => write!(f, "the signature is not valid UTF-8"),
            NetError::Status(code) => write!(f, "the server answered with status {code}"),
            NetError::Offline => write!(f, "the server could not be reached"),
            NetError::Timeout => write!(f, "the server did not answer in time"),
            NetError::Tls(why) => write!(f, "the secure connection failed: {why}"),
            NetError::DiskFull => write!(f, "the disk is full"),
            NetError::Io(why) | NetError::DownloadStorage(why) => write!(f, "{why}"),
        }
    }
}

impl StdError for NetError {}

/// Which hosts may be asked and how many redirects may be followed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetPolicy {
    /// Host names in lower case. A host is allowed only when it is on this list as a whole.
    pub allowed_hosts: Vec<String>,
    /// How many redirects a request may follow.
    pub max_redirects: usize,
    /// Whether another port than 443 is accepted. Only the tests, which use a local server on a
    /// free port, can make this true.
    any_port: bool,
}

impl NetPolicy {
    /// The catalog: `hedgerow.tools`, and no redirect.
    pub fn catalog() -> NetPolicy {
        NetPolicy {
            allowed_hosts: vec!["hedgerow.tools".into()],
            max_redirects: 0,
            any_port: false,
        }
    }

    /// The releases of the apps and of the launcher: GitHub, and the hosts GitHub redirects
    /// release downloads to.
    pub fn releases() -> NetPolicy {
        NetPolicy {
            allowed_hosts: [
                "github.com",
                "api.github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            ]
            .map(String::from)
            .to_vec(),
            max_redirects: 5,
            any_port: false,
        }
    }

    /// A policy for a local test server: these hosts, on any port.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test_server(hosts: &[&str], max_redirects: usize) -> NetPolicy {
        NetPolicy {
            allowed_hosts: hosts.iter().map(|h| h.to_ascii_lowercase()).collect(),
            max_redirects,
            any_port: true,
        }
    }

    /// Whether a request to this address may be made.
    pub fn check_url(&self, url: &Url) -> Result<(), NetError> {
        if url.scheme() != "https" {
            return Err(NetError::NotHttps);
        }
        let host = match url.host() {
            Some(Host::Domain(d)) => d.to_string(),
            Some(Host::Ipv4(a)) => a.to_string(),
            Some(Host::Ipv6(a)) => a.to_string(),
            None => return Err(NetError::HostNotAllowed(String::new())),
        };
        if !self
            .allowed_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&host))
        {
            return Err(NetError::HostNotAllowed(host));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(NetError::BadUrl("it has a user name or password".into()));
        }
        // `https` and port 443 is no port at all in a parsed address.
        if !self.any_port && url.port().is_some() {
            return Err(NetError::BadUrl("it has a port".into()));
        }
        Ok(())
    }
}

/// A refusal made inside the redirect policy; it travels through reqwest's error and is turned
/// back into the [`NetError`] by [`classify`].
#[derive(Debug)]
struct Refused(NetError);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl StdError for Refused {}

#[derive(Clone, Copy)]
struct Timeouts {
    connect: Duration,
    stall: Duration,
    total_small: Duration,
}

const DEFAULT_TIMEOUTS: Timeouts = Timeouts {
    connect: CONNECT_TIMEOUT,
    stall: STALL_TIMEOUT,
    total_small: SMALL_TOTAL_TIMEOUT,
};

/// A bearer token and the one host it may be sent to.
struct Bearer {
    host: String,
    /// `Bearer <token>`, marked sensitive.
    value: HeaderValue,
}

/// The HTTPS client of the launcher. Cheap to clone; the clones share their connections.
#[derive(Clone)]
pub struct Net {
    client: reqwest::Client,
    policy: Arc<NetPolicy>,
    timeouts: Timeouts,
    /// Only set by [`Net::with_bearer_for_host`]; `None` for everything the launcher builds.
    bearer: Option<Arc<Bearer>>,
}

impl fmt::Debug for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Net")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

/// The crypto provider of rustls: ring. aws-lc-rs would give post-quantum key exchange, but it
/// needs a C and assembly build and carries the OpenSSL licence; what is downloaded here is
/// public and is authenticated by minisign signatures, so the key exchange only has to be sound,
/// and not future-proof against recorded traffic. To be looked at again with rustls 0.24.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn builtin_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

impl Net {
    /// A client for this policy, with the built-in roots.
    pub fn new(policy: NetPolicy) -> Result<Net, NetError> {
        Net::build(policy, builtin_roots(), false, DEFAULT_TIMEOUTS)
    }

    /// A client that trusts the given root certificate (DER) and nothing else, and does not use a
    /// proxy. Only for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_root(policy: NetPolicy, root_der: &[u8]) -> Result<Net, NetError> {
        Net::with_test_root_timeouts(policy, root_der, STALL_TIMEOUT, SMALL_TOTAL_TIMEOUT)
    }

    /// [`Net::with_test_root`] with other timeouts: how long a connection may be silent, and the
    /// longest a small download may take in all. Only for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_root_timeouts(
        policy: NetPolicy,
        root_der: &[u8],
        stall: Duration,
        total_small: Duration,
    ) -> Result<Net, NetError> {
        let mut roots = RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(root_der.to_vec()))
            .map_err(|e| NetError::Tls(e.to_string()))?;
        Net::build(
            policy,
            roots,
            true,
            Timeouts {
                connect: CONNECT_TIMEOUT,
                stall,
                total_small,
            },
        )
    }

    fn build(
        policy: NetPolicy,
        roots: RootCertStore,
        test: bool,
        timeouts: Timeouts,
    ) -> Result<Net, NetError> {
        let mut tls = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| NetError::Tls(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        // reqwest is built without HTTP/2.
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];

        let policy = Arc::new(policy);
        let redirects = {
            let policy = policy.clone();
            Policy::custom(move |attempt| {
                // The target first: a redirect to a host that is not allowed is that, however long
                // the chain is.
                if let Err(e) = policy.check_url(attempt.url()) {
                    return attempt.error(Refused(e));
                }
                // `previous` holds the first address and the redirects followed so far.
                if attempt.previous().len() > policy.max_redirects {
                    return attempt.error(Refused(NetError::TooManyRedirects));
                }
                attempt.follow()
            })
        };
        let mut builder = reqwest::Client::builder()
            .use_preconfigured_tls(tls)
            .https_only(true)
            .redirect(redirects)
            .connect_timeout(timeouts.connect)
            .read_timeout(timeouts.stall)
            .user_agent(USER_AGENT)
            .referer(false);
        if test {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|e| NetError::Io(e.without_url().to_string()))?;
        Ok(Net {
            client,
            policy,
            timeouts,
            bearer: None,
        })
    }

    /// The same client, but a request whose address has exactly this host (and is `https`) carries
    /// `Authorization: Bearer <token>`, marked sensitive. No other host gets it, and it is not
    /// forwarded when a redirect goes to another host or port (the client drops it there).
    ///
    /// This is for the tool, which asks `api.github.com` as an authenticated client so that the
    /// limit for requests without a token does not apply. The launcher does not call it. The token
    /// is never part of an error or of the debug output.
    pub fn with_bearer_for_host(mut self, host: &str, token: &str) -> Result<Net, NetError> {
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| NetError::Io("the token is not usable in an HTTP header".into()))?;
        value.set_sensitive(true);
        self.bearer = Some(Arc::new(Bearer {
            host: host.to_ascii_lowercase(),
            value,
        }));
        Ok(self)
    }

    /// Sends the request and checks where it ended up and what the server said.
    async fn send(&self, url: &Url, accept: &'static str) -> Result<reqwest::Response, NetError> {
        self.policy.check_url(url)?;
        let mut request = self
            .client
            .get(url.clone())
            .header(ACCEPT, HeaderValue::from_static(accept));
        if let Some(bearer) = &self.bearer {
            // Only the address that was asked for, never a redirect target: reqwest drops the
            // header when a redirect goes to another host or port.
            if url
                .host_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(&bearer.host))
            {
                request = request.header(AUTHORIZATION, bearer.value.clone());
            }
        }
        let response = request.send().await.map_err(classify)?;
        // The redirect policy has seen every hop; this is the one that answered.
        self.policy.check_url(response.url())?;
        let status = response.status();
        if !status.is_success() {
            return Err(NetError::Status(status.as_u16()));
        }
        Ok(response)
    }

    /// Downloads a small file into memory: the catalog, `latest.json`, a signature. The whole
    /// request may take two minutes at the most, however slowly the bytes come.
    pub async fn get_small(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>, NetError> {
        self.get_small_accepting(url, max_bytes, ACCEPT_FILE).await
    }

    /// [`Net::get_small`] for an address that answers with a document of this media type and not
    /// with a file: the API of GitHub refuses `application/octet-stream` for a list of releases
    /// (status 415) and wants `application/vnd.github+json`.
    pub async fn get_small_accepting(
        &self,
        url: &Url,
        max_bytes: usize,
        accept: &'static str,
    ) -> Result<Vec<u8>, NetError> {
        self.policy.check_url(url)?;
        tokio::time::timeout(
            self.timeouts.total_small,
            self.get_small_inner(url, max_bytes, accept),
        )
        .await
        .map_err(|_| NetError::Timeout)?
    }

    async fn get_small_inner(
        &self,
        url: &Url,
        max_bytes: usize,
        accept: &'static str,
    ) -> Result<Vec<u8>, NetError> {
        let mut response = self.send(url, accept).await?;
        if let Some(declared) = response.content_length() {
            if declared > max_bytes as u64 {
                return Err(NetError::TooLarge);
            }
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(classify)? {
            if body.len().saturating_add(chunk.len()) > max_bytes {
                return Err(NetError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    /// Downloads a signature file (at most [`MAX_SIGNATURE_BYTES`]) as text, without the white
    /// space around it.
    pub async fn get_signature(&self, url: &Url) -> Result<String, NetError> {
        let bytes = self.get_small(url, MAX_SIGNATURE_BYTES).await?;
        let text = String::from_utf8(bytes).map_err(|_| NetError::InvalidSignatureText)?;
        Ok(text.trim().to_string())
    }

    /// Downloads a file to `dest` and gives the number of bytes. `progress` is called with the
    /// bytes so far and the total, when the server has told it, before the first byte and after
    /// every piece.
    ///
    /// The file is first written as `<dest>.partial` and renamed when the whole body is there, so
    /// there is never a half file under the name `dest`. If anything goes wrong, or the future is
    /// dropped, the partial file is removed and a `dest` that was there stays as it was.
    pub async fn download_to(
        &self,
        url: &Url,
        dest: &Path,
        max_bytes: u64,
        progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<u64, NetError> {
        self.policy.check_url(url)?;
        let mut response = self.send(url, ACCEPT_FILE).await?;
        let total = response.content_length();
        if total.is_some_and(|t| t > max_bytes) {
            return Err(NetError::TooLarge);
        }

        let mut partial_name = dest.as_os_str().to_owned();
        partial_name.push(".partial");
        let partial = PathBuf::from(partial_name);
        // A leftover of an earlier run that did not get to clean up.
        match tokio::fs::remove_file(&partial).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(net_error_from_io(&e)),
        }
        // The guard is made before the file, so that it is dropped after it: the file is closed
        // when the partial file is removed.
        let mut guard = PartialFile {
            path: partial.clone(),
            keep: false,
        };
        // `create_new` so that nothing that appeared in the meantime (a link, say) is written to.
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
            .await
            .map_err(|e| net_error_from_io(&e))?;

        let mut written: u64 = 0;
        progress(0, total);
        while let Some(chunk) = response.chunk().await.map_err(classify)? {
            written += chunk.len() as u64;
            if written > max_bytes {
                return Err(NetError::TooLarge);
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| net_error_from_io(&e))?;
            progress(written, total);
        }
        if total.is_some_and(|t| t != written) {
            return Err(NetError::Io("the download ended early".into()));
        }
        file.flush().await.map_err(|e| net_error_from_io(&e))?;
        file.sync_all().await.map_err(|e| net_error_from_io(&e))?;
        // Closed before it is renamed (Windows will not rename an open file).
        drop(file.into_std().await);
        tokio::fs::rename(&partial, dest)
            .await
            .map_err(|e| net_error_from_io(&e))?;
        guard.keep = true;
        Ok(written)
    }
}

/// Removes the partial file when it is dropped, unless the download finished.
struct PartialFile {
    path: PathBuf,
    keep: bool,
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What an error of the file system is, in the terms of the network code: a full disk is told
/// apart, and any other destination failure is classified as shared download storage.
pub fn net_error_from_io(e: &io::Error) -> NetError {
    if e.kind() == io::ErrorKind::StorageFull {
        NetError::DiskFull
    } else {
        NetError::DownloadStorage(e.to_string())
    }
}

/// The rustls error somewhere inside this error, if there is one. An `io::Error` hands the error
/// it carries on without showing it as its source, so it is looked into by hand.
fn tls_error(err: &(dyn StdError + 'static)) -> Option<String> {
    if let Some(e) = err.downcast_ref::<rustls::Error>() {
        return Some(e.to_string());
    }
    let inner = err.downcast_ref::<io::Error>()?.get_ref()?;
    tls_error(inner)
}

/// Turns an error of reqwest into a [`NetError`]: our own refusals come back as they were made,
/// a failed certificate check is told apart from a server that is not there.
fn classify(e: reqwest::Error) -> NetError {
    let e = e.without_url();
    let mut source: Option<&(dyn StdError + 'static)> = Some(&e);
    while let Some(err) = source {
        if let Some(Refused(refusal)) = err.downcast_ref::<Refused>() {
            return refusal.clone();
        }
        if let Some(tls) = tls_error(err) {
            return NetError::Tls(tls);
        }
        source = err.source();
    }
    if e.is_timeout() {
        NetError::Timeout
    } else if e.is_connect() {
        NetError::Offline
    } else {
        NetError::Io(e.to_string())
    }
}
