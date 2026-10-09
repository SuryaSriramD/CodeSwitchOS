//! Strict single-exchange HTTP framing. Secrets and payloads are never Debug,
//! serialized observations or error text. Parsing does not authorize dispatch.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(super) const REQUEST_LIMIT: usize = 1024 * 1024;
pub(super) const RESPONSE_LIMIT: usize = 4 * 1024 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const MAX_HEADERS: usize = 48;
pub(super) const UPSTREAM_PATH: &str = "/backend-api/codex/responses";

pub(super) struct Credential(Zeroizing<String>);
impl Credential {
    pub(super) fn fresh() -> Self {
        Self(Zeroizing::new(format!(
            "{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        )))
    }
    pub(super) fn base(&self, port: u16) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "http://127.0.0.1:{port}/codeswitch/{}",
            self.0.as_str()
        ))
    }
    fn matches_path(&self, path: &str) -> bool {
        let expected = Zeroizing::new(format!("/codeswitch/{}/responses", self.0.as_str()));
        equal(path.as_bytes(), expected.as_bytes())
    }
}
fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}
/// Constructed only in the private accepting qualifier. A matching header is
/// not itself same-process/account evidence and cannot construct this binding.
pub(super) struct RequestBinding {
    pub(super) bearer_sha256: [u8; 32],
    /// Exact frozen native request derived from approved input by the pinned
    /// accepting producer, not learned from this unauthenticated socket.
    pub(super) body_sha256: [u8; 32],
    pub(super) account: Zeroizing<String>,
    pub(super) model: String,
    pub(super) tools: BTreeSet<String>,
}
struct Headers<'a> {
    first: &'a str,
    fields: Vec<(&'a str, &'a str)>,
    end: usize,
}
fn headers(bytes: &[u8]) -> Result<Option<Headers<'_>>> {
    let end = bytes.windows(4).position(|b| b == b"\r\n\r\n");
    if end.is_none() && bytes.len() > HEADER_LIMIT {
        return Err(denied("Responses headers exceed their fixed bound"));
    }
    let Some(end) = end else { return Ok(None) };
    if end + 4 > HEADER_LIMIT {
        return Err(denied("Responses headers exceed their fixed bound"));
    }
    let head =
        std::str::from_utf8(&bytes[..end]).map_err(|_| denied("Responses framing refused"))?;
    if !head.is_ascii()
        || head
            .bytes()
            .any(|b| b == 0 || b == 127 || b < 32 && !matches!(b, b'\r' | b'\n'))
    {
        return Err(denied("Responses framing refused"));
    }
    let mut lines = head.split("\r\n");
    let first = lines
        .next()
        .ok_or_else(|| denied("Responses framing refused"))?;
    let mut fields = Vec::new();
    let mut names = BTreeSet::new();
    for line in lines {
        if fields.len() == MAX_HEADERS || line.starts_with([' ', '\t']) {
            return Err(denied("Responses header count or folding refused"));
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| denied("Responses header refused"))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !names.insert(key.to_ascii_lowercase())
            || value.contains(['\r', '\n'])
        {
            return Err(denied("Responses duplicate or malformed header refused"));
        }
        fields.push((key, value.trim_matches(' ')));
    }
    Ok(Some(Headers {
        first,
        fields,
        end: end + 4,
    }))
}
impl Headers<'_> {
    fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }
}
fn decimal(text: &str) -> Result<usize> {
    if text.is_empty()
        || text.len() > 10
        || !text.bytes().all(|b| b.is_ascii_digit())
        || text.len() > 1 && text.starts_with('0')
    {
        return Err(denied("Responses length refused"));
    }
    text.parse().map_err(|_| denied("Responses length refused"))
}

