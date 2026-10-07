//! One retained IPv4-loopback socket. No address comes from a renderer, a saved
//! record, or a provider. Nonblocking IO advances at most one fixed connection.
use super::*;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
};

pub(super) struct LoopbackOwner {
    listener: TcpListener,
    connection: Option<Connection>,
    expected: Option<[u8; 32]>,
    accepted: usize,
    completed: usize,
    failed: bool,
}
struct Connection {
    stream: TcpStream,
    frame: [u8; 32],
    read: usize,
    written: usize,
    deadline: Instant,
}
impl LoopbackOwner {
    pub(super) fn bind() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| invalid())?;
        listener.set_nonblocking(true).map_err(|_| invalid())?;
        Ok(Self {
            listener,
            connection: None,
            expected: None,
            accepted: 0,
            completed: 0,
            failed: false,
        })
    }
    pub(super) fn port(&self) -> Result<u16> {
        let address = self.listener.local_addr().map_err(|_| invalid())?;
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(invalid());
        }
        Ok(address.port())
    }
    pub(super) fn begin_positive(&mut self, request: &StartupCanaryRequest) -> Result<()> {
        if self.expected.is_some() || self.accepted != 0 || request.loopback_port != self.port()? {
            return Err(invalid());
        }
        self.expected = Some(request.loopback_frame());
        Ok(())
    }
    pub(super) fn close_positive(&mut self) -> Result<()> {
        self.pump()?;
        if self.completed != 2 || self.accepted != 2 || self.connection.is_some() {
            return Err(invalid());
        }
        self.expected = None;
        Ok(())
    }
    pub(super) fn completed(&self) -> usize {
        self.completed
    }
    pub(super) fn pump(&mut self) -> Result<()> {
        if self.failed {
            return Err(invalid());
        }
        let result = self.pump_inner();
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn pump_inner(&mut self) -> Result<()> {
        // Even while a previous challenge is incomplete, an extra connection
        // is an observed effect and fences the experiment.
        match self.listener.accept() {
            Ok((stream, peer)) => {
                if !peer.ip().is_loopback()
                    || self.expected.is_none()
                    || self.accepted >= 2
                    || self.connection.is_some()
                {
                    return Err(invalid());
                }
                stream.set_nonblocking(true).map_err(|_| invalid())?;
                self.accepted += 1;
                self.connection = Some(Connection {
                    stream,
                    frame: [0; 32],
                    read: 0,
                    written: 0,
                    deadline: Instant::now() + Duration::from_millis(100),
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => return Err(invalid()),
        }
        let Some(connection) = self.connection.as_mut() else {
            return Ok(());
        };
        if Instant::now() >= connection.deadline {
            return Err(invalid());
        }
        if connection.read < 32 {
            match connection
                .stream
                .read(&mut connection.frame[connection.read..])
            {
                Ok(0) => return Err(invalid()),
                Ok(n) => connection.read += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(())
                }
                Err(_) => return Err(invalid()),
            }
        }
        if connection.read == 32 {
            if Some(connection.frame) != self.expected {
                return Err(invalid());
            }
            match connection
                .stream
                .write(&connection.frame[connection.written..])
            {
                Ok(0) => return Err(invalid()),
                Ok(n) => connection.written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(())
                }
                Err(_) => return Err(invalid()),
            }
            if connection.written == 32 {
                self.completed += 1;
                self.connection = None;
            }
        }
        Ok(())
    }
}
