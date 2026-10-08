//! One fixed metadata exchange on an already owned restricted process. This
//! parser has no launch method and cannot construct OrdinaryRuntimeQualification.
use super::recipe;
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MetadataError {
    #[error("Metadata startup input or response was invalid")]
    Invalid,
    #[error("Metadata startup exceeded its output bound")]
    OutputLimit,
    #[error("The signed-out metadata fixture reported an account")]
    UnexpectedAccount,
    #[error("Metadata startup configuration did not match its fixed recipe")]
    Configuration,
    #[error("Metadata startup ended without a complete exchange")]
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initialize,
    InitializeReply,
    Initialized,
    Before,
    BeforeReply,
    Config,
    ConfigReply,
    After,
    AfterReply,
    Complete,
    Failed,
}

/// Fixed bytes issued once. Not Clone/Deserialize and never reconstructed from
/// receipts. The native owner binds its runner input sequence to this exact item.
pub struct MetadataInput {
    sequence: u8,
    bytes: Vec<u8>,
}
impl MetadataInput {
    pub fn sequence(&self) -> u8 {
        self.sequence
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataSummary {
    pub template: &'static str,
    pub configuration_subset_digest: String,
    pub stdout_bytes: usize,
    pub input_frames_written: usize,
    pub signed_out_before_and_after: bool,
    pub execution_available: bool,
}

/// Its live phase and issued inputs deliberately have no persistence/restore API.
pub struct MetadataExchange {
    phase: Phase,
    home: PathBuf,
    cwd: PathBuf,
    pending: Vec<u8>,
    stdout_bytes: usize,
    issued: [Option<usize>; 5],
    written: [bool; 5],
    configuration_subset_digest: Option<String>,
}
impl MetadataExchange {
    pub fn new(home: &Path, cwd: &Path) -> Result<Self, MetadataError> {
        for path in [home, cwd] {
            let text = path.to_str().ok_or(MetadataError::Invalid)?;
            if !path.is_absolute()
                || text.len() > 4096
                || text.chars().any(char::is_control)
                || path.components().any(|c| {
                    matches!(
                        c,
                        std::path::Component::ParentDir | std::path::Component::CurDir
                    )
                })
            {
                return Err(MetadataError::Invalid);
            }
        }
        Ok(Self {
            phase: Phase::Initialize,
            home: home.into(),
            cwd: cwd.into(),
            pending: Vec::new(),
            stdout_bytes: 0,
            issued: [None; 5],
            written: [false; 5],
            configuration_subset_digest: None,
        })
    }

    /// Claim fixed input before passing it to the runner. An ambiguous queue or
    /// write failure must fence this exchange; there is no input retry method.
    pub fn next_input(&mut self) -> Result<Option<MetadataInput>, MetadataError> {
        if self.phase == Phase::Failed {
            return Err(MetadataError::Invalid);
        }
        if self
            .issued
            .iter()
            .zip(self.written)
            .any(|(issued, written)| issued.is_some() && !written)
        {
            return Ok(None);
        }
        let (sequence, next, value) = match self.phase {
            Phase::Initialize => (
                0,
                Phase::InitializeReply,
                json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codeswitch_metadata_fixture","version":"1"},"capabilities":{"experimentalApi":false,"requestAttestation":false}}}),
            ),
            Phase::Initialized => (
                1,
                Phase::Before,
                json!({"method":"initialized","params":{}}),
            ),
            Phase::Before => (
                2,
                Phase::BeforeReply,
                json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
            ),
            Phase::Config => (
                3,
                Phase::ConfigReply,
                json!({"id":3,"method":"config/read","params":{"includeLayers":false,"cwd":self.cwd}}),
            ),
            Phase::After => (
                4,
                Phase::AfterReply,
                json!({"id":4,"method":"account/read","params":{"refreshToken":false}}),
            ),
            _ => return Ok(None),
        };
        let mut bytes = serde_json::to_vec(&value).map_err(|_| MetadataError::Invalid)?;
        bytes.push(b'\n');
        self.issued[sequence] = Some(bytes.len());
        self.phase = next;
        Ok(Some(MetadataInput {
            sequence: sequence as u8,
            bytes,
        }))
    }

    /// A runner write receipt may follow a provider response. Neither substitutes
    /// for the other, and no next input is issued until the exact write arrives.
    pub fn input_written(&mut self, sequence: u8, bytes: usize) -> Result<(), MetadataError> {
        let index = usize::from(sequence);
        if self.phase == Phase::Failed
            || self.issued.get(index) != Some(&Some(bytes))
            || self.written.get(index) != Some(&false)
        {
            return self.fail(MetadataError::Invalid);
        }
        self.written[index] = true;
        Ok(())
    }

    pub fn observe_stdout(&mut self, bytes: &[u8]) -> Result<(), MetadataError> {
        if self.phase == Phase::Failed {
            return Err(MetadataError::Invalid);
        }
        let Some(total) = self.stdout_bytes.checked_add(bytes.len()) else {
            return self.fail(MetadataError::OutputLimit);
        };
        if total > recipe::MAX_STREAM_BYTES {
            return self.fail(MetadataError::OutputLimit);
        }
        self.stdout_bytes = total;
        for byte in bytes {
            if *byte == b'\n' {
                let line = std::mem::take(&mut self.pending);
                if let Err(error) = self.response(&line) {
                    return self.fail(error);
                }
            } else {
                if self.pending.len() >= recipe::MAX_LINE_BYTES {
                    return self.fail(MetadataError::OutputLimit);
                }
                self.pending.push(*byte);
            }
        }
        Ok(())
    }

    pub fn fence(&mut self) {
        self.phase = Phase::Failed;
        self.pending.clear();
    }

    /// Evidence while the original process remains alive, never a launch grant.
    pub fn summary(&self) -> Option<MetadataSummary> {
        (self.phase == Phase::Complete
            && self.pending.is_empty()
            && self.written.iter().all(|v| *v))
        .then(|| MetadataSummary {
            template: recipe::TEMPLATE,
            configuration_subset_digest: self
                .configuration_subset_digest
                .clone()
                .expect("complete config"),
            stdout_bytes: self.stdout_bytes,
            input_frames_written: self.written.len(),
            signed_out_before_and_after: true,
            execution_available: false,
        })
    }

    pub fn finish(&mut self) -> Result<MetadataSummary, MetadataError> {
        match self.summary() {
            Some(summary) => Ok(summary),
            None => self.fail(MetadataError::Incomplete),
        }
    }

    fn fail<T>(&mut self, error: MetadataError) -> Result<T, MetadataError> {
        self.fence();
        Err(error)
    }

    fn response(&mut self, line: &[u8]) -> Result<(), MetadataError> {
        let value: StrictValue =
            serde_json::from_slice(line).map_err(|_| MetadataError::Invalid)?;
        let envelope = value.0.as_object().ok_or(MetadataError::Invalid)?;
        if envelope.len() != 2 || !envelope.contains_key("id") || !envelope.contains_key("result") {
            return Err(MetadataError::Invalid);
        }
        let expected = match self.phase {
            Phase::InitializeReply => 1,
            Phase::BeforeReply => 2,
            Phase::ConfigReply => 3,
            Phase::AfterReply => 4,
            _ => return Err(MetadataError::Invalid),
        };
        if envelope["id"].as_u64() != Some(expected) {
            return Err(MetadataError::Invalid);
        }
        let result = &envelope["result"];
        self.phase = match self.phase {
            Phase::InitializeReply => {
                let object = result.as_object().ok_or(MetadataError::Invalid)?;
                if object.len() != 4
                    || object.get("codexHome").and_then(Value::as_str) != self.home.to_str()
                    || object.get("platformFamily").and_then(Value::as_str) != Some("unix")
                    || object.get("platformOs").and_then(Value::as_str) != Some("macos")
                    || !object
                        .get("userAgent")
                        .and_then(Value::as_str)
                        .is_some_and(|v| {
                            !v.is_empty() && v.len() <= 1024 && !v.chars().any(char::is_control)
                        })
                {
                    return Err(MetadataError::Invalid);
                }
                Phase::Initialized
            }
            Phase::BeforeReply | Phase::AfterReply => {
                let object = result.as_object().ok_or(MetadataError::Invalid)?;
                if object.len() != 2
                    || object.get("requiresOpenaiAuth") != Some(&Value::Bool(true))
                    || object.get("account") != Some(&Value::Null)
                {
                    return Err(MetadataError::UnexpectedAccount);
                }
                if self.phase == Phase::BeforeReply {
                    Phase::Config
                } else {
                    Phase::Complete
                }
            }
            Phase::ConfigReply => {
                self.configuration_subset_digest = Some(validate_configuration(result)?);
                Phase::After
            }
            _ => return Err(MetadataError::Invalid),
        };
        Ok(())
    }
}

fn validate_configuration(value: &Value) -> Result<String, MetadataError> {
    let object = value.as_object().ok_or(MetadataError::Configuration)?;
    if object
        .keys()
        .any(|key| !matches!(key.as_str(), "config" | "origins" | "layers"))
        || !object.get("origins").is_some_and(Value::is_object)
        || object
            .get("layers")
            .is_some_and(|v| !v.is_null() && v != &json!([]))
    {
        return Err(MetadataError::Configuration);
    }
    let config = object
        .get("config")
        .and_then(Value::as_object)
        .ok_or(MetadataError::Configuration)?;
    for (key, expected) in [
        ("model_provider", "openai"),
        ("forced_login_method", "chatgpt"),
        ("cli_auth_credentials_store", "file"),
        ("sandbox_mode", "read-only"),
        ("approval_policy", "never"),
        ("web_search", "disabled"),
    ] {
        if config.get(key).and_then(Value::as_str) != Some(expected) {
            return Err(MetadataError::Configuration);
        }
    }
    for key in ["model_providers", "mcp_servers", "hooks"] {
        if !config
            .get(key)
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            return Err(MetadataError::Configuration);
        }
    }
    for key in ["chatgpt_base_url", "openai_base_url"] {
        if config.get(key).is_some_and(|v| !v.is_null()) {
            return Err(MetadataError::Configuration);
        }
    }
    if config.get("analytics").and_then(|v| v.get("enabled")) != Some(&Value::Bool(false)) {
        return Err(MetadataError::Configuration);
    }
    let features = config
        .get("features")
        .and_then(Value::as_object)
        .ok_or(MetadataError::Configuration)?;
    if features.get("skip_host_skill_discovery") != Some(&Value::Bool(true))
        || recipe::DISABLED_FEATURES
            .iter()
            .any(|key| features.get(*key) != Some(&Value::Bool(false)))
    {
        return Err(MetadataError::Configuration);
    }
    // Hash only the fixed verified route/settings. The raw effective config can
    // contain sensitive unrelated values and is never returned or persisted.
    Ok(format!(
        "{:x}",
        Sha256::digest(recipe::configuration().as_bytes())
    ))
}

pub(crate) fn parse_unambiguous(bytes: &[u8]) -> Result<Value, MetadataError> {
    serde_json::from_slice::<StrictValue>(bytes)
        .map(|value| value.0)
        .map_err(|_| MetadataError::Invalid)
}

/// serde_json::Value normally accepts duplicate object keys. Every nesting level
/// uses this visitor so ambiguous security fields fail before interpretation.
struct StrictValue(Value);
impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrictVisitor;
        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("bounded unambiguous JSON")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| StrictValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("invalid number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element::<StrictValue>()? {
                    if values.len() >= 1024 {
                        return Err(de::Error::custom("array bound"));
                    }
                    values.push(value.0);
                }
                Ok(StrictValue(Value::Array(values)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if values.len() >= 1024 || values.contains_key(&key) {
                        return Err(de::Error::custom("duplicate or excessive keys"));
                    }
                    values.insert(key, map.next_value::<StrictValue>()?.0);
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(StrictVisitor)
    }
}

#[cfg(test)]
#[path = "ordinary_startup_protocol_tests.rs"]
mod tests;