/// None is a bounded prefix. Some contains a freshly constructed upstream
/// request, never the caller's routing/framing/secret-path headers.
pub(super) fn request(
    bytes: &[u8],
    port: u16,
    credential: &Credential,
    binding: &RequestBinding,
) -> Result<Option<Zeroizing<Vec<u8>>>> {
    if bytes.len() > REQUEST_LIMIT + HEADER_LIMIT {
        return Err(denied("Responses request exceeds its finite bound"));
    }
    let Some(head) = headers(bytes)? else {
        return Ok(None);
    };
    let parts: Vec<_> = head.first.split(' ').collect();
    if parts.len() != 3
        || parts[0] != "POST"
        || parts[2] != "HTTP/1.1"
        || !credential.matches_path(parts[1])
        || head.get("host") != Some(format!("127.0.0.1:{port}").as_str())
        || head.get("content-type") != Some("application/json")
    {
        return Err(denied("Responses exact local route refused"));
    }
    // Unknown headers cannot smuggle alternate credentials, routing, framing,
    // cookies, trace baggage or forward-proxy requests. Allowed metadata below
    // is deliberately discarded; the native request supplies its own headers.
    for (key, _) in &head.fields {
        if !matches!(
            key.to_ascii_lowercase().as_str(),
            "host"
                | "authorization"
                | "chatgpt-account-id"
                | "content-type"
                | "content-length"
                | "accept"
                | "accept-encoding"
                | "connection"
                | "user-agent"
                | "version"
                | "originator"
                | "session_id"
                | "session-id"
                | "conversation_id"
                | "conversation-id"
                | "x-client-request-id"
                | "x-openai-client-request-id"
        ) {
            return Err(denied("Responses unsupported request header refused"));
        }
    }
    if head
        .get("connection")
        .is_some_and(|v| !matches!(v, "close" | "keep-alive"))
    {
        return Err(denied("Responses transport mode refused"));
    }
    let authorization = head
        .get("authorization")
        .ok_or_else(|| denied("Responses credential binding is unavailable"))?;
    let bearer = authorization
        .strip_prefix("Bearer ")
        .ok_or_else(|| denied("Responses credential binding refused"))?;
    if bearer.is_empty()
        || bearer.len() > 8192
        || !bearer.bytes().all(|b| b.is_ascii_graphic())
        || !equal(&Sha256::digest(bearer.as_bytes()), &binding.bearer_sha256)
        || !head
            .get("chatgpt-account-id")
            .is_some_and(|v| equal(v.as_bytes(), binding.account.as_bytes()))
    {
        return Err(denied("Responses original account or credential changed"));
    }
    let length = decimal(
        head.get("content-length")
            .ok_or_else(|| denied("Responses exact body length is required"))?,
    )?;
    if length == 0 || length > REQUEST_LIMIT || bytes.len() > head.end + length {
        return Err(denied("Responses body length or pipelining refused"));
    }
    if bytes.len() < head.end + length {
        return Ok(None);
    }
    let body = &bytes[head.end..];
    if !equal(&Sha256::digest(body), &binding.body_sha256) {
        return Err(denied("Responses original immutable input changed"));
    }
    validate_body(body, binding)?;
    let mut wire = Zeroizing::new(format!(
        "POST {UPSTREAM_PATH} HTTP/1.1\r\nHost: chatgpt.com\r\nAuthorization: {authorization}\r\nChatGPT-Account-Id: {}\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\nAccept-Encoding: identity\r\nConnection: close\r\nUser-Agent: CodeSwitchOS-Ordinary/1\r\nContent-Length: {length}\r\n\r\n",
        binding.account.as_str()
    ).into_bytes());
    wire.extend_from_slice(body);
    Ok(Some(wire))
}

