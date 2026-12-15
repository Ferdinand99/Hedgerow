//! One loopback message per secondary launch. Only the primary can acknowledge a show.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::mem::size_of;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ENDPOINT: &str = "reopen-endpoint";
const FORMAT: &[u8; 8] = b"HDG-ROP1";
const WAIT: Duration = Duration::from_secs(2);
const RETAIN: Duration = Duration::from_secs(5);
const DISCOVERY_POLL: Duration = Duration::from_millis(40);
const MAX_CONNECTIONS: usize = 16;
const WAIT_MS: u64 = WAIT.as_millis() as u64;
const MAX_SERVED: usize = 64;
const MAX_ACK_ATTEMPTS: u8 = 3;
type Nonce = [u8; 16];
const ENDPOINT_SIZE: usize = FORMAT.len() + 2 + size_of::<Nonce>();
const REQUEST_SIZE: usize = 2 * size_of::<Nonce>() + size_of::<u64>();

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

    fn read(file: &File) -> io::Result<Self> {
        let mut wire = [0; ENDPOINT_SIZE];
        let mut file = file;
        file.read_exact(&mut wire)?;
        if &wire[..8] != FORMAT || file.read(&mut [0])? != 0 {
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
    Endpoint::read(&file)?;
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
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(unconfirmed());
        }
        match connect(directory, remaining.min(DISCOVERY_POLL)) {
            Ok((stream, endpoint)) => {
                // After sending, never reconnect or replay against another instance.
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(unconfirmed());
                }
                let client =
                    Client::send(stream, &endpoint, random_nonce()?, deadline_ms, remaining)?;
                return client.confirm(until);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound
                        | ErrorKind::ConnectionRefused
                        | ErrorKind::UnexpectedEof
                        | ErrorKind::TimedOut
                ) =>
            {
                std::thread::sleep(
                    until
                        .saturating_duration_since(Instant::now())
                        .min(DISCOVERY_POLL),
                );
            }
            Err(error) => return Err(error),
        }
    }
}

fn connect(directory: &Path, wait: Duration) -> io::Result<(TcpStream, Endpoint)> {
    let file = open_endpoint(directory, OpenOptions::new().read(true))?;
    let endpoint = Endpoint::read(&file)?;
    let stream = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port)),
        wait,
    )?;
    Ok((stream, endpoint))
}

fn unconfirmed() -> io::Error {
    io::Error::new(
        ErrorKind::TimedOut,
        "the running launcher did not confirm reopening",
    )
}

pub(crate) struct Client {
    stream: TcpStream,
    id: Nonce,
}

impl Client {
    fn send(
        mut stream: TcpStream,
        endpoint: &Endpoint,
        id: Nonce,
        deadline_ms: u64,
        wait: Duration,
    ) -> io::Result<Self> {
        let mut wire = [0; REQUEST_SIZE];
        wire[..16].copy_from_slice(&endpoint.token);
        wire[16..32].copy_from_slice(&id);
        wire[32..].copy_from_slice(&deadline_ms.to_be_bytes());
        stream.set_write_timeout(Some(wait))?;
        stream.write_all(&wire)?;
        Ok(Self { stream, id })
    }

    fn confirm(mut self, until: Instant) -> io::Result<()> {
        let mut ack = [0; size_of::<Nonce>()];
        let mut received = 0;
        while received < ack.len() {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(unconfirmed());
            }
            self.stream.set_read_timeout(Some(remaining))?;
            match self.stream.read(&mut ack[received..]) {
                Ok(0) => return Err(unconfirmed()),
                Ok(bytes) => received += bytes,
                Err(error)
                    if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) =>
                {
                    return Err(unconfirmed())
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if ack != self.id {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "wrong reopen acknowledgement",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending(&self) -> bool {
        self.stream.set_nonblocking(true).unwrap();
        let pending = self
            .stream
            .peek(&mut [0])
            .is_err_and(|error| error.kind() == ErrorKind::WouldBlock);
        self.stream.set_nonblocking(false).unwrap();
        pending
    }

    #[cfg(test)]
    pub(crate) fn confirmed(self) -> bool {
        self.confirm(Instant::now() + Duration::from_millis(20))
            .is_ok()
    }
}

struct Connection {
    stream: TcpStream,
    expires: Instant,
    wire: [u8; REQUEST_SIZE],
    received: usize,
    id: Option<Nonce>,
    sent: usize,
    ack_attempts: u8,
}

impl Connection {
    fn read(&mut self, now: Instant, wall_ms: u64, token: Nonce) -> bool {
        if self.expires <= now {
            return false;
        }
        if self.id.is_some() {
            return true;
        }
        match self.stream.read(&mut self.wire[self.received..]) {
            Ok(0) => return false,
            Ok(bytes) => self.received += bytes,
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                return true
            }
            Err(_) => return false,
        }
        if self.received != self.wire.len() {
            return true;
        }
        let deadline_ms = u64::from_be_bytes(self.wire[32..].try_into().unwrap());
        let Some(remaining) = deadline_ms.checked_sub(wall_ms) else {
            return false;
        };
        if self.wire[..16] != token || remaining == 0 || remaining > WAIT_MS {
            return false;
        }
        self.expires = self.expires.min(now + Duration::from_millis(remaining));
        self.id = Some(self.wire[16..32].try_into().unwrap());
        true
    }
}

/// A capped number of live connections and a short-lived set of served IDs. The
/// rendezvous file and the profile are never read when servicing a connection.
pub(super) struct Server {
    listener: TcpListener,
    token: Nonce,
    connections: Vec<Connection>,
    served: BTreeMap<Nonce, Instant>,
}

impl Server {
    pub(super) fn bind(directory: &Path) -> io::Result<Self> {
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
            token,
            connections: Vec::new(),
            served: BTreeMap::new(),
        })
    }

