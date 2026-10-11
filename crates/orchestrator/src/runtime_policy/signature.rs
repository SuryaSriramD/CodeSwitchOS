use crate::{Error, Result};
use codeswitch_providers::ProviderKind;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) const MAX_ENVELOPE_BYTES: usize = 64 * 1024;
const DOMAIN: &[u8] = b"CodeSwitchOS\0publisher-runtime-policy\0v1\0";
const MAX_VALIDITY_MS: u64 = 31 * 24 * 60 * 60 * 1000;

/// A native release trust anchor. No Deserialize and no IPC registration API.
#[derive(Debug)]
pub struct NativePolicyKey {
    pub id: &'static str,
    pub ed25519: [u8; 32],
}
#[derive(Debug, Clone, Copy)]
pub struct NativePolicyTrust {
    keys: &'static [NativePolicyKey],
}
impl NativePolicyTrust {
    /// Native composition only. The application constructor always uses its
    /// fixed production keyring; an imported document cannot choose this value.
    pub const fn pinned(keys: &'static [NativePolicyKey]) -> Self {
        Self { keys }
    }
    pub fn is_provisioned(self) -> bool {
        !self.keys.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyAuthMode {
    ProviderSubscription,
    ApiOrCloud,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimePermission {
    pub provider: ProviderKind,
    pub runtime_version: String,
    pub authentication: PolicyAuthMode,
}

/// V1 canonical encoding is serde's compact UTF-8 serialization of these
/// fixed-order structs (no maps, floats or optional fields). Sources are sorted
/// by UTF-8 string bytes; permissions by compact JSON bytes. This is a schema
/// specific format, not a claim of RFC 8785 compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimePolicyPayload {
    pub schema: u32,
    pub generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub reviewer: String,
    pub reviewed_on: String,
    pub source_references: Vec<String>,
    pub inference_enabled: bool,
    pub permitted: Vec<RuntimePermission>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedRuntimePolicy {
    pub key_id: String,
    pub payload: RuntimePolicyPayload,
    pub signature_hex: String,
}

pub(super) struct VerifiedPolicy {
    pub envelope: SignedRuntimePolicy,
    pub digest: String,
}
pub(super) fn refusal(reason: &str) -> Error {
    Error::Permission(format!("New inference is unavailable: {reason}. History, export and original Stop remain available."))
}
fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
pub(super) fn signing_bytes(payload: &RuntimePolicyPayload) -> Result<Vec<u8>> {
    if payload.schema != 1
        || payload.generation == 0
        || payload.issued_at_ms == 0
        || payload.expires_at_ms <= payload.issued_at_ms
        || payload.expires_at_ms - payload.issued_at_ms > MAX_VALIDITY_MS
        || !bounded(&payload.reviewer, 256)
        || chrono::NaiveDate::parse_from_str(&payload.reviewed_on, "%Y-%m-%d").is_err()
        || payload.reviewed_on.len() != 10
        || payload.source_references.is_empty()
        || payload.source_references.len() > 32
        || payload.permitted.len() > 64
        || payload
            .source_references
            .iter()
            .any(|s| !bounded(s, 2048) || !s.starts_with("https://"))
        || payload.source_references.windows(2).any(|p| p[0] >= p[1])
        || payload
            .permitted
            .iter()
            .any(|p| !bounded(&p.runtime_version, 128))
    {
        return Err(refusal(
            "the signed runtime policy format is unsupported or exceeds its bounds",
        ));
    }
    let permissions: Vec<Vec<u8>> = payload
        .permitted
        .iter()
        .map(serde_json::to_vec)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| refusal("the signed runtime policy cannot be encoded"))?;
    if permissions.windows(2).any(|p| p[0] >= p[1]) {
        return Err(refusal(
            "signed runtime permissions must be canonical and distinct",
        ));
    }
    let mut bytes = DOMAIN.to_vec();
    bytes.extend(
        serde_json::to_vec(payload)
            .map_err(|_| refusal("the signed runtime policy cannot be encoded"))?,
    );
    if bytes.len() > MAX_ENVELOPE_BYTES / 2 {
        return Err(refusal("the signed runtime policy payload is too large"));
    }
    Ok(bytes)
}

pub(super) fn verify(bytes: &[u8], trust: NativePolicyTrust) -> Result<VerifiedPolicy> {
    if bytes.is_empty() || bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(refusal(
            "the signed runtime policy document exceeds its bounds",
        ));
    }
    let envelope: SignedRuntimePolicy = serde_json::from_slice(bytes)
        .map_err(|_| refusal("the signed runtime policy document is malformed"))?;
    let message = signing_bytes(&envelope.payload)?;
    trust.verify_domain_signature(&envelope.key_id, &envelope.signature_hex, &message)?;
    let digest = format!("{:x}", Sha256::digest(&message));
    Ok(VerifiedPolicy { envelope, digest })
}

impl NativePolicyTrust {
    /// Internal native domain owners only; IPC/documents cannot nominate trust.
    pub(crate) fn verify_domain_signature(
        self,
        key_id: &str,
        signature_hex: &str,
        message: &[u8],
    ) -> Result<()> {
        if !bounded(key_id, 128) || self.keys.len() > 8 {
            return Err(refusal("the publisher trust configuration is invalid"));
        }
        let mut matches = self.keys.iter().filter(|k| k.id == key_id);
        let key = matches.next().ok_or_else(|| {
            refusal("the publisher signature is not trusted by this application release")
        })?;
        if matches.next().is_some() {
            return Err(refusal("the publisher key identity is ambiguous"));
        }
        let public = VerifyingKey::from_bytes(&key.ed25519)
            .map_err(|_| refusal("the pinned publisher key is invalid"))?;
        if public.is_weak() {
            return Err(refusal("the pinned publisher key is weak"));
        }
        let hex = signature_hex.as_bytes();
        if hex.len() != 128
            || hex
                .iter()
                .any(|b| !b.is_ascii_hexdigit() || b.is_ascii_uppercase())
        {
            return Err(refusal("the publisher signature encoding is invalid"));
        }
        let mut signature = [0; 64];
        for (index, byte) in signature.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&signature_hex[index * 2..index * 2 + 2], 16)
                .map_err(|_| refusal("the publisher signature encoding is invalid"))?;
        }
        public
            .verify_strict(message, &Signature::from_bytes(&signature))
            .map_err(|_| refusal("the publisher signature could not be verified"))
    }
}

impl VerifiedPolicy {
    pub fn current(&self, now: u64) -> Result<()> {
        if self.envelope.payload.issued_at_ms > now {
            return Err(refusal("the signed runtime policy is not valid yet"));
        }
        if self.envelope.payload.expires_at_ms <= now {
            return Err(refusal("the signed runtime policy has expired"));
        }
        Ok(())
    }
    pub fn permits(
        &self,
        provider: ProviderKind,
        version: &str,
        auth: PolicyAuthMode,
        now: u64,
    ) -> Result<()> {
        self.current(now)?;
        if !self.envelope.payload.inference_enabled {
            return Err(refusal(
                "new inference is disabled by the signed runtime policy",
            ));
        }
        if !self.envelope.payload.permitted.iter().any(|p| {
            p.provider == provider && p.runtime_version == version && p.authentication == auth
        }) {
            return Err(refusal("this exact provider, runtime and authentication combination is not permitted by the signed runtime policy"));
        }
        Ok(())
    }
}
