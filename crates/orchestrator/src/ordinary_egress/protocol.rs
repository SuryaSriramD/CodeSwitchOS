//! Host authorization only. These bytes do not prove certificate validation,
//! an HTTP endpoint, an account, or the absence of an inference request.
use std::collections::BTreeSet;
use std::net::IpAddr;
use zeroize::Zeroizing;

// Exact builtin subscription endpoint host at Codex 3d2ee51c, as opposed to
// the broader cookie-classification host list. No suffix matching or redirects.
pub(super) const HOST: &str = "chatgpt.com";
pub(super) const PORT: u16 = 443;
pub(super) const HEADER_LIMIT: usize = 8 * 1024;
const HELLO_LIMIT: usize = 32 * 1024;
pub(super) const WIRE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Limit,
    Connect,
    Authentication,
    TlsRecord,
    ClientHello,
    ServerName,
    EncryptedName,
    Address,
}

/// A sealed, single-use local proxy credential. No Display, Debug, Clone or
/// serialization surface; neither requests nor credentials belong in receipts.
pub(super) struct ProxyCredential(Zeroizing<String>);
impl ProxyCredential {
    pub(super) fn fresh() -> Self {
        use base64::Engine;
        let text = Zeroizing::new(format!(
            "codeswitch:{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        Self(Zeroizing::new(format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
        )))
    }
    pub(super) fn matches(&self, supplied: &str) -> bool {
        // Length is fixed/public. Compare every byte, never log the candidate.
        supplied.len() == self.0.len()
            && supplied
                .bytes()
                .zip(self.0.bytes())
                .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
                == 0
    }
    pub(super) fn header_value(&self) -> &str {
        &self.0
    }
}

/// None means a bounded prefix, never permission to resolve or connect. A
/// pipelined ClientHello is refused: only an acknowledged CONNECT may begin TLS.
pub(super) fn connect(bytes: &[u8], credential: &ProxyCredential) -> Result<bool, Refusal> {
    if bytes.len() > HEADER_LIMIT {
        return Err(Refusal::Limit);
    }
    if bytes.iter().any(|b| !b.is_ascii() || *b == 0) {
        return Err(Refusal::Connect);
    }
    let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") else {
        return Ok(false);
    };
    if end + 4 != bytes.len() {
        return Err(Refusal::Connect);
    }
    let text = std::str::from_utf8(&bytes[..end]).map_err(|_| Refusal::Connect)?;
    let mut lines = text.split("\r\n");
    if lines.next() != Some("CONNECT chatgpt.com:443 HTTP/1.1") {
        return Err(Refusal::Connect);
    }
    let mut seen = BTreeSet::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Refusal::Connect)?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
            return Err(Refusal::Connect);
        }
        let name = name.to_ascii_lowercase();
        if !seen.insert(name.clone()) {
            return Err(Refusal::Connect);
        }
        // SP is accepted around values; tabs, bare CR/LF and other controls are
        // never whitespace folding. Unknown headers cannot smuggle a body.
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(Refusal::Connect);
        }
        let value = value.trim_matches(' ');
        match name.as_str() {
            "host" if value == "chatgpt.com:443" => {}
            "proxy-authorization" if credential.matches(value) => {}
            "proxy-authorization" => return Err(Refusal::Authentication),
            "connection" | "proxy-connection" if value.eq_ignore_ascii_case("keep-alive") => {}
            "user-agent" if !value.is_empty() && value.len() <= 256 => {}
            _ => return Err(Refusal::Connect),
        }
    }
    if !seen.contains("host") || !seen.contains("proxy-authorization") {
        return Err(Refusal::Authentication);
    }
    Ok(true)
}