    pub(super) fn poll(&mut self) -> bool {
        self.poll_at(Instant::now(), epoch_ms())
    }

    fn poll_at(&mut self, now: Instant, wall_ms: u64) -> bool {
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
                    wire: [0; REQUEST_SIZE],
                    received: 0,
                    id: None,
                    sent: 0,
                    ack_attempts: 0,
                });
            }
        }
        self.connections
            .retain_mut(|connection| connection.read(now, wall_ms, self.token));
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
            let Some(id) = connection.id.filter(|id| self.served.contains_key(id)) else {
                return true;
            };
            connection.ack_attempts += 1;
            match before_write().and_then(|()| connection.stream.write(&id[connection.sent..])) {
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
            connection.sent < id.len() && connection.ack_attempts < MAX_ACK_ATTEMPTS
        });
    }
}

#[cfg(test)]
pub(super) fn test_client(directory: &Path) -> Client {
    let (stream, endpoint) = connect(directory, WAIT).unwrap();
    Client::send(
        stream,
        &endpoint,
        random_nonce().unwrap(),
        epoch_ms() + WAIT_MS,
        WAIT,
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(connect(&profile, DISCOVERY_POLL).is_err());
        assert!(!server.poll());
        fs::create_dir(&profile).unwrap();
        fs::create_dir(profile.join(ENDPOINT)).unwrap();
        assert!(connect(&profile, DISCOVERY_POLL).is_err());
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
        assert!(connect(&profile, DISCOVERY_POLL).is_err());

        assert!(server.poll());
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
        let (stream, endpoint) = connect(&profile, WAIT).unwrap();
        let first = Client::send(stream, &endpoint, id, epoch_ms() + WAIT_MS, WAIT).unwrap();
        assert!(server.poll());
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

        let (stream, endpoint) = connect(&profile, WAIT).unwrap();
        let replay = Client::send(stream, &endpoint, id, epoch_ms() + WAIT_MS, WAIT).unwrap();
        assert!(!server.poll());
        server.acknowledge(|| Ok(()));
        assert!(first.confirmed());
        assert!(replay.confirmed());
        let fresh = test_client(&profile);
        assert!(server.poll());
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
                assert!(server.poll());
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
        let old_endpoint = Endpoint::read(&File::open(&path).unwrap()).unwrap();
        drop(old);
        assert!(connect(profile.path(), DISCOVERY_POLL).is_err());
        let fresh = Server::bind(profile.path()).unwrap();
        let new_endpoint = Endpoint::read(&File::open(&path).unwrap()).unwrap();
        assert_ne!(old_endpoint.token, new_endpoint.token);
        drop(fresh);

        fs::write(&path, b"keep foreign content").unwrap();
        assert!(Server::bind(profile.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep foreign content");
    }

    #[test]
    fn an_eof_or_mismatched_receipt_cannot_confirm_the_request() {
        for wrong_receipt in [false, true] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let endpoint = Endpoint {
                port: listener.local_addr().unwrap().port(),
                token: [1; 16],
            };
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let client =
                Client::send(stream, &endpoint, [2; 16], epoch_ms() + WAIT_MS, WAIT).unwrap();
            let (mut accepted, _) = listener.accept().unwrap();
            let mut request = [0; REQUEST_SIZE];
            accepted.read_exact(&mut request).unwrap();
            if wrong_receipt {
                accepted.write_all(&[3; 16]).unwrap();
            }
            drop(accepted);
            assert!(!client.confirmed());
        }
    }

    #[test]
    fn recent_receipts_have_a_hard_cap_and_expire_before_accepting_more() {
        let profile = tempfile::tempdir().unwrap();
        let mut server = Server::bind(profile.path()).unwrap();
        for _ in 0..MAX_SERVED / MAX_CONNECTIONS {
            let clients: Vec<_> = (0..MAX_CONNECTIONS)
                .map(|_| test_client(profile.path()))
                .collect();
            assert!(server.poll());
            server.mark_shown();
            server.acknowledge(|| Ok(()));
            assert!(clients.into_iter().all(Client::confirmed));
        }
        assert_eq!(server.served.len(), MAX_SERVED);
        let stalled = test_client(profile.path());
        assert!(!server.poll());
        assert!(stalled.pending());
        let later = Instant::now() + RETAIN;
        assert!(!server.poll_at(later, epoch_ms()));
        assert!(server.served.is_empty());
        assert!(!stalled.confirmed());

        let fresh = test_client(profile.path());
        assert!(server.poll());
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
        let (stream, endpoint) = connect(profile.path(), WAIT).unwrap();
        let expired = Client::send(stream, &endpoint, [1; 16], wall - 1, WAIT).unwrap();
        assert!(!server.poll_at(start, wall));
        assert!(!expired.confirmed());
        assert!(server.connections.is_empty());

        let incomplete: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| connect(profile.path(), WAIT).unwrap().0)
            .collect();
        assert!(!server.poll_at(start, wall));
        assert_eq!(server.connections.len(), MAX_CONNECTIONS);
        let fresh = test_client(profile.path());
        assert!(server.poll_at(start + WAIT, epoch_ms()));
        server.mark_shown();
        server.acknowledge(|| Ok(()));
        assert!(fresh.confirmed());
        assert!(server.connections.is_empty());
        assert_eq!(server.served.len(), 1);
        assert!(!server.poll_at(Instant::now() + RETAIN, epoch_ms()));
        assert!(server.served.is_empty());
        assert_eq!(fs::read_dir(old_inbox).unwrap().count(), 128);
        drop(incomplete);
    }
}
