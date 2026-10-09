//! Genuine loopback TLS transport only. Public disposable rustls test keys are
//! never production trust or provider credentials. No DNS or background thread.
use super::*;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{
    net::Shutdown,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const CA: &[u8] = include_bytes!("fixtures/tls/ca.der");
const CERT: &[u8] = include_bytes!("fixtures/tls/server.der");
const INTERMEDIATE: &[u8] = include_bytes!("fixtures/tls/intermediate.der");
const PUBLIC_TEST_KEY: &[u8] = include_bytes!("fixtures/tls/PUBLIC_TEST_ONLY-server.pkcs8");

pub(crate) struct Server {
    socket: TcpStream,
    connection: rustls::ServerConnection,
    received: Vec<u8>,
    closing: bool,
    closed: bool,
}
pub(super) fn pair(trusted: bool, name: &'static str) -> (Tls, Server) {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = listener.local_addr().unwrap();
    let client = TcpStream::connect(peer).unwrap();
    let local = client.local_addr().unwrap();
    let (server, observed) = listener.accept().unwrap();
    assert_eq!(observed, local);
    assert_eq!(server.local_addr().unwrap(), peer);
    client.set_nonblocking(true).unwrap();
    server.set_nonblocking(true).unwrap();
    client.set_nodelay(true).unwrap();
    server.set_nodelay(true).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    if trusted {
        roots.add(CertificateDer::from(CA)).unwrap();
    }
    let tls = Tls {
        socket: client,
        peer,
        connection: connection(roots, name).unwrap(),
        clean_close: false,
        eof: false,
        fixture_local: Some(local),
    };
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(PUBLIC_TEST_KEY));
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![
            CertificateDer::from(CERT),
            CertificateDer::from(INTERMEDIATE),
        ],
        key,
    )
    .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.send_tls13_tickets = 0;
    let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
    connection.set_buffer_limit(Some(64 * 1024));
    (
        tls,
        Server {
            socket: server,
            connection,
            received: vec![],
            closing: false,
            closed: false,
        },
    )
}
impl Server {
    pub(super) fn step(&mut self) {
        // Both directions fragment actual encrypted records. Every caller loop
        // also has a fixed deadline; there is no blocking accepted socket read.
        match self.connection.read_tls(&mut (&mut self.socket).take(31)) {
            Ok(_) => {
                self.connection.process_new_packets().unwrap();
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("local TLS fixture read: {error}"),
        }
        let mut bytes = [0; 47];
        loop {
            match self.connection.reader().read(&mut bytes) {
                Ok(0) => break,
                Ok(count) => {
                    assert!(self.received.len() + count <= 64 * 1024);
                    self.received.extend_from_slice(&bytes[..count]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("local TLS fixture plaintext: {error}"),
            }
        }
        if self.connection.wants_write() {
            let mut writer = BoundedWriter {
                stream: &mut self.socket,
                remaining: 53,
            };
            match self.connection.write_tls(&mut writer) {
                Ok(count) => assert!(count <= 53),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("local TLS fixture write: {error}"),
            }
        }
        if self.closing && !self.closed && !self.connection.wants_write() {
            self.socket.shutdown(Shutdown::Write).unwrap();
            self.closed = true;
        }
    }
    pub(super) fn received(&self) -> &[u8] {
        &self.received
    }
    pub(super) fn respond(&mut self, bytes: &[u8], clean: bool) {
        assert!(!self.closing && bytes.len() <= 64 * 1024);
        self.connection.writer().write_all(bytes).unwrap();
        if clean {
            self.connection.send_close_notify();
        }
        self.closing = true;
    }
    pub(crate) fn client_closed(&self) -> bool {
        let mut byte = [0];
        match self.socket.peek(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("local TLS fixture peer: {error}"),
        }
    }
}
pub(super) fn handshake(client: &mut Tls, server: &mut Server) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(client.write().unwrap() <= CHUNK);
        server.step();
        client.read().unwrap();
        if client.handshake_complete()
            && !client.connection.wants_write()
            && !server.connection.is_handshaking()
            && !server.connection.wants_write()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "local TLS handshake exceeded its fixed deadline"
        );
        thread::yield_now();
    }
    assert_eq!(
        client.connection.alpn_protocol(),
        Some(b"http/1.1".as_slice())
    );
    assert_eq!(server.connection.server_name(), Some("localhost"));
    assert!(server.received().is_empty());
}
pub(super) fn connected() -> (Tls, Server) {
    let (mut client, mut server) = pair(true, "localhost");
    handshake(&mut client, &mut server);
    (client, server)
}
