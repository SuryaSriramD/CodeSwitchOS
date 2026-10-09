//! Genuine disposable local sockets/processes. No provider, credentials, DNS,
//! OS-network changes or synthetic positive peer constructor is used.
use super::*;
use crate::runner::CommandSpec;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    _root: tempfile::TempDir,
    listener: TcpListener,
    owner: OrdinaryRuntimeOwner,
    server: TcpStream,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let specification = CommandSpec {
            program: Path::new("/usr/bin/python3").canonicalize().unwrap(),
            args: vec![
                "-u".into(),
                "-c".into(),
                r#"
import socket,sys
port=int(sys.argv[1])
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM)
s.connect(('127.0.0.1',port));s.sendall(b'original')
while True:
 command=s.recv(1)
 if command==b'e' or not command: break
 if command==b'c':
  s.close();s=socket.socket(socket.AF_INET,socket.SOCK_STREAM)
  s.connect(('127.0.0.1',port));s.sendall(b'replaced')
s.close()
"#
                .into(),
                listener.local_addr().unwrap().port().to_string().into(),
            ],
            cwd: root.path().canonicalize().unwrap(),
            environment: BTreeMap::new(),
            max_output_bytes: 16 * 1024,
        };
        let mut owner = OrdinaryRuntimeOwner::spawn(&specification).unwrap();
        let server = accept(&listener, &mut owner);
        Self {
            _root: root,
            listener,
            owner,
            server,
        }
    }
    fn bind(&mut self) -> OriginalLocalPeer {
        let original = self.owner.identity();
        self.owner
            .bind_original_local_peer(&original, &self.server)
            .unwrap()
    }
}
fn accept(listener: &TcpListener, owner: &mut OrdinaryRuntimeOwner) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut marker = [0; 8];
                stream.read_exact(&mut marker).unwrap();
                assert!(marker == *b"original" || marker == *b"replaced");
                return stream;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("local fixture accept failed: {error}"),
        }
        assert!(owner.poll().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "original local fixture did not connect"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn original_live_child_socket_is_kernel_bound_and_revalidated() {
    let mut f = Fixture::new();
    let peer = f.bind();
    peer.verify(&mut f.owner).unwrap();
    assert!(f.owner.peer_birth.is_some());
    // Observation cannot send input or yield account/admission authority.
    assert!(!f.owner.first_input_complete());
    peer.verify(&mut f.owner).unwrap();
}
#[test]
fn another_local_client_and_another_original_allocation_are_refused() {
    let mut first = Fixture::new();
    let mut other = Fixture::new();
    let peer = first.bind();
    assert!(peer.verify(&mut other.owner).is_err());
    assert!(first
        .owner
        .bind_original_local_peer(&other.owner.identity(), &first.server)
        .is_err());
    let client = TcpStream::connect(first.listener.local_addr().unwrap()).unwrap();
    let (foreign, _) = first.listener.accept().unwrap();
    assert!(first
        .owner
        .bind_original_local_peer(&first.owner.identity(), &foreign)
        .is_err());
    drop(client);
    peer.verify(&mut first.owner).unwrap();
}
#[test]
fn replaced_child_socket_never_reuses_original_peer_observation() {
    let mut f = Fixture::new();
    let original = f.bind();
    f.server.write_all(b"c").unwrap();
    let replacement = accept(&f.listener, &mut f.owner);
    assert!(original.verify(&mut f.owner).is_err());
    let identity = f.owner.identity();
    let new_observation = f
        .owner
        .bind_original_local_peer(&identity, &replacement)
        .unwrap();
    new_observation.verify(&mut f.owner).unwrap();
    assert!(original.verify(&mut f.owner).is_err());
    // This primitive may observe a distinct connection; the actual gateway
    // independently permits only its first accepted connection and never retries.
}
#[test]
fn exited_original_and_changed_native_proof_never_verify() {
    let mut f = Fixture::new();
    let mut peer = f.bind();
    peer.proof.birth_microseconds ^= 1;
    assert!(peer.verify(&mut f.owner).is_err());
    peer.proof.birth_microseconds ^= 1;
    peer.verify(&mut f.owner).unwrap();
    peer.proof.fd = -1;
    assert!(peer.verify(&mut f.owner).is_err());
    let original = f.bind();
    f.server.write_all(b"e").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.owner.poll().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(original.verify(&mut f.owner).is_err());
}

#[test]
fn lost_original_birth_cannot_be_filled_from_a_later_peer_observation() {
    let mut f = Fixture::new();
    let original = f.owner.identity();
    f.owner.peer_birth = None; // Explicit private corruption; no production setter.
    assert!(f
        .owner
        .bind_original_local_peer(&original, &f.server)
        .is_err());
    assert!(f.owner.peer_birth.is_none());
}
