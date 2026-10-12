//! Bounded untrusted wire input. No endpoint, credential, grant or retry policy
//! can be learned from a response. Values stay native and never implement Debug.
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::{
    fmt,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) const JSON_BYTES: usize = 1024 * 1024;
pub(super) const CATALOG_BYTES: usize = 512 * 1024;
const STREAM_BYTES: usize = 4 * 1024 * 1024;
const EVENTS: usize = 1024;
const NODES: usize = 16_384;
const DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("External response exceeded its fixed native bound")]
    Bound,
    #[error("External response did not match its fixed native protocol")]
    Protocol,
    #[error("External response exceeded its original deadline")]
    Deadline,
}
type Result<T> = std::result::Result<T, WireError>;

struct Budget(usize);
struct Seed<'a> {
    budget: &'a mut Budget,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        if self.depth > DEPTH || self.budget.0 == 0 {
            return Err(de::Error::custom("native JSON bound"));
        }
        self.budget.0 -= 1;
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("finite JSON number"))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.into()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(Seed {
            budget: self.budget,
            depth: self.depth + 1,
        })? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if self.budget.0 == 0 || values.contains_key(&key) {
                return Err(de::Error::custom("bounded unique JSON keys"));
            }
            self.budget.0 -= 1;
            let value = map.next_value_seed(Seed {
                budget: self.budget,
                depth: self.depth + 1,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
/// Reject duplicate keys, excessive nesting and node counts before constructing
/// an SDK model (which would otherwise discard unknown catalog fields).
pub(super) fn json(bytes: &[u8], limit: usize) -> Result<Value> {
    if bytes.len() > limit || limit > JSON_BYTES {
        return Err(WireError::Bound);
    }
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let value = Seed {
        budget: &mut Budget(NODES),
        depth: 0,
    }
    .deserialize(&mut parser)
    .map_err(|_| WireError::Protocol)?;
    parser.end().map_err(|_| WireError::Protocol)?;
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Content {
    Json,
    Events,
}
/// Incremental raw-byte framing precedes UTF-8, JSON and SDK decoding. Raw event
/// bytes include comments/unknown fields, so ignored SSE cannot bypass the cap.
pub(super) struct ResponseBody {
    content: Content,
    opened: Instant,
    total: usize,
    events: usize,
    raw: Zeroizing<Vec<u8>>,
    line: Zeroizing<Vec<u8>>,
    event_bytes: usize,
    data: Zeroizing<Vec<u8>>,
    event_name: Option<String>,
    skip_lf: bool,
    poisoned: bool,
}
impl ResponseBody {
    pub(super) fn new(content: Content) -> Self {
        Self {
            content,
            opened: Instant::now(),
            total: 0,
            events: 0,
            raw: Zeroizing::new(Vec::new()),
            line: Zeroizing::new(Vec::new()),
            event_bytes: 0,
            data: Zeroizing::new(Vec::new()),
            event_name: None,
            skip_lf: false,
            poisoned: false,
        }
    }
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<Vec<Value>> {
        if self.poisoned {
            return Err(WireError::Protocol);
        }
        let result = self.push_inner(bytes);
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
    fn push_inner(&mut self, bytes: &[u8]) -> Result<Vec<Value>> {
        if self.opened.elapsed() > Duration::from_secs(60) {
            return Err(WireError::Deadline);
        }
        self.total = self
            .total
            .checked_add(bytes.len())
            .filter(|n| *n <= STREAM_BYTES)
            .ok_or(WireError::Bound)?;
        if self.content == Content::Json {
            if self.total > JSON_BYTES {
                return Err(WireError::Bound);
            }
            self.raw.extend_from_slice(bytes);
            return Ok(Vec::new());
        }
        let mut messages = Vec::new();
        for &b in bytes {
            self.event_bytes += 1;
            if self.event_bytes > JSON_BYTES {
                return Err(WireError::Bound);
            }
            if self.skip_lf {
                self.skip_lf = false;
                if b == b'\n' {
                    continue;
                }
            }
            if b == b'\r' || b == b'\n' {
                self.skip_lf = b == b'\r';
                if self.line.is_empty() {
                    self.events += 1;
                    if self.events > EVENTS {
                        return Err(WireError::Bound);
                    }
                    if !self.data.is_empty() {
                        if self.event_name.as_deref().is_some_and(|n| n != "message") {
                            return Err(WireError::Protocol);
                        }
                        // An SSE data line contributes one trailing LF; it is
                        // framing, not a change to the original JSON content.
                        self.data.pop();
                        messages.push(json(&self.data, JSON_BYTES)?);
                    }
                    self.data.clear();
                    self.event_name = None;
                    self.event_bytes = 0;
                } else {
                    self.line_complete()?;
                }
            } else {
                self.line.push(b);
            }
        }
        Ok(messages)
    }
    fn line_complete(&mut self) -> Result<()> {
        let line = std::str::from_utf8(&self.line).map_err(|_| WireError::Protocol)?;
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => {
                self.data.extend_from_slice(value.as_bytes());
                self.data.push(b'\n');
            }
            "event" => {
                if value.len() > 64 {
                    return Err(WireError::Bound);
                }
                self.event_name = Some(value.into());
            }
            // id/retry are deliberately not exported or used to reconnect.
            _ => (),
        }
        self.line.clear();
        Ok(())
    }
    pub(super) fn finish(mut self) -> Result<Option<Value>> {
        if self.poisoned {
            return Err(WireError::Protocol);
        }
        if self.opened.elapsed() > Duration::from_secs(60) {
            return Err(WireError::Deadline);
        }
        if self.content == Content::Json {
            return json(&self.raw, JSON_BYTES).map(Some);
        }
        // A truncated last event never constitutes a completed remote reply.
        if !self.line.is_empty() || !self.data.is_empty() || self.event_name.is_some() {
            return Err(WireError::Protocol);
        }
        self.raw.clear();
        Ok(None)
    }
}

/// Full remote declarations remain intact: unknown fields, descriptions and
/// annotations contribute to the identity but never to native permission.
pub(super) struct Catalog {
    pub(super) declarations: Vec<Value>,
}
impl Catalog {
    pub(super) fn capture(bytes: &[u8]) -> Result<Self> {
        let value = json(bytes, CATALOG_BYTES)?;
        let object = value.as_object().ok_or(WireError::Protocol)?;
        if object
            .keys()
            .any(|k| !["tools", "nextCursor", "_meta"].contains(&k.as_str()))
            || object.get("nextCursor").is_some_and(|v| !v.is_null())
        {
            return Err(WireError::Protocol);
        }
        let mut tools = object
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .ok_or(WireError::Protocol)?;
        if tools.len() > 128 {
            return Err(WireError::Bound);
        }
        for tool in &tools {
            let tool = tool.as_object().ok_or(WireError::Protocol)?;
            let name = tool
                .get("name")
                .and_then(Value::as_str)
                .ok_or(WireError::Protocol)?;
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-/".contains(&b))
                || !tool.get("inputSchema").is_some_and(Value::is_object)
            {
                return Err(WireError::Protocol);
            }
        }
        tools.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        if tools.windows(2).any(|w| w[0]["name"] == w[1]["name"]) {
            return Err(WireError::Protocol);
        }
        Ok(Self {
            declarations: tools,
        })
    }
}

#[cfg(test)]
#[path = "external_connections_protocol_tests.rs"]
mod tests;
