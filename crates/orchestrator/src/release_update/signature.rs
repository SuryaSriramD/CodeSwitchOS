use super::refusal;
use crate::Result;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) const DOMAIN: &[u8] = b"CodeSwitchOS\0publisher-release-manifest\0v1\0";
const DOMAIN_V2: &[u8] = b"CodeSwitchOS\0publisher-release-manifest\0v2\0";
const MAX_DOCUMENT: usize = 32 * 1024;
const MAX_VALIDITY_MS: u64 = 31 * 24 * 60 * 60 * 1000;

#[derive(Debug)]
pub struct NativeReleaseKey {
    pub id: &'static str,
    pub ed25519: [u8; 32],
}
/// Native-only composition. A document/IPC payload cannot nominate keys.
#[derive(Debug, Clone, Copy)]
pub struct NativeReleaseTrust {
    keys: &'static [NativeReleaseKey],
}
impl NativeReleaseTrust {
    pub const fn pinned(keys: &'static [NativeReleaseKey]) -> Self {
        Self { keys }
    }
    pub fn is_provisioned(self) -> bool {
        !self.keys.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    LocalBeta,
    Stable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleasePlatform {
    MacosAarch64,
    MacosX86_64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    MacosAppTarGz,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaCompatibility {
    pub reads_min: u64,
    pub reads_max: u64,
    pub writes: u64,
}
impl SchemaCompatibility {
    pub(super) fn reads(self, schema: u64) -> bool {
        self.reads_min <= schema && schema <= self.reads_max
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseArtifact {
    pub platform: ReleasePlatform,
    pub format: ArtifactFormat,
    pub minimum_macos: ReleaseVersion,
    pub sha256: String,
    pub size_bytes: u64,
    pub data_schema: SchemaCompatibility,
    /// A provenance reference, not proof that recorded qualification passed.
    pub source_evidence_sha256: String,
}
/// Canonical bytes are the version's domain + compact serde JSON in this field
/// order. The absent v2 locator is skipped to preserve exact v1 signed bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseManifest {
    pub schema: u32,
    pub generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub channel: ReleaseChannel,
    pub release_sequence: u64,
    pub version: ReleaseVersion,
    pub artifact: ReleaseArtifact,
    pub rollout_salt: String,
    pub rollout_basis_points: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<super::download_policy::GitHubReleaseAsset>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedReleaseManifest {
    pub key_id: String,
    pub payload: ReleaseManifest,
    pub signature_hex: String,
}
pub(super) struct VerifiedManifest {
    pub envelope: SignedReleaseManifest,
    pub digest: String,
}
fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(super) fn signing_bytes(payload: &ReleaseManifest) -> Result<Vec<u8>> {
    let artifact = &payload.artifact;
    let schema = artifact.data_schema;
    let domain = match (payload.schema, &payload.download) {
        (1, None) => DOMAIN,
        (2, Some(locator)) => {
            locator.validate()?;
            DOMAIN_V2
        }
        _ => {
            return Err(refusal(
                "release manifest format and download locator differ",
            ))
        }
    };
    if payload.generation == 0
        || payload.release_sequence == 0
        || payload.issued_at_ms == 0
        || payload.expires_at_ms <= payload.issued_at_ms
        || payload.expires_at_ms - payload.issued_at_ms > MAX_VALIDITY_MS
        || payload.rollout_basis_points > 10_000
        || !hex(&payload.rollout_salt, 64)
        || !hex(&artifact.sha256, 64)
        || !hex(&artifact.source_evidence_sha256, 64)
        || artifact.size_bytes == 0
        || artifact.size_bytes > 8 * 1024 * 1024 * 1024
        || artifact.minimum_macos.major < 14
        || schema.reads_min == 0
        || schema.reads_min > schema.writes
        || schema.writes > schema.reads_max
    {
        return Err(refusal(
            "release metadata is unsupported or exceeds its bounds",
        ));
    }
    let mut bytes = domain.to_vec();
    bytes.extend(serde_json::to_vec(payload).map_err(super::persist)?);
    if bytes.len() > MAX_DOCUMENT / 2 {
        return Err(refusal("release metadata exceeds its canonical size bound"));
    }
    Ok(bytes)
}
pub(super) fn verify(document: &[u8], trust: NativeReleaseTrust) -> Result<VerifiedManifest> {
    if document.is_empty() || document.len() > MAX_DOCUMENT {
        return Err(refusal("release document exceeds its size bound"));
    }
    let envelope: SignedReleaseManifest =
        serde_json::from_slice(document).map_err(|_| refusal("release document is malformed"))?;
    if envelope.payload.schema == 1 {
        let shape: serde_json::Value = serde_json::from_slice(document)
            .map_err(|_| refusal("release document is malformed"))?;
        if shape
            .get("payload")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|payload| payload.contains_key("download"))
        {
            return Err(refusal(
                "manifest format 1 cannot contain a download locator",
            ));
        }
    }
    if trust.keys.len() > 8
        || envelope.key_id.is_empty()
        || envelope.key_id.len() > 128
        || envelope.key_id.chars().any(char::is_control)
    {
        return Err(refusal("release key configuration is invalid"));
    }
    let mut matches = trust.keys.iter().filter(|k| k.id == envelope.key_id);
    let key = matches
        .next()
        .ok_or_else(|| refusal("no pinned release key trusts this document"))?;
    if matches.next().is_some() {
        return Err(refusal("release key identity is ambiguous"));
    }
    let key =
        VerifyingKey::from_bytes(&key.ed25519).map_err(|_| refusal("release key is invalid"))?;
    if key.is_weak() || !hex(&envelope.signature_hex, 128) {
        return Err(refusal("release key or signature encoding is invalid"));
    }
    let mut signature = [0; 64];
    for (index, byte) in signature.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&envelope.signature_hex[index * 2..index * 2 + 2], 16)
            .map_err(|_| refusal("release signature encoding is invalid"))?;
    }
    let bytes = signing_bytes(&envelope.payload)?;
    key.verify_strict(&bytes, &Signature::from_bytes(&signature))
        .map_err(|_| refusal("release signature could not be verified"))?;
    Ok(VerifiedManifest {
        envelope,
        digest: format!("{:x}", Sha256::digest(bytes)),
    })
}
impl VerifiedManifest {
    pub fn current(&self, now: u64) -> Result<()> {
        if self.envelope.payload.issued_at_ms > now || self.envelope.payload.expires_at_ms <= now {
            return Err(refusal("release metadata is not currently valid"));
        }
        Ok(())
    }
}
