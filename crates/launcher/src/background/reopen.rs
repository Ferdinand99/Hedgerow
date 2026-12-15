//! One loopback message per secondary launch. Only the primary can acknowledge a show.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::mem::size_of;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::hmac;

const ENDPOINT: &str = "reopen-endpoint";
const FORMAT: &[u8; 8] = b"HDG-ROP2";
const PREVIOUS_FORMAT: &[u8; 8] = b"HDG-ROP1";
const WAIT: Duration = Duration::from_secs(2);
const RETAIN: Duration = Duration::from_secs(5);
const PROOF_WAIT: Duration = Duration::from_millis(600);
const DISCOVERY_POLL: Duration = Duration::from_millis(40);
const MAX_CONNECTIONS: usize = 16;
const WAIT_MS: u64 = WAIT.as_millis() as u64;
const MAX_SERVED: usize = 64;
const MAX_ACK_ATTEMPTS: u8 = 3;
const MAX_SETUP_ATTEMPTS: u8 = 4;
type Nonce = [u8; 16];
const ENDPOINT_SIZE: usize = FORMAT.len() + 2 + size_of::<Nonce>();
type Tag = [u8; 32];
type Request = [u8; size_of::<Nonce>() + size_of::<u64>()];
const SIGNED_REQUEST_SIZE: usize = size_of::<Request>() + size_of::<Tag>();
const AUTH_MESSAGE_SIZE: usize = 1 + size_of::<Nonce>() + size_of::<Request>();

#[derive(Clone, Copy)]
enum Purpose {
    ServerProof = 1,
    Request = 2,
    Receipt = 3,
}

fn message(purpose: Purpose, challenge: &Nonce, request: &Request) -> [u8; AUTH_MESSAGE_SIZE] {
    let mut bytes = [0; AUTH_MESSAGE_SIZE];
    bytes[0] = purpose as u8;
    bytes[1..17].copy_from_slice(challenge);
    bytes[17..].copy_from_slice(request);
    bytes
}

fn sign(key: &hmac::Key, purpose: Purpose, challenge: &Nonce, request: &Request) -> Tag {
    hmac::sign(key, &message(purpose, challenge, request))
        .as_ref()
        .try_into()
        .unwrap()
}

fn verify(
    key: &hmac::Key,
    purpose: Purpose,
    challenge: &Nonce,
    request: &Request,
    tag: &Tag,
) -> io::Result<()> {
    hmac::verify(key, &message(purpose, challenge, request), tag)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "invalid reopen authentication"))
}

#[derive(PartialEq, Eq)]
struct Endpoint {
    port: u16,
    token: Nonce,
}

impl Endpoint {
    fn encode(&self) -> [u8; ENDPOINT_SIZE] {
        let mut wire = [0; ENDPOINT_SIZE];
        wire[..8].copy_from_slice(FORMAT);
        wire[8..10].copy_from_slice(&self.port.to_be_bytes());
        wire[10..].copy_from_slice(&self.token);
        wire
    }

    fn read(file: &File, allow_previous: bool) -> io::Result<Self> {
        let mut wire = [0; ENDPOINT_SIZE];
        let mut file = file;
        file.read_exact(&mut wire)?;
        let version = &wire[..8];
        if !(version == FORMAT || (allow_previous && version == PREVIOUS_FORMAT))
            || file.read(&mut [0])? != 0
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "unknown reopen endpoint",
            ));
        }
        let port = u16::from_be_bytes(wire[8..10].try_into().unwrap());
        if port == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "invalid reopen port",
            ));
        }
        Ok(Self {
            port,
            token: wire[10..].try_into().unwrap(),
        })
    }
}

fn open_endpoint(directory: &Path, options: &OpenOptions) -> io::Result<File> {
    if !super::is_marker_directory(&fs::symlink_metadata(directory)?) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "unexpected reopen profile directory",
        ));
    }
    let path = directory.join(ENDPOINT);
    let plain = |meta: fs::Metadata| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
        meta.is_file()
    };
    if fs::symlink_metadata(&path).is_ok_and(|meta| !plain(meta)) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "unexpected reopen endpoint file",
        ));
    }
    let file = options.open(path)?;
    if !plain(file.metadata()?) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "unexpected reopen endpoint handle",
        ));
    }
    Ok(file)
}

