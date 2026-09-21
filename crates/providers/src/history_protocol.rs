use super::*;
use serde::{
    de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor},
    Deserializer,
};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, fmt};

pub(super) enum Request<'a> {
    Initialize,
    List {
        query: &'a HistoryQuery,
        cursor: Option<&'a str>,
    },
    Read {
        id: &'a str,
        turns: bool,
    },
    Turns {
        id: &'a str,
        cursor: Option<&'a str>,
    },
    Items {
        id: &'a str,
        cursor: Option<&'a str>,
    },
}
impl Request<'_> {
    pub(super) fn method(&self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::List { .. } => "thread/list",
            Self::Read { .. } => "thread/read",
            Self::Turns { .. } => "thread/turns/list",
            Self::Items { .. } => "thread/items/list",
        }
    }
    pub(super) fn frame(&self, id: u64) -> Value {
        let params = match self {
            Self::Initialize => {
                let mut frame = crate::codex_initialize(id, env!("CARGO_PKG_VERSION"));
                frame["params"]["capabilities"]["experimentalApi"] = Value::Bool(true);
                return frame;
            }
            Self::List { query, cursor } => {
                json!({"cwd":query.cwd,"archived":query.archived,"cursor":cursor,"limit":HISTORY_PAGE_LIMIT,"sortKey":"updated_at","sortDirection":"desc","useStateDbOnly":true})
            }
            Self::Read { id, turns } => json!({"threadId":id,"includeTurns":turns}),
            Self::Turns { id, cursor } => {
                json!({"threadId":id,"cursor":cursor,"limit":HISTORY_PAGE_LIMIT,"itemsView":"notLoaded","sortDirection":"asc"})
            }
            Self::Items { id, cursor } => {
                json!({"threadId":id,"cursor":cursor,"limit":HISTORY_PAGE_LIMIT,"sortDirection":"asc"})
            }
        };
        json!({"id":id,"method":self.method(),"params":params})
    }
}
pub(super) fn validate_cursor(cursor: Option<&str>) -> Result<()> {
    if cursor.is_some_and(|c| !bounded(c, 4096, false, false)) {
        return Err(HistoryReadError::InvalidInput);
    }
    Ok(())
}
pub(super) fn string<'a>(
    v: &'a Value,
    name: &str,
    cap: usize,
    empty: bool,
    multiline: bool,
) -> Result<&'a str> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| bounded(s, cap, empty, multiline))
        .ok_or(HistoryReadError::InvalidResponse)
}
pub(super) fn identity(v: &Value, name: &str) -> Result<String> {
    let s = string(v, name, 256, false, false)?;
    // Never interpreted as a path. Restrict controls and size, not native ID grammar.
    Ok(s.into())
}
pub(super) fn summary(thread: &Value, query: &HistoryQuery) -> Result<DiscoveredHistorySummary> {
    let native_id = identity(thread, "id")?;
    let cwd = string(thread, "cwd", 4096, false, false)?;
    if cwd != query.cwd {
        return Err(HistoryReadError::SourceChanged);
    }
    let title = match thread.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if bounded(s, 512, true, true) => Some(s.clone()),
        _ => return Err(HistoryReadError::InvalidResponse),
    };
    let timestamp = |name| {
        thread
            .get(name)
            .and_then(Value::as_i64)
            .filter(|n| (0..=9_007_199_254_740_991).contains(n))
            .ok_or(HistoryReadError::InvalidResponse)
    };
    let created_at = timestamp("createdAt")?;
    let updated_at = timestamp("updatedAt")?;
    if updated_at < created_at {
        return Err(HistoryReadError::InvalidResponse);
    }
    let history_mode = match thread.get("historyMode") {
        None => HistoryMode::Legacy,
        Some(Value::String(s)) if s == "legacy" => HistoryMode::Legacy,
        Some(Value::String(s)) if s == "paginated" => HistoryMode::Paginated,
        _ => return Err(HistoryReadError::InvalidResponse),
    };
    if !thread.get("turns").is_some_and(Value::is_array) {
        return Err(HistoryReadError::InvalidResponse);
    }
    Ok(DiscoveredHistorySummary {
        native_id,
        title,
        preview: string(thread, "preview", 4096, true, true)?.into(),
        cwd: cwd.into(),
        created_at,
        updated_at,
        source_runtime_version: string(thread, "cliVersion", 128, false, false)?.into(),
        history_mode,
        archived: query.archived,
    })
}
pub(super) fn page(value: &Value) -> Result<(&[Value], Option<String>)> {
    let rows = value
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| a.len() <= HISTORY_PAGE_LIMIT)
        .ok_or(HistoryReadError::InvalidResponse)?;
    let next = match value.get("nextCursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if bounded(s, 4096, false, false) => Some(s.clone()),
        _ => return Err(HistoryReadError::InvalidResponse),
    };
    if rows.is_empty() && next.is_some() {
        return Err(HistoryReadError::InvalidResponse);
    }
    Ok((rows, next))
}
pub(super) fn thread(value: &Value) -> Result<&Value> {
    value
        .get("thread")
        .filter(|v| v.is_object())
        .ok_or(HistoryReadError::InvalidResponse)
}
pub(super) fn metadata_matches(value: &Value, source: &DiscoveredHistorySource) -> Result<()> {
    let t = thread(value)?;
    if summary(t, &source.query)? != source.summary
        || !t["turns"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(HistoryReadError::SourceChanged);
    }
    Ok(())
}
pub(super) fn turn(value: &Value, full: bool) -> Result<String> {
    let id = identity(value, "id")?;
    if !matches!(
        value.get("status").and_then(Value::as_str),
        Some("completed" | "interrupted" | "failed" | "inProgress")
    ) {
        return Err(HistoryReadError::InvalidResponse);
    }
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(HistoryReadError::InvalidResponse)?;
    match value.get("itemsView") {
        None if full => {}
        Some(Value::String(view)) if full && view == "full" => {}
        Some(Value::String(view)) if !full && view == "notLoaded" && items.is_empty() => {}
        _ => return Err(HistoryReadError::InvalidResponse),
    }
    Ok(id)
}

