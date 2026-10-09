//! Same-original process/socket correlation using fixed SDK observations.
//! This supplies no loaded-image, account, credential, confinement or admission
//! proof. Another process or an unqualified networking descendant is refused.
use super::{OrdinaryRuntimeIdentity, OrdinaryRuntimeOwner};
use std::{
    io,
    net::{SocketAddr, TcpStream},
};

const UNAVAILABLE: &str = "Original local provider connection could not be verified";
fn unavailable() -> io::Error {
    io::Error::other(UNAVAILABLE)
}

/// Opaque same-connection observation. No PID/string/serialized constructor,
/// Clone, Debug or descriptor export; kernel identifiers remain native-private.
pub struct OriginalLocalPeer {
    original: OrdinaryRuntimeIdentity,
    query: Query,
    proof: Proof,
    socket: TcpStream,
}
/// Captured at measured owner creation, never filled from a later peer/PID.
pub(super) struct OriginalBirth([u64; 2]);
pub(super) fn retain_birth(runner: &mut crate::runner::NativeRunner) -> Option<OriginalBirth> {
    runner.verify_unreaped_running().ok()?;
    let birth = read_birth(runner.id()).ok()?;
    runner.verify_unreaped_running().ok()?;
    Some(OriginalBirth(birth))
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Query {
    client_address: u32,
    server_address: u32,
    client_port: u16,
    server_port: u16,
}
#[repr(C)]
#[derive(Default)]
struct Proof {
    birth_seconds: u64,
    birth_microseconds: u64,
    socket: u64,
    pcb: u64,
    generation: u64,
    tcp: u64,
    fd: i32,
    reserved: u32,
}
fn query(socket: &TcpStream) -> io::Result<Query> {
    let (SocketAddr::V4(client), SocketAddr::V4(server)) =
        (socket.peer_addr()?, socket.local_addr()?)
    else {
        return Err(unavailable());
    };
    if !client.ip().is_loopback()
        || !server.ip().is_loopback()
        || client.ip().octets() != [127, 0, 0, 1]
        || server.ip().octets() != [127, 0, 0, 1]
        || client.port() == 0
        || server.port() == 0
    {
        return Err(unavailable());
    }
    Ok(Query {
        client_address: u32::from_be_bytes(client.ip().octets()),
        server_address: u32::from_be_bytes(server.ip().octets()),
        client_port: client.port(),
        server_port: server.port(),
    })
}
impl OrdinaryRuntimeOwner {
    /// The retained unreaped child reserves its PID. Actual child liveness is
    /// checked before and after SDK birth/socket observations; no caller PID is
    /// accepted. This is a read-only prerequisite, never a grant or new owner.
    pub fn bind_original_local_peer(
        &mut self,
        original: &OrdinaryRuntimeIdentity,
        socket: &TcpStream,
    ) -> io::Result<OriginalLocalPeer> {
        self.verify_original(original)?;
        let birth = self.peer_birth.as_ref().ok_or_else(unavailable)?;
        self.runner.verify_unreaped_running()?;
        let expected = query(socket)?;
        let proof = capture(self.process_id(), &expected)?;
        if [proof.birth_seconds, proof.birth_microseconds] != birth.0 {
            return Err(unavailable());
        }
        self.runner.verify_unreaped_running()?;
        self.verify_original(original)?;
        if query(socket)? != expected {
            return Err(unavailable());
        }
        Ok(OriginalLocalPeer {
            original: original.clone(),
            query: expected,
            proof,
            socket: socket.try_clone()?,
        })
    }
}
impl OriginalLocalPeer {
    /// Requires the actual same retained owner and internally retained accepted socket.
    /// Rechecks the fixed child FD, kernel birth and socket generation before
    /// each effect; no rediscovery or replacement on a lost/changed observation.
    pub fn verify(&self, owner: &mut OrdinaryRuntimeOwner) -> io::Result<()> {
        let socket = &self.socket;
        owner.verify_original(&self.original)?;
        if owner.peer_birth.as_ref().map(|birth| birth.0)
            != Some([self.proof.birth_seconds, self.proof.birth_microseconds])
        {
            return Err(unavailable());
        }
        owner.runner.verify_unreaped_running()?;
        if query(socket)? != self.query {
            return Err(unavailable());
        }
        revalidate(owner.process_id(), &self.query, &self.proof)?;
        owner.runner.verify_unreaped_running()?;
        owner.verify_original(&self.original)?;
        if query(socket)? != self.query {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[cfg(target_os = "macos")]
extern "C" {
    fn codeswitch_original_process_birth(pid: i32, output: *mut u64) -> i32;
    fn codeswitch_original_tcp_capture(pid: i32, query: *const Query, output: *mut Proof) -> i32;
    fn codeswitch_original_tcp_revalidate(
        pid: i32,
        query: *const Query,
        expected: *const Proof,
    ) -> i32;
}
#[cfg(target_os = "macos")]
fn capture(pid: u32, query: &Query) -> io::Result<Proof> {
    let pid = i32::try_from(pid).map_err(|_| unavailable())?;
    let mut proof = Proof::default();
    // Fixed C API copies SDK structs internally and returns only our repr(C)
    // value. No untrusted buffer length, executable or output path crosses it.
    if unsafe { codeswitch_original_tcp_capture(pid, query, &mut proof) } != 0 {
        return Err(unavailable());
    }
    Ok(proof)
}
#[cfg(target_os = "macos")]
fn revalidate(pid: u32, query: &Query, proof: &Proof) -> io::Result<()> {
    let pid = i32::try_from(pid).map_err(|_| unavailable())?;
    if unsafe { codeswitch_original_tcp_revalidate(pid, query, proof) } != 0 {
        return Err(unavailable());
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn capture(_: u32, _: &Query) -> io::Result<Proof> {
    Err(unavailable())
}
#[cfg(not(target_os = "macos"))]
fn revalidate(_: u32, _: &Query, _: &Proof) -> io::Result<()> {
    Err(unavailable())
}

#[cfg(target_os = "macos")]
fn read_birth(pid: u32) -> io::Result<[u64; 2]> {
    let pid = i32::try_from(pid).map_err(|_| unavailable())?;
    let mut birth = [0; 2];
    if unsafe { codeswitch_original_process_birth(pid, birth.as_mut_ptr()) } != 0 {
        return Err(unavailable());
    }
    Ok(birth)
}
#[cfg(not(target_os = "macos"))]
fn read_birth(_: u32) -> io::Result<[u64; 2]> {
    Err(unavailable())
}

#[cfg(all(test, target_os = "macos"))]
#[path = "ordinary_local_peer_tests.rs"]
mod tests;
