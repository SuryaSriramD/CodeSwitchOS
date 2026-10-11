use super::{
    signature::{self, VerifiedPolicy},
    NativePolicyTrust, PolicyAuthMode, SignedRuntimePolicy,
};
use crate::{service::CoordinatorService, Error, Result};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent, Store,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const KEY: &str = "application.signed-runtime-policy.v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyBinding {
    pub generation: u64,
    pub digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub binding: PolicyBinding,
    pub installed_at_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    receipt: PolicyReceipt,
    envelope: SignedRuntimePolicy,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyReadiness {
    pub publisher_keys_provisioned: bool,
    pub inference_enabled: bool,
    pub binding: Option<PolicyBinding>,
    pub reason: Option<String>,
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn invalid() -> Error {
    signature::refusal(
        "the saved signed runtime policy cannot be authenticated; inspect its original records",
    )
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn ownership() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn command(id: Uuid) -> String {
    format!("runtime-policy:{id}")
}
fn decode(
    value: serde_json::Value,
    revision: u64,
    owner: InventoryOwnership,
    trust: NativePolicyTrust,
) -> Result<(Record, VerifiedPolicy)> {
    if owner != ownership() {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(value).map_err(|_| invalid())?;
    let verified = signature::verify(
        &serde_json::to_vec(&record.envelope).map_err(persist)?,
        trust,
    )?;
    if record.receipt.request_id.is_nil()
        || record.receipt.revision != revision
        || record.receipt.binding.generation != verified.envelope.payload.generation
        || record.receipt.binding.digest != verified.digest
    {
        return Err(invalid());
    }
    Ok((record, verified))
}
fn inventory() -> CommitInventory {
    let attribution = InventoryAttribution {
        ownership: ownership(),
        resources: vec![],
    };
    CommitInventory {
        primary: attribution.clone(),
        companions: Default::default(),
        command: attribution.clone(),
        events: vec![attribution],
    }
}
fn original_event(receipt: &PolicyReceipt) -> Result<NewEvent> {
    Ok(NewEvent::new(
        "application",
        "signedRuntimePolicyInstalled",
        serde_json::to_value(receipt).map_err(persist)?,
    ))
}
fn authenticate_original(
    store: &Store,
    gate: &DispatchGuard<'_>,
    original: &str,
    revision: u64,
    projection: &serde_json::Value,
    record: &Record,
) -> Result<()> {
    store
        .observe_inventoried_commit_with_dispatch(
            gate,
            KEY,
            revision.checked_sub(1).ok_or_else(invalid)?,
            original,
            projection,
            &[original_event(&record.receipt)?],
            &[],
            &inventory(),
        )
        .map_err(persist)?;
    Ok(())
}
fn load(
    store: &Store,
    gate: &DispatchGuard<'_>,
    trust: NativePolicyTrust,
) -> Result<Option<(Record, VerifiedPolicy)>> {
    store.validate_dispatch_guard(gate).map_err(persist)?;
    store
        .authenticated_latest_projection(KEY)
        .map_err(persist)?
        .map(|proof| {
            let (record, verified) = decode(
                proof.projection.clone(),
                proof.result.revision,
                proof.ownership,
                trust,
            )?;
            authenticate_original(
                store,
                gate,
                &proof.command_id,
                proof.result.revision,
                &proof.projection,
                &record,
            )?;
            if proof.command_id != command(record.receipt.request_id) {
                return Err(invalid());
            }
            Ok((record, verified))
        })
        .transpose()
}

/// Called beneath the same dispatch guard as the actual native write. Does not
/// acquire that gate, run a process, or manufacture a profile/transport permit.
pub(crate) fn bind(
    store: &Store,
    gate: &DispatchGuard<'_>,
    trust: NativePolicyTrust,
    provider: ProviderKind,
    runtime: &str,
    auth: PolicyAuthMode,
) -> Result<PolicyBinding> {
    bind_guarded(store, gate, trust, provider, runtime, auth).map(|(binding, _)| binding)
}
pub(crate) fn bind_guarded(
    store: &Store,
    gate: &DispatchGuard<'_>,
    trust: NativePolicyTrust,
    provider: ProviderKind,
    runtime: &str,
    auth: PolicyAuthMode,
) -> Result<(PolicyBinding, codeswitch_storage::ProjectionGuard)> {
    let (record, verified) = load(store, gate, trust)?.ok_or_else(|| {
        signature::refusal("a trusted signed runtime policy has not been installed")
    })?;
    verified.permits(provider, runtime, auth, now())?;
    Ok((
        record.receipt.binding,
        codeswitch_storage::ProjectionGuard {
            key: KEY.into(),
            expected_revision: record.receipt.revision,
        },
    ))
}
pub(crate) fn recheck(
    store: &Store,
    gate: &DispatchGuard<'_>,
    trust: NativePolicyTrust,
    expected: Option<&PolicyBinding>,
    provider: ProviderKind,
    runtime: &str,
    auth: PolicyAuthMode,
) -> Result<()> {
    let expected = expected.ok_or_else(|| {
        signature::refusal("this original admission has no signed runtime policy binding")
    })?;
    if bind(store, gate, trust, provider, runtime, auth)? != *expected {
        return Err(signature::refusal(
            "the signed runtime policy changed after this request was prepared",
        ));
    }
    Ok(())
}

impl CoordinatorService {
    /// Trusted native policy installation, deliberately absent from the IPC
    /// registry. The document carries a key ID, never a nominated trust anchor.
    /// An expired original receipt remains inspectable; it grants no new input.
    pub fn install_runtime_policy(
        &self,
        request_id: Uuid,
        document: &[u8],
    ) -> Result<PolicyReceipt> {
        install(&self.store, self.runtime_policy_trust, request_id, document)
    }

    /// Informational readiness. No policy, untrusted history and expired policy
    /// all deny new inference without preventing historical reads or Stop.
    pub fn runtime_policy_readiness(&self) -> PolicyReadiness {
        let mut status = PolicyReadiness {
            publisher_keys_provisioned: self.runtime_policy_trust.is_provisioned(),
            inference_enabled: false,
            binding: None,
            reason: None,
        };
        if !status.publisher_keys_provisioned {
            status.reason = Some("This application release has no provisioned publisher policy trust keys. New inference is unavailable.".into());
            return status;
        }
        match self.store.dispatch_guard().map_err(persist).and_then(|gate| load(&self.store, &gate, self.runtime_policy_trust)) {
            Ok(Some((record, verified))) => {
                status.binding = Some(record.receipt.binding);
                match verified.current(now()) {
                    Err(error) => status.reason = Some(error.to_string()),
                    Ok(()) => {
                        status.inference_enabled = verified.envelope.payload.inference_enabled && !verified.envelope.payload.permitted.is_empty();
                        if !status.inference_enabled { status.reason = Some("New inference is disabled by the signed runtime policy.".into()); }
                    }
                }
            }
            Ok(None) => status.reason = Some("A trusted signed runtime policy has not been installed. New inference is unavailable.".into()),
            Err(error) => status.reason = Some(error.to_string()),
        }
        status
    }
}

pub(crate) fn install(
    store: &Store,
    trust: NativePolicyTrust,
    request_id: Uuid,
    document: &[u8],
) -> Result<PolicyReceipt> {
    if request_id.is_nil() {
        return Err(Error::InvalidInput(
            "Policy installation requires its original request UUID".into(),
        ));
    }
    let verified = signature::verify(document, trust)?;
    let gate = store.dispatch_guard().map_err(persist)?;
    if let Some(original) = store
        .authenticated_command_projection(KEY, &command(request_id))
        .map_err(persist)?
    {
        let (record, _) = decode(
            original.projection.clone(),
            original.result.revision,
            original.ownership,
            trust,
        )?;
        authenticate_original(
            store,
            &gate,
            &command(request_id),
            original.result.revision,
            &original.projection,
            &record,
        )?;
        if record.receipt.request_id != request_id || record.envelope != verified.envelope {
            return Err(Error::InvalidInput(
                "The policy request UUID already identifies a different original document".into(),
            ));
        }
        return Ok(record.receipt);
    }
    verified.current(now())?;
    let prior = load(store, &gate, trust)?;
    let revision = prior.as_ref().map_or(0, |(r, _)| r.receipt.revision);
    if prior
        .as_ref()
        .is_some_and(|(r, _)| r.receipt.binding.generation >= verified.envelope.payload.generation)
    {
        return Err(signature::refusal("the publisher policy generation must advance; rollback and same-generation replacement are refused"));
    }
    let receipt = PolicyReceipt {
        request_id,
        revision: revision.checked_add(1).ok_or_else(invalid)?,
        binding: PolicyBinding {
            generation: verified.envelope.payload.generation,
            digest: verified.digest,
        },
        installed_at_ms: now(),
    };
    let record = Record {
        receipt: receipt.clone(),
        envelope: verified.envelope,
    };
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            KEY,
            revision,
            &command(request_id),
            &serde_json::to_value(record).map_err(persist)?,
            &[original_event(&receipt)?],
            &[],
            &[],
            &inventory(),
        )
        .map_err(persist)?;
    Ok(receipt)
}
