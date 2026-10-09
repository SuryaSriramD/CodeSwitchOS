//! Native TLS client for one fixed host and pinned peer. No global crypto
//! provider, ambient certificates/proxies, client auth, resumption or retry.
use super::*;
use std::net::SocketAddr;

pub(super) struct Tls {
    pub(super) socket: TcpStream,
    pub(super) peer: SocketAddr,
    connection: rustls::ClientConnection,
    clean_close: bool,
    // TLS EOF: rustls also returns zero after authenticated close_notify;
    // this does not assert that the underlying TCP peer has physically exited.
    eof: bool,
    #[cfg(test)]
    fixture_local: Option<SocketAddr>,
}
impl Tls {
    pub(super) fn new(socket: TcpStream, peer: SocketAddr) -> Result<Self> {
        socket::verify_peer(&socket, peer)?;
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let connection = connection(roots, protocol::HOST)?;
        Ok(Self {
            socket,
            peer,
            connection,
            clean_close: false,
            eof: false,
            #[cfg(test)]
            fixture_local: None,
        })
    }
    fn verify_peer(&self) -> Result<()> {
        #[cfg(test)]
        if let Some(local) = self.fixture_local {
            // Compiled only for genuine disposable loopback TLS tests. The
            // production constructor always selects the public peer verifier.
            if self.peer.ip() != std::net::Ipv4Addr::LOCALHOST
                || local.ip() != std::net::Ipv4Addr::LOCALHOST
                || self.socket.peer_addr().map_err(persistence)? != self.peer
                || self.socket.local_addr().map_err(persistence)? != local
            {
                return Err(denied("Original local TLS fixture socket changed"));
            }
            return Ok(());
        }
        socket::verify_peer(&self.socket, self.peer)
    }
    #[cfg(test)]
    pub(super) fn fixture_connected() -> (Self, fixtures::Server) {
        fixtures::connected()
    }
    pub(super) fn handshake_complete(&self) -> bool {
        !self.connection.is_handshaking()
    }
    pub(super) fn queue(&mut self, bytes: &[u8]) -> Result<usize> {
        if !self.handshake_complete() || self.clean_close || self.eof {
            return Err(denied("Responses TLS request boundary unavailable"));
        }
        self.connection
            .writer()
            .write(&bytes[..bytes.len().min(CHUNK)])
            .map_err(|_| denied("Responses TLS request buffering failed"))
    }
    /// Exactly one bounded actual socket write; caller holds the original
    /// dispatch gate. Cursor/ciphertext ownership remains in rustls on partial IO.
    pub(super) fn write(&mut self) -> Result<usize> {
        self.verify_peer()?;
        if !self.connection.wants_write() {
            return Ok(0);
        }
        let mut writer = BoundedWriter {
            stream: &mut self.socket,
            remaining: CHUNK,
        };
        match self.connection.write_tls(&mut writer) {
            Ok(count) => Ok(count),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(0),
            Err(_) => Err(denied("Responses upstream TLS write is uncertain")),
        }
    }
    pub(super) fn read(&mut self) -> Result<()> {
        self.verify_peer()?;
        if self.eof {
            return Ok(());
        }
        let count = match self
            .connection
            .read_tls(&mut (&mut self.socket).take(CHUNK as u64))
        {
            Ok(count) => count,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(_) => return Err(denied("Responses upstream TLS read failed")),
        };
        let state = self
            .connection
            .process_new_packets()
            .map_err(|_| denied("Responses TLS authentication or record refused"))?;
        self.clean_close |= state.peer_has_closed();
        if count == 0 {
            self.eof = true;
            if !self.clean_close {
                return Err(denied(
                    "Responses TLS closed without authenticated completion",
                ));
            }
        }
        if self.handshake_complete()
            && self
                .connection
                .alpn_protocol()
                .is_some_and(|v| v != b"http/1.1")
        {
            return Err(denied("Responses alternate HTTP protocol refused"));
        }
        Ok(())
    }
    pub(super) fn plaintext(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let mut bytes = Zeroizing::new(vec![0; CHUNK]);
        match self.connection.reader().read(&mut bytes) {
            Ok(0) => Ok(None),
            Ok(count) => {
                bytes.truncate(count);
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(_) => Err(denied("Responses plaintext completion failed")),
        }
    }
    pub(super) fn complete(&self) -> bool {
        self.clean_close && self.eof && !self.connection.wants_write()
    }
}
fn connection(
    roots: rustls::RootCertStore,
    name: &'static str,
) -> Result<rustls::ClientConnection> {
    let mut config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| denied("Responses TLS configuration unavailable"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    let name = rustls::pki_types::ServerName::try_from(name)
        .map_err(|_| denied("Responses fixed TLS name unavailable"))?;
    let mut connection = rustls::ClientConnection::new(std::sync::Arc::new(config), name)
        .map_err(|_| denied("Responses TLS unavailable"))?;
    connection.set_buffer_limit(Some(64 * 1024));
    Ok(connection)
}

#[cfg(test)]
#[path = "responses_tls_fixture.rs"]
pub(super) mod fixtures;
#[cfg(test)]
#[path = "responses_tls_local_tests.rs"]
mod local_tests;

struct BoundedWriter<'a> {
    stream: &'a mut TcpStream,
    remaining: usize,
}
impl Write for BoundedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let count = self
            .stream
            .write(&bytes[..bytes.len().min(self.remaining)])?;
        self.remaining -= count;
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_local_socket_cannot_be_adopted_as_a_public_tls_peer() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).unwrap();
        let (_server, _) = listener.accept().unwrap();
        assert!(Tls::new(client, address).is_err());
        let client = TcpStream::connect(address).unwrap();
        let (_server, _) = listener.accept().unwrap();
        assert!(Tls::new(client, "1.1.1.1:443".parse().unwrap()).is_err());
    }
    #[test]
    fn one_tls_ciphertext_write_wrapper_enforces_the_slice_bound() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let mut writer = BoundedWriter {
            stream: &mut client,
            remaining: 7,
        };
        assert_eq!(writer.write(b"bounded-ciphertext").unwrap(), 7);
        assert_eq!(
            writer.write(b"extra").unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let mut bytes = [0; 7];
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"bounded");
    }
}