fn publish(directory: &Path, endpoint: &Endpoint) -> io::Result<()> {
    if !super::is_marker_directory(&fs::symlink_metadata(directory)?) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "unexpected reopen profile directory",
        ));
    }
    let path = directory.join(ENDPOINT);
    if matches!(fs::symlink_metadata(&path), Err(error) if error.kind() == ErrorKind::NotFound) {
        let mut new = tempfile::NamedTempFile::new_in(directory)?;
        new.write_all(&endpoint.encode())?;
        match new.persist_noclobber(&path) {
            Ok(_) => return Ok(()),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.error),
        }
    }

    // Only refresh a recognizable descriptor through the same open handle.
    // Neither side deletes or replaces a directory, even on timeout or shutdown.
    let mut file = open_endpoint(directory, OpenOptions::new().read(true).write(true))?;
    Endpoint::read(&file, true)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&endpoint.encode())
}

fn random_nonce() -> io::Result<Nonce> {
    let mut nonce = [0; size_of::<Nonce>()];
    getrandom::fill(&mut nonce).map_err(|_| io::Error::other("could not create a reopen nonce"))?;
    Ok(nonce)
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |age| age.as_millis() as u64)
}

pub fn request_reopen(directory: &Path) -> io::Result<()> {
    let until = Instant::now() + WAIT;
    let deadline_ms = epoch_ms().saturating_add(WAIT_MS);
    let id = random_nonce()?;
    loop {
        remaining(until)?;
        let proof_until = until.min(Instant::now() + PROOF_WAIT);
        if let Ok((mut stream, endpoint)) = connect(directory, proof_until) {
            let key = hmac::Key::new(hmac::HMAC_SHA256, &endpoint.token);
            let challenge = random_nonce()?;
            // Probe a stale port without exposing the token or sending a show request.
            if prove_primary(&mut stream, &key, &challenge, proof_until).is_ok()
                && read_endpoint(directory).is_ok_and(|current| current == endpoint)
            {
                // Once dispatch starts, never reconnect, even if the receipt is lost.
                return dispatch(stream, &key, &challenge, id, deadline_ms, until);
            }
        }
        std::thread::sleep(
            until
                .saturating_duration_since(Instant::now())
                .min(DISCOVERY_POLL),
        );
    }
}

fn remaining(until: Instant) -> io::Result<Duration> {
    let wait = until.saturating_duration_since(Instant::now());
    if wait.is_zero() {
        return Err(unconfirmed());
    }
    Ok(wait)
}

fn read_endpoint(directory: &Path) -> io::Result<Endpoint> {
    let file = open_endpoint(directory, OpenOptions::new().read(true))?;
    Endpoint::read(&file, false)
}

fn connect(directory: &Path, until: Instant) -> io::Result<(TcpStream, Endpoint)> {
    let endpoint = read_endpoint(directory)?;
    let stream = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port)),
        remaining(until)?.min(DISCOVERY_POLL),
    )?;
    Ok((stream, endpoint))
}

fn unconfirmed() -> io::Error {
    io::Error::new(
        ErrorKind::TimedOut,
        "the running launcher did not confirm reopening",
    )
}

