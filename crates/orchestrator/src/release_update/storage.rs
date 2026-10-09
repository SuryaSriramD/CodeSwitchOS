use super::{
    persist, planning, refusal, signature, AuthenticatedBackupObservation, NativeInstallation,
    NativeReleaseTrust, ReleaseChannel, SignedReleaseManifest, UpdatePlan,
    PRODUCTION_RELEASE_TRUST,
};
use crate::{Error, Result};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent, Store,
};
use serde::{Deserialize, Serialize};
use signature::VerifiedManifest;
use uuid::Uuid;

const KEY: &str = "application.release-manifest.v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseReceipt {
    pub request_id: Uuid,
    pub revision: u64,
    pub generation: u64,
    pub digest: String,
    pub channel: ReleaseChannel,
    pub release_sequence: u64,
    pub accepted_at_ms: u64,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    receipt: ReleaseReceipt,
    envelope: SignedReleaseManifest,
}
fn ownership() -> InventoryOwnership {
    InventoryOwnership {
        application: true,
        projects: vec![],
    }
}
fn command(id: Uuid) -> String {
    format!("release-manifest:{id}")
}
fn invalid() -> Error {
    refusal("retained release evidence cannot be authenticated; inspect the original receipt")
}
fn decode(
    value: serde_json::Value,
    revision: u64,
    owner: InventoryOwnership,
    trust: NativeReleaseTrust,
) -> Result<(Record, VerifiedManifest)> {
    if owner != ownership() {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(value).map_err(|_| invalid())?;
    let verified = signature::verify(
        &serde_json::to_vec(&record.envelope).map_err(persist)?,
        trust,
    )?;
    let payload = &verified.envelope.payload;
    if record.receipt.request_id.is_nil()
        || record.receipt.revision != revision
        || record.receipt.generation != payload.generation
        || record.receipt.digest != verified.digest
        || record.receipt.channel != payload.channel
        || record.receipt.release_sequence != payload.release_sequence
        || record.receipt.accepted_at_ms < payload.issued_at_ms
        || record.receipt.accepted_at_ms >= payload.expires_at_ms
    {
        return Err(invalid());
    }
    Ok((record, verified))
}
fn load(store: &Store, trust: NativeReleaseTrust) -> Result<Option<(Record, VerifiedManifest)>> {
    store
        .authenticated_latest_projection(KEY)
        .map_err(persist)?
        .map(|proof| {
            let decoded = decode(
                proof.projection,
                proof.result.revision,
                proof.ownership,
                trust,
            )?;
            if proof.command_id != command(decoded.0.receipt.request_id) {
                return Err(invalid());
            }
            Ok(decoded)
        })
        .transpose()
}
fn original(
    store: &Store,
    trust: NativeReleaseTrust,
    id: Uuid,
) -> Result<Option<(Record, VerifiedManifest)>> {
    store
        .authenticated_command_projection(KEY, &command(id))
        .map_err(persist)?
        .map(|proof| {
            let decoded = decode(
                proof.projection,
                proof.result.revision,
                proof.ownership,
                trust,
            )?;
            if decoded.0.receipt.request_id != id {
                return Err(invalid());
            }
            Ok(decoded)
        })
        .transpose()
}

/// Only persists inert metadata, using the native Store's application-owned
/// authenticated inventory. There is no IPC registration or install callback.
pub struct ReleaseUpdateService<'a> {
    pub(super) store: &'a Store,
    pub(super) trust: NativeReleaseTrust,
    pub(super) installed: NativeInstallation,
}

pub(super) fn original_manifest(
    store: &Store,
    trust: NativeReleaseTrust,
    receipt: &ReleaseReceipt,
) -> Result<VerifiedManifest> {
    let (record, verified) = original(store, trust, receipt.request_id)?.ok_or_else(invalid)?;
    if record.receipt != *receipt {
        return Err(invalid());
    }
    Ok(verified)
}

