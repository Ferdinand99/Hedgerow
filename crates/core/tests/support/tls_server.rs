//! A small HTTPS server for the tests of the network code.
//!
//! It makes its own root certificate and a certificate for `localhost` and `127.0.0.1` signed by
//! it, and answers each request the way a handler says: a body, a status, a redirect, a body that
//! stops half way, a body that never ends, a server that goes quiet. The responses are written by
//! hand so that a test can break the protocol on purpose. Every connection serves one request and
//! is closed.
#![allow(dead_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// What the server answers to one request.
#[derive(Clone)]
pub enum Reply {
    /// 200 with `Content-Length`.
    Ok(Vec<u8>),
    /// 200 with chunked transfer encoding (no `Content-Length`), in chunks of 1 KiB.
    OkChunked(Vec<u8>),
    /// An empty response with this status.
    Status(u16),
    /// 302 to this address; `{port}` is replaced by the port of the server.
    Redirect(String),
    /// Says `Content-Length: declared`, sends `sent` and closes the connection.
    Cut { declared: usize, sent: Vec<u8> },
    /// Chunked, sends `sent` as one chunk and closes without the final chunk.
    CutChunked { sent: Vec<u8> },
    /// Sends the headers and then says nothing until the client has gone.
    Stall,
    /// Waits on a test-controlled signal before sending a successful response.
    Held {
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        bytes: Vec<u8>,
    },
    /// Chunked body that sends one byte every 20 ms, 500 times.
    Drip,
}

/// What a request looked like.
#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

pub struct TlsServer {
    pub port: u16,
    /// The root certificate (DER) that signed the certificate of the server.
    pub root_der: Vec<u8>,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Request>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Identity {
    root_der: Vec<u8>,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

fn make_identity() -> Identity {
    let ca_key = KeyPair::generate().expect("a CA key");
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Hedgerow test root");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_cert = ca_params.self_signed(&ca_key).expect("a CA certificate");
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate().expect("a leaf key");
    let mut leaf_params = CertificateParams::new(Vec::<String>::new()).expect("leaf params");
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "localhost");
    leaf_params.subject_alt_names = vec![
        SanType::DnsName("localhost".try_into().expect("a DNS name")),
        SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)),
    ];
    let leaf = leaf_params
        .signed_by(&leaf_key, &issuer)
        .expect("a leaf certificate");

    Identity {
        root_der: ca_cert.der().to_vec(),
        chain: vec![leaf.der().clone()],
        key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
    }
}

impl TlsServer {
    #[allow(deprecated)] // the ring provider has no post-quantum key exchange; fine for a test
    pub async fn start(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> TlsServer {
        let identity = make_identity();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(identity.chain, identity.key)
        .expect("a server certificate");
        let acceptor = TlsAcceptor::from(Arc::new(config));

        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("a free port");
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);

        let task = {
            let connections = connections.clone();
            let requests = requests.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((tcp, _)) = listener.accept().await else {
                        return;
                    };
                    connections.fetch_add(1, Ordering::SeqCst);
                    let acceptor = acceptor.clone();
                    let handler = handler.clone();
                    let requests = requests.clone();
                    tokio::spawn(async move {
                        let Ok(tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        serve(tls, port, &*handler, &requests).await;
                    });
                }
            })
        };
        TlsServer {
            port,
            root_der: identity.root_der,
            connections,
            requests,
            task,
        }
    }

    /// `https://localhost:<port><path>`
    pub fn url(&self, path: &str) -> url::Url {
        url::Url::parse(&format!("https://localhost:{}{path}", self.port)).unwrap()
    }

    /// `https://127.0.0.1:<port><path>`
    pub fn url_ip(&self, path: &str) -> url::Url {
        url::Url::parse(&format!("https://127.0.0.1:{}{path}", self.port)).unwrap()
    }

    /// How many TCP connections were made.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// How many requests were read.
    pub fn hits(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> Option<Request> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 || stream.read(&mut byte).await.ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let path = lines.next()?.split(' ').nth(1)?.to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Some(Request { path, headers })
}

fn head(status: u16, extra: &str) -> String {
    format!("HTTP/1.1 {status} X\r\nConnection: close\r\n{extra}\r\n")
}

fn chunk(data: &[u8]) -> Vec<u8> {
    let mut out = format!("{:x}\r\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\r\n");
    out
}

async fn serve<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    mut stream: S,
    port: u16,
    handler: &(dyn Fn(&Request) -> Reply + Send + Sync),
    requests: &Mutex<Vec<Request>>,
) {
    let Some(request) = read_request(&mut stream).await else {
        return;
    };
    let reply = handler(&request);
    requests.lock().unwrap().push(request);
    let _ = write_reply(&mut stream, port, reply).await;
    let _ = stream.flush().await;
}

async fn write_reply<S: AsyncWriteExt + Unpin>(
    stream: &mut S,
    port: u16,
    reply: Reply,
) -> std::io::Result<()> {
    match reply {
        Reply::Ok(body) => {
            stream
                .write_all(head(200, &format!("Content-Length: {}\r\n", body.len())).as_bytes())
                .await?;
            stream.write_all(&body).await?;
        }
        Reply::OkChunked(body) => {
            stream
                .write_all(head(200, "Transfer-Encoding: chunked\r\n").as_bytes())
                .await?;
            for part in body.chunks(1024) {
                stream.write_all(&chunk(part)).await?;
            }
            stream.write_all(b"0\r\n\r\n").await?;
        }
        Reply::Status(code) => {
            stream
                .write_all(head(code, "Content-Length: 0\r\n").as_bytes())
                .await?;
        }
        Reply::Redirect(to) => {
            let to = to.replace("{port}", &port.to_string());
            stream
                .write_all(
                    head(302, &format!("Location: {to}\r\nContent-Length: 0\r\n")).as_bytes(),
                )
                .await?;
        }
        Reply::Cut { declared, sent } => {
            stream
                .write_all(head(200, &format!("Content-Length: {declared}\r\n")).as_bytes())
                .await?;
            stream.write_all(&sent).await?;
        }
        Reply::CutChunked { sent } => {
            stream
                .write_all(head(200, "Transfer-Encoding: chunked\r\n").as_bytes())
                .await?;
            stream.write_all(&chunk(&sent)).await?;
        }
        Reply::Stall => {
            stream
                .write_all(head(200, "Content-Length: 1000\r\n").as_bytes())
                .await?;
            stream.flush().await?;
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        Reply::Held {
            started,
            release,
            bytes,
        } => {
            started.notify_one();
            release.notified().await;
            stream
                .write_all(head(200, &format!("Content-Length: {}\r\n", bytes.len())).as_bytes())
                .await?;
            stream.write_all(&bytes).await?;
        }
        Reply::Drip => {
            stream
                .write_all(head(200, "Transfer-Encoding: chunked\r\n").as_bytes())
                .await?;
            for _ in 0..500 {
                stream.write_all(&chunk(b"x")).await?;
                stream.flush().await?;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stream.write_all(b"0\r\n\r\n").await?;
        }
    }
    Ok(())
}
