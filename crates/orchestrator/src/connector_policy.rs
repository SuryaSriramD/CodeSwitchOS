//! Signed publisher restrictions for external connectors. This is an additional
//! denial boundary; it grants no project, credential, beta or execution authority.
use crate::{runtime_policy::NativePolicyTrust, service::CoordinatorService, Error, Result};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, ProjectionGuard,
    Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const KEY: &str = "application.signed-connector-policy.v1";
const DOMAIN: &[u8] = b"CodeSwitchOS\0publisher-connector-policy\0v1\0";
const MAX_BYTES: usize = 64 * 1024;
const MAX_VALIDITY_MS: u64 = 31 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorPermission {
    pub adapter: String,
    pub adapter_digest: String,
    /// Exact endpoint of the native adapter. A policy cannot add a redirect,
    /// override native routing, or promote an unknown remote tool to a write.
    pub endpoint: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorPolicyPayload {
    pub schema: u32,
    pub generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub reviewer: String,
    pub reviewed_on: String,
    pub source_references: Vec<String>,
    pub connections_enabled: bool,
    pub permitted: Vec<ConnectorPermission>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedConnectorPolicy {
    pub key_id: String,
    pub payload: ConnectorPolicyPayload,
    pub signature_hex: String,
}
/// Frozen historical identity, not a live grant or proof of local-beta exit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorPolicyBinding {
    pub generation: u64,
    pub digest: String,
    pub revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorPolicyReceipt {
    pub request_id: Uuid,
    pub binding: ConnectorPolicyBinding,
    pub installed_at_ms: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    receipt: ConnectorPolicyReceipt,
    envelope: SignedConnectorPolicy,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorPolicyReadiness {
    pub publisher_keys_provisioned: bool,
    pub connections_enabled: bool,
    pub binding: Option<ConnectorPolicyBinding>,
    pub reason: Option<String>,
}
struct Verified {
    envelope: SignedConnectorPolicy,
    digest: String,
}
fn refusal() -> Error {
    Error::Permission("The signed connector policy does not permit this connection. Saved history and cancellation remain available.".into())
}
fn unavailable(_: impl std::fmt::Display) -> Error {
    Error::Persistence("The original connector policy could not be authenticated.".into())
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn bounded(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn command(id: Uuid) -> String {
    format!("connector-policy:{id}")
}
fn ownership() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn inventory() -> CommitInventory {
    let owner = InventoryAttribution {
        ownership: ownership(),
        resources: vec![],
    };
    CommitInventory {
        primary: owner.clone(),
        command: owner,
        companions: Default::default(),
        events: vec![],
    }
}
fn signing_bytes(p: &ConnectorPolicyPayload) -> Result<Vec<u8>> {
    if p.schema != 1
        || p.generation == 0
        || p.issued_at_ms == 0
        || p.expires_at_ms <= p.issued_at_ms
        || p.expires_at_ms - p.issued_at_ms > MAX_VALIDITY_MS
        || !bounded(&p.reviewer, 256)
        || p.reviewed_on.len() != 10
        || chrono::NaiveDate::parse_from_str(&p.reviewed_on, "%Y-%m-%d").is_err()
        || p.source_references.is_empty()
        || p.source_references.len() > 32
        || p.permitted.len() > 64
        || p.source_references
            .iter()
            .any(|s| !bounded(s, 2048) || !s.starts_with("https://"))
        || p.source_references.windows(2).any(|w| w[0] >= w[1])
        || p.permitted.iter().any(|v| {
            !bounded(&v.adapter, 128)
                || !v
                    .adapter
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !hash(&v.adapter_digest)
                || !bounded(&v.endpoint, 2048)
                || !v.endpoint.starts_with("https://")
        })
    {
        return Err(refusal());
    }
    // Fixed field order and compact JSON, matching the existing runtime policy
    // format. Distinct, sorted permission encodings; no maps/floats are signed.
    let permissions: Vec<Vec<u8>> = p
        .permitted
        .iter()
        .map(serde_json::to_vec)
        .collect::<std::result::Result<_, _>>()
        .map_err(unavailable)?;
    if permissions.windows(2).any(|w| w[0] >= w[1]) {
        return Err(refusal());
    }
    let mut bytes = DOMAIN.to_vec();
    bytes.extend(serde_json::to_vec(p).map_err(unavailable)?);
    if bytes.len() > MAX_BYTES / 2 {
        return Err(refusal());
    }
    Ok(bytes)
}
fn verify(bytes: &[u8], trust: NativePolicyTrust) -> Result<Verified> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(refusal());
    }
    let envelope: SignedConnectorPolicy = serde_json::from_slice(bytes).map_err(unavailable)?;
    let bytes = signing_bytes(&envelope.payload)?;
    trust
        .verify_domain_signature(&envelope.key_id, &envelope.signature_hex, &bytes)
        .map_err(|_| refusal())?;
    Ok(Verified {
        envelope,
        digest: format!("{:x}", Sha256::digest(&bytes)),
    })
}
impl Verified {
    fn current(&self, now: u64) -> Result<()> {
        let p = &self.envelope.payload;
        if p.issued_at_ms > now || p.expires_at_ms <= now {
            return Err(refusal());
        }
        Ok(())
    }
    fn permits(&self, adapter: &str, adapter_digest: &str, endpoint: &str, now: u64) -> Result<()> {
        self.current(now)?;
        let p = &self.envelope.payload;
        if !p.connections_enabled
            || !p.permitted.iter().any(|v| {
                v.adapter == adapter && v.adapter_digest == adapter_digest && v.endpoint == endpoint
            })
        {
            return Err(refusal());
        }
        Ok(())
    }
}
fn decode(
    value: serde_json::Value,
    revision: u64,
    owner: InventoryOwnership,
    trust: NativePolicyTrust,
) -> Result<(Record, Verified)> {
    if owner != ownership() {
        return Err(refusal());
    }
    let record: Record = serde_json::from_value(value).map_err(unavailable)?;
    let verified = verify(
        &serde_json::to_vec(&record.envelope).map_err(unavailable)?,
        trust,
    )?;
    if record.receipt.request_id.is_nil()
        || record.receipt.binding.revision != revision
        || record.receipt.binding.digest != verified.digest
        || record.receipt.binding.generation != verified.envelope.payload.generation
    {
        return Err(refusal());
    }
    Ok((record, verified))
}
fn authenticate_original(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    original: &str,
    revision: u64,
    projection: &serde_json::Value,
) -> Result<()> {
    store
        .observe_inventoried_commit_with_dispatch(
            dispatch,
            KEY,
            revision.checked_sub(1).ok_or_else(refusal)?,
            original,
            projection,
            &[],
            &[],
            &inventory(),
        )
        .map_err(unavailable)?;
    Ok(())
}
fn load(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    trust: NativePolicyTrust,
) -> Result<Option<(Record, Verified)>> {
    store
        .validate_dispatch_guard(dispatch)
        .map_err(unavailable)?;
    store
        .authenticated_latest_projection(KEY)
        .map_err(unavailable)?
        .map(|proof| {
            authenticate_original(
                store,
                dispatch,
                &proof.command_id,
                proof.result.revision,
                &proof.projection,
            )?;
            let (record, verified) = decode(
                proof.projection,
                proof.result.revision,
                proof.ownership,
                trust,
            )?;
            if proof.command_id != command(record.receipt.request_id) {
                return Err(refusal());
            }
            Ok((record, verified))
        })
        .transpose()
}
impl CoordinatorService {
    /// Native publisher-policy installation. No IPC import or trust-key entry.
    /// Unknown writes can only inspect/recover this original exact signed doc.
    pub fn install_connector_policy(
        &self,
        original: Uuid,
        document: &[u8],
    ) -> Result<ConnectorPolicyReceipt> {
        self.install_connector_policy_observed(original, document, || Ok(()))
    }
    fn install_connector_policy_observed(
        &self,
        original: Uuid,
        document: &[u8],
        after_commit: impl FnOnce() -> Result<()>,
    ) -> Result<ConnectorPolicyReceipt> {
        if original.is_nil() {
            return Err(refusal());
        }
        let verified = verify(document, self.runtime_policy_trust)?;
        let gate = self.store.dispatch_guard().map_err(unavailable)?;
        if let Some(prior) = self
            .store
            .authenticated_command_projection(KEY, &command(original))
            .map_err(unavailable)?
        {
            authenticate_original(
                &self.store,
                &gate,
                &command(original),
                prior.result.revision,
                &prior.projection,
            )?;
            let (record, _) = decode(
                prior.projection,
                prior.result.revision,
                prior.ownership,
                self.runtime_policy_trust,
            )?;
            if record.receipt.request_id != original || record.envelope != verified.envelope {
                return Err(refusal());
            }
            return Ok(record.receipt);
        }
        verified.current(now())?;
        let previous = load(&self.store, &gate, self.runtime_policy_trust)?;
        if previous.as_ref().is_some_and(|(r, _)| {
            r.receipt.binding.generation >= verified.envelope.payload.generation
        }) {
            return Err(refusal());
        }
        let revision = previous
            .as_ref()
            .map_or(0, |(r, _)| r.receipt.binding.revision);
        let receipt = ConnectorPolicyReceipt {
            request_id: original,
            binding: ConnectorPolicyBinding {
                generation: verified.envelope.payload.generation,
                digest: verified.digest,
                revision: revision.checked_add(1).ok_or_else(refusal)?,
            },
            installed_at_ms: now(),
        };
        let record = Record {
            receipt: receipt.clone(),
            envelope: verified.envelope,
        };
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                KEY,
                revision,
                &command(original),
                &serde_json::to_value(record).map_err(unavailable)?,
                &[],
                &[],
                &[],
                &inventory(),
            )
            .map_err(unavailable)?;
        after_commit()?;
        Ok(receipt)
    }
    /// Informational only: an enabled restriction still grants no project access.
    pub fn connector_policy_readiness(&self) -> ConnectorPolicyReadiness {
        let mut result = ConnectorPolicyReadiness {
            publisher_keys_provisioned: self.runtime_policy_trust.is_provisioned(),
            connections_enabled: false,
            binding: None,
            reason: None,
        };
        let observed = self
            .store
            .dispatch_guard()
            .map_err(unavailable)
            .and_then(|gate| load(&self.store, &gate, self.runtime_policy_trust));
        if let Ok(Some((record, verified))) = observed {
            result.binding = Some(record.receipt.binding);
            result.connections_enabled = verified.current(now()).is_ok()
                && verified.envelope.payload.connections_enabled
                && !verified.envelope.payload.permitted.is_empty();
        }
        if !result.connections_enabled {
            result.reason=Some("A current trusted connector policy is required. Existing history and cancellation remain available.".into());
        }
        result
    }
    /// Binds only this extra restriction beneath the real original dispatch gate.
    /// Callers still need actual beta, account, project/run and publication grants.
    pub fn bind_connector_policy(
        &self,
        gate: &DispatchGuard<'_>,
        adapter: &str,
        adapter_digest: &str,
        endpoint: &str,
    ) -> Result<(ConnectorPolicyBinding, ProjectionGuard)> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(unavailable)?;
        let (record, verified) =
            load(&self.store, gate, self.runtime_policy_trust)?.ok_or_else(refusal)?;
        verified.permits(adapter, adapter_digest, endpoint, now())?;
        Ok((
            record.receipt.binding.clone(),
            ProjectionGuard {
                key: KEY.into(),
                expected_revision: record.receipt.binding.revision,
            },
        ))
    }
    pub fn recheck_connector_policy(
        &self,
        gate: &DispatchGuard<'_>,
        original: &ConnectorPolicyBinding,
        adapter: &str,
        adapter_digest: &str,
        endpoint: &str,
    ) -> Result<ProjectionGuard> {
        let (current, guard) =
            self.bind_connector_policy(gate, adapter, adapter_digest, endpoint)?;
        if &current != original {
            return Err(refusal());
        }
        Ok(guard)
    }
}

#[cfg(test)]
#[path = "connector_policy_tests.rs"]
mod tests;