/// Caller retains the dispatch guard through the later bounded file effect.
pub(super) fn current_for_staging(
    service: &ReleaseUpdateService<'_>,
    expected: &ReleaseReceipt,
) -> Result<()> {
    let (record, verified) = load(service.store, service.trust)?.ok_or_else(invalid)?;
    if record.receipt != *expected {
        return Err(refusal("the original staging release is no longer current"));
    }
    let plan = planning::plan(
        &verified.envelope.payload,
        record.receipt,
        &service.installed,
        None,
    )?;
    if plan.eligibility != super::Eligibility::MetadataEligible {
        return Err(refusal(
            "this installation is not eligible to stage the release",
        ));
    }
    verified.current(super::now())
}
impl<'a> ReleaseUpdateService<'a> {
    pub fn new(store: &'a Store, installed: NativeInstallation) -> Self {
        Self::with_native_trust(store, installed, PRODUCTION_RELEASE_TRUST)
    }
    /// Native composition for a separately provisioned release publisher.
    /// Runtime-policy trust objects cannot be supplied to this interface.
    pub fn with_native_trust(
        store: &'a Store,
        installed: NativeInstallation,
        trust: NativeReleaseTrust,
    ) -> Self {
        Self {
            store,
            trust,
            installed,
        }
    }
    pub fn readiness_reason(&self) -> Option<String> {
        if !self.trust.is_provisioned() {
            return Some(
                "This application has no provisioned release publisher trust keys.".into(),
            );
        }
        self.installed
            .validate()
            .err()
            .map(|error| error.to_string())
    }
    pub fn accept_manifest(&self, request_id: Uuid, document: &[u8]) -> Result<ReleaseReceipt> {
        self.accept_with_clock(request_id, document, super::now)
    }
    fn accept_with_clock(
        &self,
        request_id: Uuid,
        document: &[u8],
        clock: impl Fn() -> u64,
    ) -> Result<ReleaseReceipt> {
        if request_id.is_nil() {
            return Err(refusal("an original release request UUID is required"));
        }
        let verified = signature::verify(document, self.trust)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        if let Some((saved, _)) = original(self.store, self.trust, request_id)? {
            if saved.envelope != verified.envelope {
                return Err(refusal(
                    "the original release UUID identifies a different manifest",
                ));
            }
            return Ok(saved.receipt);
        }
        let payload = &verified.envelope.payload;
        planning::validate_candidate(payload, &self.installed)?;
        let prior = load(self.store, self.trust)?;
        let revision = prior
            .as_ref()
            .map_or(0, |(record, _)| record.receipt.revision);
        if let Some((_, previous)) = &prior {
            let old = &previous.envelope.payload;
            if payload.generation <= old.generation
                || payload.channel != old.channel
                || payload.artifact.platform != old.artifact.platform
                || payload.release_sequence < old.release_sequence
                || payload.version < old.version
                || (payload.release_sequence == old.release_sequence
                    && (payload.version != old.version || payload.artifact != old.artifact))
            {
                return Err(refusal("release generation must advance without downgrade, channel change or same-build replacement"));
            }
        }
        // Read the clock after waiting for the dispatch gate and reading the
        // original/current receipts, rather than reusing a pre-lock timestamp.
        let now = clock();
        verified.current(now)?;
        let receipt = ReleaseReceipt {
            request_id,
            revision: revision.checked_add(1).ok_or_else(invalid)?,
            generation: payload.generation,
            digest: verified.digest,
            channel: payload.channel,
            release_sequence: payload.release_sequence,
            accepted_at_ms: now,
        };
        let record = Record {
            receipt: receipt.clone(),
            envelope: verified.envelope,
        };
        let attribution = InventoryAttribution {
            ownership: ownership(),
            resources: vec![],
        };
        let inventory = CommitInventory {
            primary: attribution.clone(),
            companions: Default::default(),
            command: attribution.clone(),
            events: vec![attribution],
        };
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                KEY,
                revision,
                &command(request_id),
                &serde_json::to_value(record).map_err(persist)?,
                &[NewEvent::new(
                    "application",
                    "releaseManifestAccepted",
                    serde_json::to_value(&receipt).map_err(persist)?,
                )],
                &[],
                &[],
                &inventory,
            )
            .map_err(persist)?;
        Ok(receipt)
    }
    /// Exact original history remains inspectable after expiry/newer metadata.
    /// Returning it does not make that old release current or installable.
    pub fn inspect_original(&self, request_id: Uuid) -> Result<Option<ReleaseReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        original(self.store, self.trust, request_id)
            .map(|value| value.map(|(record, _)| record.receipt))
    }
    pub fn plan(&self, backup: Option<&AuthenticatedBackupObservation>) -> Result<UpdatePlan> {
        self.plan_with_clock(backup, super::now)
    }
    fn plan_with_clock(
        &self,
        backup: Option<&AuthenticatedBackupObservation>,
        clock: impl Fn() -> u64,
    ) -> Result<UpdatePlan> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.plan_with_dispatch(&gate, backup, clock)
    }
    /// Inert planning under an already held original guard. A production live
    /// installed/enrollment join must revalidate its own owners around this read.
    pub(super) fn plan_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        backup: Option<&AuthenticatedBackupObservation>,
        clock: impl Fn() -> u64,
    ) -> Result<UpdatePlan> {
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        let (record, verified) = load(self.store, self.trust)?
            .ok_or_else(|| refusal("no authenticated release manifest has been accepted"))?;
        let plan = planning::plan(
            &verified.envelope.payload,
            record.receipt,
            &self.installed,
            backup,
        )?;
        verified.current(clock())?;
        self.store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        Ok(plan)
    }
}

#[cfg(test)]
pub(super) fn accept_at(
    service: &ReleaseUpdateService<'_>,
    id: Uuid,
    document: &[u8],
    now: u64,
) -> Result<ReleaseReceipt> {
    service.accept_with_clock(id, document, || now)
}
#[cfg(test)]
pub(super) fn plan_at(service: &ReleaseUpdateService<'_>, now: u64) -> Result<UpdatePlan> {
    service.plan_with_clock(None, || now)
}