/// Retains only the original bounded wire prefix; no caller-controlled replay
/// cursor. The native relay takes these bytes once after full validation.
#[derive(Default)]
pub(super) struct ClientHello {
    wire: Vec<u8>,
    handshake: Vec<u8>,
    consumed: usize,
    complete: bool,
    fenced: bool,
}
impl ClientHello {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<bool, Refusal> {
        if self.fenced || self.complete || self.wire.len().saturating_add(bytes.len()) > WIRE_LIMIT
        {
            self.fenced = true;
            return Err(Refusal::Limit);
        }
        self.fenced = true;
        self.wire.extend_from_slice(bytes);
        while self.wire.len() - self.consumed >= 5 {
            let header = &self.wire[self.consumed..self.consumed + 5];
            if header[0] != 22 || header[1] != 3 || !(1..=3).contains(&header[2]) {
                return Err(Refusal::TlsRecord);
            }
            let size = u16::from_be_bytes([header[3], header[4]]) as usize;
            if size == 0 || size > 16 * 1024 {
                return Err(Refusal::Limit);
            }
            let end = self.consumed + 5 + size;
            if self.wire.len() < end {
                break;
            }
            if self.handshake.len().saturating_add(size) > HELLO_LIMIT {
                return Err(Refusal::Limit);
            }
            self.handshake
                .extend_from_slice(&self.wire[self.consumed + 5..end]);
            self.consumed = end;
            if self.handshake.len() < 4 {
                continue;
            }
            let size = ((self.handshake[1] as usize) << 16)
                | ((self.handshake[2] as usize) << 8)
                | self.handshake[3] as usize;
            if self.handshake[0] != 1 || size > HELLO_LIMIT - 4 {
                return Err(Refusal::ClientHello);
            }
            if self.handshake.len() > size + 4 {
                return Err(Refusal::ClientHello);
            }
            if self.handshake.len() == size + 4 {
                validate_hello(&self.handshake[4..])?;
                // No early application data or trailing handshake can ride the
                // validation prefix. Later opaque bytes get separate IO guards.
                if self.consumed != self.wire.len() {
                    return Err(Refusal::ClientHello);
                }
                self.complete = true;
                break;
            }
        }
        self.fenced = false;
        Ok(self.complete)
    }
    pub(super) fn take_wire(mut self) -> Result<Vec<u8>, Refusal> {
        if self.complete && !self.fenced {
            Ok(std::mem::take(&mut self.wire))
        } else {
            Err(Refusal::ClientHello)
        }
    }
}

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Refusal> {
        if count > self.0.len() {
            return Err(Refusal::ClientHello);
        }
        let (result, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(result)
    }
    fn byte(&mut self) -> Result<usize, Refusal> {
        Ok(self.take(1)?[0] as usize)
    }
    fn word(&mut self) -> Result<usize, Refusal> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
    }
}
fn validate_hello(bytes: &[u8]) -> Result<(), Refusal> {
    let mut cursor = Cursor(bytes);
    if cursor.take(2)? != [3, 3] {
        return Err(Refusal::ClientHello);
    }
    cursor.take(32)?;
    let session = cursor.byte()?;
    if session > 32 {
        return Err(Refusal::ClientHello);
    }
    cursor.take(session)?;
    let ciphers = cursor.word()?;
    if ciphers == 0 || ciphers % 2 != 0 {
        return Err(Refusal::ClientHello);
    }
    cursor.take(ciphers)?;
    if cursor.take(2)? != [1, 0] {
        return Err(Refusal::ClientHello);
    }
    let extensions = cursor.word()?;
    if extensions != cursor.0.len() {
        return Err(Refusal::ClientHello);
    }
    let mut seen = BTreeSet::new();
    while !cursor.0.is_empty() {
        let kind = cursor.word()?;
        let length = cursor.word()?;
        let value = cursor.take(length)?;
        if !seen.insert(kind) {
            return Err(Refusal::ClientHello);
        }
        // ECH, legacy encrypted SNI, and 0-RTT offer no inspectable exact name
        // or clean first-flight boundary for this fixed template.
        if kind == 0xfe0d || kind == 0xffce || kind == 42 {
            return Err(Refusal::EncryptedName);
        }
        if kind == 0 {
            let mut sni = Cursor(value);
            let length = sni.word()?;
            if length != sni.0.len() || sni.byte()? != 0 {
                return Err(Refusal::ServerName);
            }
            let length = sni.word()?;
            if sni.take(length)? != HOST.as_bytes() || !sni.0.is_empty() {
                return Err(Refusal::ServerName);
            }
        }
    }
    if !seen.contains(&0) {
        return Err(Refusal::ServerName);
    }
    Ok(())
}

/// Conservative public-unicast subset. Special-purpose, transition, mapped,
/// translation and documentation ranges are refused, including IPv6 addresses
/// that disguise a private IPv4 destination. DNS success alone grants nothing.
pub(super) fn public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 169 && b == 254)
                && !(a == 172 && (16..=31).contains(&b))
                && !(a == 192 && (b == 0 || b == 168 || (b == 88 && c == 99)))
                && !(a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                && !(a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // Ordinary global unicast only, with special-use /23, 6to4,
            // documentation /32 and documentation 3fff::/20 removed.
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