fn read_tag(stream: &mut TcpStream, until: Instant) -> io::Result<Tag> {
    let mut tag = [0; size_of::<Tag>()];
    let mut received = 0;
    while received < tag.len() {
        stream.set_read_timeout(Some(remaining(until)?))?;
        match stream.read(&mut tag[received..]) {
            Ok(0) => return Err(unconfirmed()),
            Ok(bytes) => received += bytes,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    remaining(until)?;
    Ok(tag)
}

fn prove_primary(
    stream: &mut TcpStream,
    key: &hmac::Key,
    challenge: &Nonce,
    until: Instant,
) -> io::Result<()> {
    stream.set_write_timeout(Some(remaining(until)?))?;
    stream.write_all(challenge)?;
    let proof = read_tag(stream, until)?;
    verify(
        key,
        Purpose::ServerProof,
        challenge,
        &[0; size_of::<Request>()],
        &proof,
    )
}

fn request_frame(id: Nonce, deadline_ms: u64) -> Request {
    let mut request = [0; size_of::<Request>()];
    request[..16].copy_from_slice(&id);
    request[16..].copy_from_slice(&deadline_ms.to_be_bytes());
    request
}

fn signed_request(
    key: &hmac::Key,
    challenge: &Nonce,
    request: &Request,
) -> [u8; SIGNED_REQUEST_SIZE] {
    let mut frame = [0; SIGNED_REQUEST_SIZE];
    frame[..size_of::<Request>()].copy_from_slice(request);
    frame[size_of::<Request>()..].copy_from_slice(&sign(key, Purpose::Request, challenge, request));
    frame
}

fn dispatch(
    mut stream: TcpStream,
    key: &hmac::Key,
    challenge: &Nonce,
    id: Nonce,
    deadline_ms: u64,
    until: Instant,
) -> io::Result<()> {
    let request = request_frame(id, deadline_ms);
    stream.set_write_timeout(Some(remaining(until)?))?;
    stream.write_all(&signed_request(key, challenge, &request))?;
    verify(
        key,
        Purpose::Receipt,
        challenge,
        &request,
        &read_tag(&mut stream, until)?,
    )
}

struct Frame<const N: usize> {
    bytes: [u8; N],
    offset: usize,
}

impl<const N: usize> Default for Frame<N> {
    fn default() -> Self {
        Self {
            bytes: [0; N],
            offset: 0,
        }
    }
}

impl<const N: usize> Frame<N> {
    fn read(&mut self, stream: &mut TcpStream) -> io::Result<bool> {
        if self.offset < N {
            match stream.read(&mut self.bytes[self.offset..]) {
                Ok(0) => return Err(unconfirmed()),
                Ok(count) => self.offset += count,
                Err(error) if retry_io(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(self.offset == N)
    }
}

fn retry_io(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

struct Connection {
    stream: TcpStream,
    expires: Instant,
    challenge: Frame<{ size_of::<Nonce>() }>,
    proof_sent: usize,
    request: Frame<SIGNED_REQUEST_SIZE>,
    id: Option<Nonce>,
    sent: usize,
    ack_attempts: u8,
}

impl Connection {
    fn receive(
        &mut self,
        key: &hmac::Key,
        clock: &mut impl FnMut() -> (Instant, u64),
    ) -> io::Result<()> {
        if self.id.is_some() || !self.challenge.read(&mut self.stream)? {
            return Ok(());
        }
        let challenge = &self.challenge.bytes;
        if self.proof_sent < size_of::<Tag>() {
            let proof = sign(
                key,
                Purpose::ServerProof,
                challenge,
                &[0; size_of::<Request>()],
            );
            match self.stream.write(&proof[self.proof_sent..]) {
                Ok(bytes) => self.proof_sent += bytes,
                Err(error) if retry_io(&error) => return Ok(()),
                Err(error) => return Err(error),
            }
            if self.proof_sent < proof.len() {
                return Ok(());
            }
        }
        if !self.request.read(&mut self.stream)? {
            return Ok(());
        }
        let (now, wall_ms) = clock();
        let (request, tag) = self.request.bytes.split_at(size_of::<Request>());
        verify(
            key,
            Purpose::Request,
            challenge,
            request.try_into().unwrap(),
            tag.try_into().unwrap(),
        )?;
        let deadline_ms = u64::from_be_bytes(request[16..].try_into().unwrap());
        let remaining = deadline_ms.saturating_sub(wall_ms);
        if now >= self.expires || remaining == 0 || remaining > WAIT_MS {
            return Err(unconfirmed());
        }
        self.expires = self.expires.min(now + Duration::from_millis(remaining));
        self.id = Some(request[..16].try_into().unwrap());
        Ok(())
    }
}

pub(super) struct Listener {
    pub(super) server: Option<Server>,
    attempts_left: u8,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            server: None,
            attempts_left: MAX_SETUP_ATTEMPTS,
        }
    }
}

impl Listener {
    pub(super) fn ensure(&mut self, directory: &Path) {
        if self.server.is_some() || self.attempts_left == 0 {
            return;
        }
        self.attempts_left -= 1;
        match Server::bind(directory) {
            Ok(server) => self.server = Some(server),
            Err(error) if self.attempts_left == 0 => {
                eprintln!("hedgerow: could not set up reopen requests: {error}");
            }
            Err(_) => {}
        }
    }
}

/// A capped number of live connections and a short-lived set of served IDs. The
/// rendezvous file and the profile are never read when servicing a connection.
pub(super) struct Server {
    listener: TcpListener,
    key: hmac::Key,
    connections: Vec<Connection>,
    served: BTreeMap<Nonce, Instant>,
}

impl Server {
    fn bind(directory: &Path) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let token = random_nonce()?;
        publish(
            directory,
            &Endpoint {
                port: listener.local_addr()?.port(),
                token,
            },
        )?;
        Ok(Self {
            listener,
            key: hmac::Key::new(hmac::HMAC_SHA256, &token),
            connections: Vec::new(),
            served: BTreeMap::new(),
        })
    }

    pub(super) fn poll(&mut self) -> bool {
        self.poll_at(Instant::now(), || (Instant::now(), epoch_ms()))
    }

    fn poll_at(&mut self, now: Instant, mut clock: impl FnMut() -> (Instant, u64)) -> bool {
        self.served.retain(|_, until| *until > now);
        self.connections
            .retain(|connection| connection.expires > now);
        for _ in self.connections.len()..MAX_CONNECTIONS {
            let Ok((stream, peer)) = self.listener.accept() else {
                break;
            };
            if peer.ip().is_loopback() && stream.set_nonblocking(true).is_ok() {
                self.connections.push(Connection {
                    stream,
                    expires: now + WAIT,
                    challenge: Frame::default(),
                    proof_sent: 0,
                    request: Frame::default(),
                    id: None,
                    sent: 0,
                    ack_attempts: 0,
                });
            }
        }
        self.connections
            .retain_mut(|connection| connection.receive(&self.key, &mut clock).is_ok());
        self.served.len() < MAX_SERVED
            && self.connections.iter().any(|connection| {
                connection
                    .id
                    .is_some_and(|id| !self.served.contains_key(&id))
            })
    }

    pub(super) fn mark_shown(&mut self) {
        let deadline = Instant::now() + RETAIN;
        for connection in &self.connections {
            if self.served.len() == MAX_SERVED {
                break;
            }
            if let Some(id) = connection.id {
                self.served.entry(id).or_insert(deadline);
            }
        }
    }

    pub(super) fn acknowledge(&mut self, mut before_write: impl FnMut() -> io::Result<()>) {
        self.connections.retain_mut(|connection| {
            if !connection
                .id
                .is_some_and(|id| self.served.contains_key(&id))
            {
                return true;
            }
            let receipt = sign(
                &self.key,
                Purpose::Receipt,
                &connection.challenge.bytes,
                connection.request.bytes[..size_of::<Request>()]
                    .try_into()
                    .unwrap(),
            );
            connection.ack_attempts += 1;
            match before_write().and_then(|()| connection.stream.write(&receipt[connection.sent..]))
            {
                Ok(bytes) => connection.sent += bytes,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock
                            | ErrorKind::Interrupted
                            | ErrorKind::PermissionDenied
                    ) => {}
                Err(_) => return false,
            }
            connection.sent < receipt.len() && connection.ack_attempts < MAX_ACK_ATTEMPTS
        });
    }
}

#[cfg(test)]
pub(crate) struct Client {
    stream: TcpStream,
    key: hmac::Key,
    challenge: Nonce,
    request: Request,
}

#[cfg(test)]
impl Client {
    fn send(directory: &Path, id: Nonce, deadline_ms: u64) -> Self {
        let mut client = Self::open(directory, id, deadline_ms);
        // Pipeline both frames in server fixtures so a test can drive the primary poll itself.
        let wire = client.wire();
        client.stream.write_all(&wire).unwrap();
        client
    }

    fn open(directory: &Path, id: Nonce, deadline_ms: u64) -> Self {
        let until = Instant::now() + WAIT;
        let (stream, endpoint) = connect(directory, until).unwrap();
        stream.set_nodelay(true).unwrap();
        stream
            .set_write_timeout(Some(remaining(until).unwrap()))
            .unwrap();
        Self {
            stream,
            key: hmac::Key::new(hmac::HMAC_SHA256, &endpoint.token),
            challenge: random_nonce().unwrap(),
            request: request_frame(id, deadline_ms),
        }
    }

    fn wire(&self) -> [u8; size_of::<Nonce>() + SIGNED_REQUEST_SIZE] {
        let mut wire = [0; size_of::<Nonce>() + SIGNED_REQUEST_SIZE];
        wire[..size_of::<Nonce>()].copy_from_slice(&self.challenge);
        wire[size_of::<Nonce>()..].copy_from_slice(&signed_request(
            &self.key,
            &self.challenge,
            &self.request,
        ));
        wire
    }

    pub(crate) fn pending(&self) -> bool {
        self.stream.set_nonblocking(true).unwrap();
        let pending = match self.stream.peek(&mut [0; size_of::<Tag>() + 1]) {
            Ok(bytes) => (1..=size_of::<Tag>()).contains(&bytes),
            Err(error) => error.kind() == ErrorKind::WouldBlock,
        };
        self.stream.set_nonblocking(false).unwrap();
        pending
    }

    pub(crate) fn confirmed(mut self) -> bool {
        let until = Instant::now() + Duration::from_millis(100);
        let result = (|| {
            let proof = read_tag(&mut self.stream, until)?;
            verify(
                &self.key,
                Purpose::ServerProof,
                &self.challenge,
                &[0; size_of::<Request>()],
                &proof,
            )?;
            let receipt = read_tag(&mut self.stream, until)?;
            verify(
                &self.key,
                Purpose::Receipt,
                &self.challenge,
                &self.request,
                &receipt,
            )
        })();
        result.is_ok()
    }
}

#[cfg(test)]
pub(super) fn test_client(directory: &Path) -> Client {
    Client::send(directory, random_nonce().unwrap(), epoch_ms() + WAIT_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A successful write only queues bytes in the sender. Keep driving the real receive path
    /// until the observed condition holds, without using the wall clock to stand in for delivery.
    fn poll_until(mut observed: impl FnMut() -> bool) {
        let until = Instant::now() + WAIT;
        while !observed() {
            assert!(
                Instant::now() < until,
                "reopen test condition was not observed"
            );
            std::thread::yield_now();
        }
    }

    fn poll_until_frame(server: &mut Server, start: Instant, complete: Instant, wall: u64) -> bool {
        let mut ready = false;
        poll_until(|| {
            let mut sampled = false;
            ready = server.poll_at(start, || {
                sampled = true;
                (complete, wall)
            });
            if !sampled {
                assert!(!ready, "request became ready before its clock was sampled");
            }
            sampled
        });
        ready
    }

    #[test]
    fn the_secondary_entry_point_returns_only_after_a_positive_receipt() {
        let profile = tempfile::tempdir().unwrap();
        let mut server = Server::bind(profile.path()).unwrap();
        let path = profile.path().to_owned();
        let client = std::thread::spawn(move || request_reopen(&path));
        let until = Instant::now() + WAIT;
        while !server.poll() {
            assert!(
                Instant::now() < until,
                "the request did not reach the primary"
            );
            std::thread::yield_now();
        }
        assert!(!client.is_finished());
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        client.join().unwrap().unwrap();
        assert!(!server.poll());
    }

    #[test]
    fn a_moved_or_replaced_profile_is_not_a_receipt_before_the_primary_reads() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let mut server = Server::bind(&profile).unwrap();
        let moved = temp.path().join("moved-profile");
        fs::rename(&profile, &moved).unwrap();
        assert!(connect(&profile, Instant::now() + DISCOVERY_POLL).is_err());
        assert!(!server.poll());
        fs::create_dir(&profile).unwrap();
        fs::create_dir(profile.join(ENDPOINT)).unwrap();
        assert!(connect(&profile, Instant::now() + DISCOVERY_POLL).is_err());
        assert!(!server.poll());
        assert!(profile.join(ENDPOINT).is_dir());
        assert!(moved.join(ENDPOINT).is_file());
    }

    #[test]
    fn a_connected_sender_needs_a_receipt_even_if_the_discovery_path_disappears() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let mut server = Server::bind(&profile).unwrap();
        let sender = test_client(&profile);
        let moved = temp.path().join("moved-profile");
        fs::rename(&profile, &moved).unwrap();
        assert!(server.served.is_empty());
        assert!(sender.pending());
        assert!(connect(&profile, Instant::now() + DISCOVERY_POLL).is_err());

        poll_until(|| server.poll());
        assert!(sender.pending());
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        assert!(sender.confirmed());
        assert!(moved.join(ENDPOINT).is_file());
    }

    #[test]
    fn disappearing_storage_does_not_reactivate_an_already_served_id() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let mut server = Server::bind(&profile).unwrap();
        let id = random_nonce().unwrap();
        let first = Client::send(&profile, id, epoch_ms() + WAIT_MS);
        poll_until(|| server.poll());
        server.mark_shown();
        server.acknowledge(|| {
            Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "simulated acknowledgement failure",
            ))
        });
        assert!(first.pending());

        let moved = temp.path().join("moved-profile");
        fs::rename(&profile, &moved).unwrap();
        assert!(!server.poll());
        fs::rename(&moved, &profile).unwrap();

        let replay = Client::send(&profile, id, epoch_ms() + WAIT_MS);
        poll_until(|| {
            assert!(!server.poll(), "the served request must never reopen again");
            server
                .connections
                .iter()
                .filter(|conn| conn.id == Some(id))
                .count()
                == 2
        });
        server.acknowledge(|| Ok(()));
        assert!(first.confirmed());
        assert!(replay.confirmed());
        let fresh = test_client(&profile);
        poll_until(|| server.poll());
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        assert!(fresh.confirmed());
    }

    #[test]
    fn sender_timeout_and_receiver_acknowledgement_preserve_replaced_objects() {
        for replace_profile in [false, true] {
            for reply in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let profile = temp.path().join("profile");
                fs::create_dir(&profile).unwrap();
                let mut server = Server::bind(&profile).unwrap();
                let client = test_client(&profile);
                poll_until(|| server.poll());
                server.mark_shown();
                server.acknowledge(|| {
                    Err(io::Error::new(
                        ErrorKind::PermissionDenied,
                        "simulated acknowledgement failure",
                    ))
                });

                let original = if replace_profile {
                    profile.clone()
                } else {
                    profile.join(ENDPOINT)
                };
                let moved = temp.path().join("original");
                fs::rename(&original, &moved).unwrap();
                fs::create_dir(&original).unwrap();
                let replacement = profile.join(ENDPOINT);
                if replace_profile {
                    fs::create_dir(&replacement).unwrap();
                }
                assert!(Server::bind(&profile).is_err());
                assert!(!server.poll());
                if reply {
                    server.acknowledge(|| Ok(()));
                    assert!(client.confirmed());
                } else {
                    assert!(!client.confirmed());
                }
                assert!(replacement.is_dir());
                assert!(if replace_profile {
                    moved.join(ENDPOINT).is_file()
                } else {
                    moved.is_file()
                });
            }
        }
    }

    #[test]
    fn a_stale_listener_record_is_reused_without_overwriting_a_foreign_file() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join(ENDPOINT);
        let old = Server::bind(profile.path()).unwrap();
        let old_endpoint = read_endpoint(profile.path()).unwrap();
        drop(old);
        assert!(connect(profile.path(), Instant::now() + DISCOVERY_POLL).is_err());
        let mut old_format = old_endpoint.encode();
        old_format[..FORMAT.len()].copy_from_slice(PREVIOUS_FORMAT);
        fs::write(&path, old_format).unwrap();
        assert!(read_endpoint(profile.path()).is_err());
        let fresh = Server::bind(profile.path()).unwrap();
        let new_endpoint = read_endpoint(profile.path()).unwrap();
        assert_ne!(old_endpoint.token, new_endpoint.token);
        drop(fresh);

        fs::write(&path, b"keep foreign content").unwrap();
        assert!(Server::bind(profile.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep foreign content");
    }

    #[test]
    fn stale_listeners_receive_only_a_probe_and_discovery_recovers_before_dispatch() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path();
        let stale = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        publish(
            path,
            &Endpoint {
                port: stale.local_addr().unwrap().port(),
                token: [1; 16],
            },
        )
        .unwrap();
        std::thread::scope(|scope| {
            let client = scope.spawn(|| request_reopen(path));
            let mut stale_stream = accept_until(&stale);
            let mut probe = [0; size_of::<Nonce>()];
            stale_stream.read_exact(&mut probe).unwrap();
            let mut primary = Server::bind(path).unwrap();
            // Even a peer deliberately echoing everything it has received cannot prove identity.
            stale_stream.write_all(&probe).unwrap();
            stale_stream.write_all(&probe).unwrap();
            assert_eq!(stale_stream.read(&mut [0]).unwrap(), 0);
            let until = Instant::now() + WAIT;
            while !primary.poll() {
                assert!(Instant::now() < until);
                std::thread::yield_now();
            }
            assert!(!client.is_finished());
            primary.mark_shown();
            primary.acknowledge(|| Ok(()));
            client.join().unwrap().unwrap();
            assert_eq!(primary.served.len(), 1);
            assert!(!primary.poll());
        });
    }

    fn accept_until(listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let until = Instant::now() + WAIT;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    return stream;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until);
                    std::thread::yield_now();
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        }
    }

    #[test]
    fn an_id_only_receipt_does_not_confirm_or_replay_after_dispatch() {
        for echo_id in [false, true] {
            let profile = tempfile::tempdir().unwrap();
            let path = profile.path();
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let endpoint = Endpoint {
                port: listener.local_addr().unwrap().port(),
                token: [1; 16],
            };
            publish(path, &endpoint).unwrap();
            std::thread::scope(|scope| {
                let client = scope.spawn(|| request_reopen(path));
                let mut stream = accept_until(&listener);
                let mut challenge = [0; size_of::<Nonce>()];
                stream.read_exact(&mut challenge).unwrap();
                let key = hmac::Key::new(hmac::HMAC_SHA256, &endpoint.token);
                let proof = sign(
                    &key,
                    Purpose::ServerProof,
                    &challenge,
                    &[0; size_of::<Request>()],
                );
                stream.write_all(&proof).unwrap();

                let mut request = [0; size_of::<Request>()];
                let mut tag = [0; size_of::<Tag>()];
                stream.read_exact(&mut request).unwrap();
                stream.read_exact(&mut tag).unwrap();
                verify(&key, Purpose::Request, &challenge, &request, &tag).unwrap();
                if echo_id {
                    stream.write_all(&request[..16]).unwrap();
                }
                drop(stream);
                assert!(client.join().unwrap().is_err());
                assert!(listener
                    .accept()
                    .is_err_and(|error| error.kind() == ErrorKind::WouldBlock));
            });
        }
    }

    #[test]
    fn the_completed_frame_uses_fresh_time_and_keeps_the_monotonic_limit() {
        let profile = tempfile::tempdir().unwrap();
        let mut server = Server::bind(profile.path()).unwrap();
        let poll_start = Instant::now();
        let wall_before = 100_000;
        let next_ms = Duration::from_millis(1);
        let complete = poll_start + next_ms;
        let wall_complete = wall_before + 1;
        for (deadline, accepted) in [
            (wall_complete + WAIT_MS, true),
            (wall_complete + 1, true),
            (wall_complete, false),
            (wall_complete - 1, false),
            (wall_complete + WAIT_MS + 1, false),
        ] {
            let mut client = Client::open(profile.path(), random_nonce().unwrap(), deadline);
            let wire = client.wire();
            // Force a partial authenticated request and prove it cannot sample the clock or
            // trigger a show. Complete it only after the receive offset is observable.
            let split = size_of::<Nonce>() + 1;
            client.stream.write_all(&wire[..split]).unwrap();
            poll_until(|| {
                assert!(!server.poll_at(poll_start, || panic!("incomplete request")));
                server
                    .connections
                    .last()
                    .is_some_and(|conn| conn.request.offset == 1)
            });
            client.stream.write_all(&wire[split..]).unwrap();
            assert_eq!(
                poll_until_frame(&mut server, poll_start, complete, wall_complete),
                accepted
            );
            if accepted {
                let connection = server.connections.last().unwrap();
                assert_eq!(
                    connection.expires,
                    (poll_start + WAIT)
                        .min(complete + Duration::from_millis(deadline - wall_complete))
                );
                server.mark_shown();
                server.acknowledge(|| Ok(()));
            }
            assert_eq!(client.confirmed(), accepted);
        }
        let client = Client::send(
            profile.path(),
            random_nonce().unwrap(),
            wall_complete + WAIT_MS,
        );
        assert!(!poll_until_frame(
            &mut server,
            poll_start,
            poll_start + WAIT,
            wall_complete,
        ));
        assert!(!client.confirmed());
    }

    #[test]
    fn listener_retries_setup_without_replacing_foreign_files_or_a_live_listener() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path();
        let descriptor = path.join(ENDPOINT);
        fs::write(&descriptor, b"foreign file").unwrap();
        let mut listener = Listener::default();
        listener.ensure(path);
        assert!(listener.server.is_none());
        assert_eq!(fs::read(&descriptor).unwrap(), b"foreign file");
        let moved = path.join("foreign-descriptor");
        fs::rename(&descriptor, &moved).unwrap();
        listener.ensure(path);
        assert!(listener.server.is_some());
        let first = read_endpoint(path).unwrap();
        for _ in 0..MAX_SETUP_ATTEMPTS {
            listener.ensure(path);
            let current = read_endpoint(path).unwrap();
            assert!(first == current);
            assert_eq!(
                listener
                    .server
                    .as_ref()
                    .unwrap()
                    .listener
                    .local_addr()
                    .unwrap()
                    .port(),
                first.port
            );
        }
        assert_eq!(fs::read(moved).unwrap(), b"foreign file");

        let missing = path.join("missing");
        let mut exhausted = Listener::default();
        for _ in 0..MAX_SETUP_ATTEMPTS {
            exhausted.ensure(&missing);
        }
        fs::create_dir(&missing).unwrap();
        exhausted.ensure(&missing);
        assert!(exhausted.server.is_none());
        assert!(!missing.join(ENDPOINT).exists());
    }

    #[test]
    fn isolated_secondary_process_waits_for_the_primary_receipt() {
        const PROFILE_ENV: &str = "HEDGEROW_TEST_REOPEN_PROFILE";
        if let Some(path) = std::env::var_os(PROFILE_ENV) {
            request_reopen(Path::new(&path)).unwrap();
            return;
        }
        struct TestChild(std::process::Child);
        impl Drop for TestChild {
            fn drop(&mut self) {
                if matches!(self.0.try_wait(), Ok(Some(_))) {
                    return;
                }
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let profile = tempfile::tempdir().unwrap();
        let mut primary = Server::bind(profile.path()).unwrap();
        let mut child = TestChild(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(
                        module_path!(),
                        "::isolated_secondary_process_waits_for_the_primary_receipt"
                    )
                    .split_once("::")
                    .unwrap()
                    .1,
                ])
                .env(PROFILE_ENV, profile.path())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + WAIT + WAIT;
        while !primary.poll() {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "secondary exited before dispatch"
            );
            assert!(Instant::now() < until, "secondary did not dispatch");
            std::thread::yield_now();
        }
        assert!(child.0.try_wait().unwrap().is_none());
        primary.mark_shown();
        primary.acknowledge(|| Ok(()));
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < until, "secondary did not confirm");
            std::thread::yield_now();
        }
        assert!(!primary.poll());
    }

    #[test]
    fn recent_receipts_have_a_hard_cap_and_expire_before_accepting_more() {
        let profile = tempfile::tempdir().unwrap();
        let mut server = Server::bind(profile.path()).unwrap();
        for _ in 0..MAX_SERVED / MAX_CONNECTIONS {
            let clients: Vec<_> = (0..MAX_CONNECTIONS)
                .map(|_| test_client(profile.path()))
                .collect();
            poll_until(|| {
                let ready = server.poll();
                let count = server
                    .connections
                    .iter()
                    .filter(|conn| conn.id.is_some())
                    .count();
                ready && count == clients.len()
            });
            server.mark_shown();
            server.acknowledge(|| Ok(()));
            assert!(clients.into_iter().all(Client::confirmed));
        }
        assert_eq!(server.served.len(), MAX_SERVED);
        let stalled = test_client(profile.path());
        poll_until(|| {
            assert!(
                !server.poll(),
                "a full receipt cache cannot admit a new show"
            );
            server.connections.iter().any(|conn| conn.id.is_some())
        });
        assert!(stalled.pending());
        let later = Instant::now() + RETAIN;
        assert!(!server.poll_at(later, || (later, epoch_ms())));
        assert!(server.served.is_empty());
        assert!(server.connections.is_empty());
        assert!(!stalled.confirmed());

        let fresh = test_client(profile.path());
        poll_until(|| server.poll());
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        assert!(fresh.confirmed());
    }

    #[test]
    fn old_requests_and_incomplete_connections_do_not_consume_unbounded_resources() {
        let profile = tempfile::tempdir().unwrap();
        let mut server = Server::bind(profile.path()).unwrap();
        let old_inbox = profile.path().join("reopen-requests");
        fs::create_dir(&old_inbox).unwrap();
        for index in 0..128 {
            fs::create_dir(old_inbox.join(format!("request-{index:012}"))).unwrap();
        }
        let start = Instant::now();
        let wall = epoch_ms();
        let expired = Client::send(profile.path(), [1; 16], wall - 1);
        assert!(!poll_until_frame(&mut server, start, start, wall));
        assert!(!expired.confirmed());
        assert!(server.connections.is_empty());

        let incomplete: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| connect(profile.path(), Instant::now() + WAIT).unwrap().0)
            .collect();
        poll_until(|| {
            assert!(!server.poll_at(start, || panic!("incomplete request")));
            server.connections.len() == MAX_CONNECTIONS
        });
        let fresh = test_client(profile.path());
        let later = start + WAIT;
        assert!(poll_until_frame(&mut server, later, later, epoch_ms()));
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        assert!(fresh.confirmed());
        assert!(server.connections.is_empty());
        assert_eq!(server.served.len(), 1);
        assert!(!server.poll_at(Instant::now() + RETAIN, || (Instant::now(), epoch_ms())));
        assert!(server.served.is_empty());
        assert_eq!(fs::read_dir(old_inbox).unwrap().count(), 128);
        drop(incomplete);
    }
}