#[derive(Default)]
pub(super) struct Projection {
    pub(super) text: String,
    pub(super) omitted: HistoryOmissionCounts,
    item_ids: BTreeSet<String>,
    omissions: u32,
    blocks: u32,
}
impl Projection {
    fn omission(&mut self, kind: u8) -> Result<()> {
        self.omissions = self
            .omissions
            .checked_add(1)
            .ok_or(HistoryReadError::OutputLimit)?;
        if self.omissions > 65536 {
            return Err(HistoryReadError::OutputLimit);
        }
        let value = match kind {
            0 => &mut self.omitted.tool_items,
            1 => &mut self.omitted.reasoning_items,
            2 => &mut self.omitted.attachment_blocks,
            _ => &mut self.omitted.other_items,
        };
        *value += 1;
        Ok(())
    }
    fn text(&mut self, role: &str, id: &str, turn: &str, text: &str) -> Result<()> {
        if !bounded(text, HISTORY_TEXT_LIMIT, true, true) {
            return Err(HistoryReadError::InvalidResponse);
        }
        // IDs are rendered as JSON strings so native delimiters cannot be
        // confused with additional roles or fields. Text remains exact.
        let header = format!(
            "[{role}; turn={}; item={}]\n",
            serde_json::to_string(turn).map_err(|_| HistoryReadError::InvalidResponse)?,
            serde_json::to_string(id).map_err(|_| HistoryReadError::InvalidResponse)?
        );
        let total = self
            .text
            .len()
            .checked_add(header.len())
            .and_then(|n| n.checked_add(text.len()))
            .and_then(|n| n.checked_add(2))
            .ok_or(HistoryReadError::OutputLimit)?;
        if total > HISTORY_TEXT_LIMIT {
            return Err(HistoryReadError::OutputLimit);
        }
        self.text.push_str(&header);
        self.text.push_str(text);
        self.text.push_str("\n\n");
        Ok(())
    }
    pub(super) fn item(&mut self, item: &Value, turn: &str) -> Result<()> {
        let id = identity(item, "id")?;
        if self.item_ids.len() >= 65536 || !self.item_ids.insert(id.clone()) {
            return Err(HistoryReadError::InvalidResponse);
        }
        match string(item, "type", 128, false, false)? {
            "userMessage" => {
                let content = item
                    .get("content")
                    .and_then(Value::as_array)
                    .ok_or(HistoryReadError::InvalidResponse)?;
                for block in content {
                    self.blocks = self
                        .blocks
                        .checked_add(1)
                        .ok_or(HistoryReadError::OutputLimit)?;
                    if self.blocks > 65536 {
                        return Err(HistoryReadError::OutputLimit);
                    }
                    match string(block, "type", 128, false, false)? {
                        "text" => {
                            let text = string(block, "text", HISTORY_TEXT_LIMIT, true, true)?;
                            self.text("User", &id, turn, text)?;
                        }
                        _ => self.omission(2)?,
                    }
                }
            }
            "agentMessage" => {
                let text = string(item, "text", HISTORY_TEXT_LIMIT, true, true)?;
                self.text("Assistant", &id, turn, text)?;
            }
            "reasoning" => self.omission(1)?,
            "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "dynamicToolCall"
            | "collabAgentToolCall"
            | "functionCallOutput"
            | "webSearch"
            | "imageView"
            | "imageGeneration" => self.omission(0)?,
            _ => self.omission(3)?,
        }
        Ok(())
    }
}