fn validate_body(bytes: &[u8], binding: &RequestBinding) -> Result<()> {
    // Strict duplicate-key rejection covers nested tools/input as well as model.
    let value: UniqueJson =
        serde_json::from_slice(bytes).map_err(|_| denied("Responses JSON refused"))?;
    let body = value
        .0
        .as_object()
        .ok_or_else(|| denied("Responses body must be an object"))?;
    if body.get("model").and_then(serde_json::Value::as_str) != Some(binding.model.as_str())
        || body.get("stream") != Some(&serde_json::Value::Bool(true))
        || body.get("store") != Some(&serde_json::Value::Bool(false))
        || body
            .get("background")
            .is_some_and(|v| v != &serde_json::Value::Bool(false))
        || body.contains_key("previous_response_id")
    {
        return Err(denied("Responses exact directed request refused"));
    }
    let tools = body
        .get("tools")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| denied("Responses coordinator tools unavailable"))?;
    let mut names = BTreeSet::new();
    for tool in tools {
        let object = tool
            .as_object()
            .ok_or_else(|| denied("Responses native tool refused"))?;
        let name = object
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| denied("Responses tool identity unavailable"))?;
        if object.get("type").and_then(serde_json::Value::as_str) != Some("function")
            || name.len() > 256
            || !names.insert(name.to_owned())
        {
            return Err(denied("Responses native or repeated tool refused"));
        }
    }
    if names != binding.tools {
        return Err(denied("Responses coordinator tool set changed"));
    }
    Ok(())
}
struct UniqueJson(serde_json::Value);
impl<'de> serde::Deserialize<'de> for UniqueJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueJson;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                v: bool,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|v| UniqueJson(v.into()))
                    .ok_or_else(|| E::custom("invalid number"))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(v.into()))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(UniqueJson(serde_json::Value::Null))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
                self.visit_none()
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(v) = seq.next_element::<UniqueJson>()? {
                    items.push(v.0);
                }
                Ok(UniqueJson(items.into()))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry::<String, UniqueJson>()? {
                    if fields.insert(key, value.0).is_some() {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                }
                Ok(UniqueJson(fields.into()))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// Only a complete bounded response is released to the runtime. Connection
/// close is required by our request. A transport truncation never becomes a
/// successful response, and redirects cannot create another request.
pub(super) fn response(bytes: &[u8], tls_clean_close: bool) -> Result<Zeroizing<Vec<u8>>> {
    if bytes.len() > RESPONSE_LIMIT + HEADER_LIMIT || !tls_clean_close {
        return Err(denied("Responses completion is unavailable"));
    }
    let head = headers(bytes)?.ok_or_else(|| denied("Responses headers incomplete"))?;
    let code = head.first.split(' ').nth(1);
    if !head.first.starts_with("HTTP/1.1 ")
        || code != Some("200")
        || head
            .get("content-type")
            .is_none_or(|v| !matches!(v, "text/event-stream" | "text/event-stream; charset=utf-8"))
        || head.get("content-encoding").is_some()
        || head.get("location").is_some()
        || head.get("upgrade").is_some()
    {
        return Err(denied("Responses successful bounded SSE reply unavailable"));
    }
    let raw = &bytes[head.end..];
    let body = match (head.get("content-length"), head.get("transfer-encoding")) {
        (Some(length), None) if decimal(length)? == raw.len() => Zeroizing::new(raw.to_vec()),
        (None, Some("chunked")) => decode_chunks(raw)?,
        (None, None) => Zeroizing::new(raw.to_vec()),
        _ => return Err(denied("Responses reply framing refused")),
    };
    if body.len() > RESPONSE_LIMIT {
        return Err(denied("Responses body exceeds its finite bound"));
    }
    let mut output = Zeroizing::new(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes());
    output.extend_from_slice(&body);
    Ok(output)
}
fn decode_chunks(mut bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let mut output = Zeroizing::new(Vec::new());
    loop {
        let end = bytes
            .windows(2)
            .position(|b| b == b"\r\n")
            .ok_or_else(|| denied("Responses chunk incomplete"))?;
        let length =
            std::str::from_utf8(&bytes[..end]).map_err(|_| denied("Responses chunk refused"))?;
        if length.is_empty() || length.len() > 8 || !length.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(denied("Responses chunk extensions or size refused"));
        }
        let count =
            usize::from_str_radix(length, 16).map_err(|_| denied("Responses chunk refused"))?;
        bytes = &bytes[end + 2..];
        if count == 0 {
            if bytes != b"\r\n" {
                return Err(denied("Responses trailers or pipelining refused"));
            }
            return Ok(output);
        }
        if count > RESPONSE_LIMIT.saturating_sub(output.len())
            || bytes.len() < count + 2
            || &bytes[count..count + 2] != b"\r\n"
        {
            return Err(denied("Responses chunk incomplete or exceeds bound"));
        }
        output.extend_from_slice(&bytes[..count]);
        bytes = &bytes[count + 2..];
    }
}