/// Duplicate JSON keys are rejected at every depth before protocol dispatch.
/// Frame length plus explicit depth/node limits bound all transient Values.
pub(super) fn parse(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > crate::protocol::MAX_FRAME_BYTES {
        return Err(HistoryReadError::OutputLimit);
    }
    let mut count = 0usize;
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = Seed {
        depth: 0,
        count: &mut count,
    }
    .deserialize(&mut decoder)
    .map_err(|_| HistoryReadError::InvalidResponse)?;
    decoder
        .end()
        .map_err(|_| HistoryReadError::InvalidResponse)?;
    if !value.is_object() {
        return Err(HistoryReadError::InvalidResponse);
    }
    Ok(value)
}
struct Seed<'a> {
    depth: usize,
    count: &'a mut usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        *self.count += 1;
        if self.depth > 48 || *self.count > 65536 {
            return Err(D::Error::custom("bounded history JSON"));
        }
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("bounded history JSON")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("finite number"))
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.into()))
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = a.next_element_seed(Seed {
            depth: self.depth + 1,
            count: self.count,
        })? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(k) = a.next_key::<String>()? {
            if out.contains_key(&k) {
                return Err(A::Error::custom("duplicate key"));
            }
            let v = a.next_value_seed(Seed {
                depth: self.depth + 1,
                count: self.count,
            })?;
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

// These passive startup notices are present in the retained generated
// ServerNotification schema. Raw guidance/identity strings are never returned,
// persisted, followed as paths, or used as account/execution evidence.
pub(super) fn passive_notification(value: &Value) -> Result<bool> {
    let method = string(value, "method", 256, false, false)?;
    if value.get("id").is_some() {
        return Ok(false);
    }
    if value.get("result").is_some() || value.get("error").is_some() {
        return Err(HistoryReadError::InvalidResponse);
    }
    let params = value
        .get("params")
        .filter(|v| v.is_object())
        .ok_or(HistoryReadError::InvalidResponse)?;
    match method {
        "configWarning" | "deprecationNotice" => {
            string(params, "summary", 4096, false, true)?;
            for field in ["details", "path"] {
                match params.get(field) {
                    None | Some(Value::Null) => {}
                    Some(Value::String(s)) if bounded(s, 4096, true, true) => {}
                    _ => return Err(HistoryReadError::InvalidResponse),
                }
            }
            Ok(true)
        }
        "remoteControl/status/changed" => {
            for field in ["installationId", "serverName", "status"] {
                string(params, field, 512, false, false)?;
            }
            match params.get("environmentId") {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) if bounded(s, 512, true, false) => {}
                _ => return Err(HistoryReadError::InvalidResponse),
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}
