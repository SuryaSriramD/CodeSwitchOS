//! Updates to existing native internal domains. Missing records never create a
//! new domain; first creation awaits the separately versioned origin contract.
use super::*;
use crate::project_activity::{ProjectRun, ProjectRunHandle};
use codeswitch_storage::{
    ordinary_archive::{
        legacy_proposal_domain_id, ArchiveDomainKind, ArchiveDomainView, ArchivePublicationReceipt,
        ArchiveRecordChange, ArchiveTurnView, IndexedTurnRecord, ProtectedRequestRecord,
        RequestIdentity, RequestProvenance,
    },
    BlobRef, DispatchGuard, InventoryOwnership, NativeCommandEvidence, ProjectionGuard,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const MAX_DOMAIN_BYTES: usize = 1024 * 1024;
const MAX_RETAINED_BYTES: usize = 16 * 1024 * 1024;

/// Native call parameters, not IPC ownership proof. The original retained run
/// handle is checked separately; the opaque tool-request suffix is never split
/// again, trimmed, normalized or converted into another UUID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrdinaryHistoryRequestDomain {
    SourceSettlement,
    ParallelProposal { native_request_id: String },
}
impl OrdinaryHistoryRequestDomain {
    fn locator(&self, original: &RequestIdentity) -> Result<(ArchiveDomainKind, Uuid)> {
        original.validate().map_err(persist)?;
        match self {
            Self::SourceSettlement => Ok((ArchiveDomainKind::SourceSettlement, original.turn_id)),
            Self::ParallelProposal { native_request_id } => {
                if native_request_id.is_empty() || native_request_id.len() > 256 {
                    return Err(invalid(
                        "The original native proposal identity is unavailable.",
                    ));
                }
                let key = format!("{}:{native_request_id}", original.turn_id);
                Ok((
                    ArchiveDomainKind::ParallelProposal,
                    legacy_proposal_domain_id(original.project_id, &key).map_err(persist)?,
                ))
            }
        }
    }
}

/// Full exact source supplied to the trusted native desktop DTO validator.
/// Phase and settled fields remain historical observations, never owner proof.
pub struct OrdinaryHistoryDomainUpdateSource {
    pub original: ProtectedRequestRecord,
    pub turn: ArchiveTurnView,
    pub domain: ArchiveDomainView,
    pub run: ProjectRun,
}
/// Arc retains the actual native owners, never reconstructed identifiers. One
/// frozen recipe may be retried, but cannot be rebased to new content or heads.
pub struct PreparedOrdinaryHistoryDomainUpdate {
    service: Arc<CoordinatorService>,
    blobs: Arc<BlobStore>,
    run: Arc<ProjectRunHandle>,
    core: (Uuid, u64),
    publication: Uuid,
    target: OrdinaryHistoryRequestDomain,
    source: OrdinaryHistoryDomainUpdateSource,
    body: Vec<u8>,
    changes: Vec<ArchiveRecordChange>,
    guards: Vec<ProjectionGuard>,
}
impl PreparedOrdinaryHistoryDomainUpdate {
    pub fn publication_id(&self) -> Uuid {
        self.publication
    }
    pub fn original_identity(&self) -> &RequestIdentity {
        &self.source.original.identity
    }
    pub fn domain_id(&self) -> Uuid {
        self.source.domain.record.id
    }
    pub fn retained_body_bytes(&self) -> usize {
        self.source.turn.body.len() + self.source.domain.body.len() + self.body.len()
    }
}
fn ensure(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid(
            "The internal history update differs from its original native records.",
        ))
    }
}
fn required<T>(value: ArchiveRecordRead<T>) -> Result<T> {
    match value {
        ArchiveRecordRead::Present(value) => Ok(value),
        ArchiveRecordRead::RecoveryRequired { .. } => Err(invalid(
            "The original internal history record needs recovery; no new record was created.",
        )),
    }
}
fn reference(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn same_run(a: &ProjectRun, b: &ProjectRun) -> bool {
    a.run_id == b.run_id
        && a.project_id == b.project_id
        && a.conversation_id == b.conversation_id
        && a.working_copy == b.working_copy
        && a.provider == b.provider
        && a.parent_run_id == b.parent_run_id
        && a.task_id == b.task_id
        && a.depends_on == b.depends_on
        && a.parallel_enabled == b.parallel_enabled
}
fn validate_source(
    target: &OrdinaryHistoryRequestDomain,
    source: &OrdinaryHistoryDomainUpdateSource,
) -> Result<()> {
    let identity = &source.original.identity;
    source.original.validate().map_err(persist)?;
    source.turn.record.validate().map_err(persist)?;
    source.domain.record.validate().map_err(persist)?;
    let (kind, id) = target.locator(identity)?;
    ensure(
        matches!(source.original.provenance, RequestProvenance::Live)
            && source.original.publication_digest.is_some()
            && source.turn.record.identity == *identity
            && source.turn.revision > 0
            && reference(&source.turn.body) == source.turn.record.body
            && source.domain.record.project_id == identity.project_id
            && source.domain.record.kind == kind
            && source.domain.record.id == id
            && source.domain.record.legacy_source.is_none()
            && source.domain.revision > 0
            && !source.domain.epoch.is_nil()
            && source.domain.lifecycle_revision <= i64::MAX as u64
            && reference(&source.domain.body) == source.domain.record.body
            && source.run.run_id == identity.turn_id
            && source.run.project_id == identity.project_id
            && source.run.conversation_id == identity.conversation_id.to_string()
            && source.run.working_copy.project_id == identity.project_id
            && !source.run.working_copy.working_copy_id.is_empty()
            && !source.run.working_copy.root_generation.is_empty(),
    )?;
    ensure(
        !matches!(
            target,
            OrdinaryHistoryRequestDomain::ParallelProposal { .. }
        ) || source.run.parallel_enabled,
    )
}
fn body_value(body: &[u8]) -> Result<Value> {
    ensure(!body.is_empty() && body.len() <= MAX_DOMAIN_BYTES)?;
    let value: Value = serde_json::from_slice(body).map_err(persist)?;
    ensure(value.is_object())?;
    Ok(value)
}
fn native_body_binding(
    target: &OrdinaryHistoryRequestDomain,
    source: &OrdinaryHistoryDomainUpdateSource,
    next: &[u8],
) -> Result<()> {
    let old = body_value(&source.domain.body)?;
    let new = body_value(next)?;
    match target {
        OrdinaryHistoryRequestDomain::SourceSettlement => {
            for value in [&old, &new] {
                ensure(
                    value.get("runId").and_then(Value::as_str)
                        == Some(source.original.identity.turn_id.to_string().as_str()),
                )?;
                let copy: crate::working_copy::WorkingCopyBinding = serde_json::from_value(
                    value
                        .get("workingCopy")
                        .cloned()
                        .ok_or_else(|| invalid("The original working copy is unavailable."))?,
                )
                .map_err(persist)?;
                ensure(copy == source.run.working_copy)?;
            }
        }
        OrdinaryHistoryRequestDomain::ParallelProposal { .. } => {
            let digest = old
                .get("digest")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("The original proposal digest is unavailable."))?;
            ensure(
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && new.get("digest") == old.get("digest"),
            )?;
            let old_phase = old.get("phase").and_then(Value::as_str);
            let new_phase = new.get("phase").and_then(Value::as_str);
            ensure(matches!(
                (old_phase, new_phase),
                (Some("preparing"), Some("preparing" | "recorded"))
                    | (Some("recorded"), Some("recorded"))
            ))?;
            let before = old
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("The original proposal children are unavailable."))?;
            let after = new
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("The original proposal children are unavailable."))?;
            ensure((1..=3).contains(&before.len()) && before.len() == after.len())?;
            for (before, after) in before.iter().zip(after) {
                for key in ["id", "command_id", "run_id", "task_id", "depends_on"] {
                    ensure(before.get(key).is_some() && before.get(key) == after.get(key))?;
                }
                ensure(
                    before.get("accepted").and_then(Value::as_bool).is_some()
                        && after.get("accepted").and_then(Value::as_bool).is_some()
                        && (before.get("accepted") != Some(&Value::Bool(true))
                            || after.get("accepted") == Some(&Value::Bool(true))),
                )?;
                if before
                    .get("conversation_id")
                    .is_some_and(|value| !value.is_null())
                {
                    ensure(before.get("conversation_id") == after.get("conversation_id"))?;
                }
            }
            if old_phase == Some("recorded") {
                ensure(old == new)?;
            }
        }
    }
    Ok(())
}
fn validate_content(
    target: &OrdinaryHistoryRequestDomain,
    source: &OrdinaryHistoryDomainUpdateSource,
    body: &[u8],
) -> Result<()> {
    validate_source(target, source)?;
    let size = source
        .turn
        .body
        .len()
        .checked_add(source.domain.body.len())
        .and_then(|n| n.checked_add(body.len()));
    ensure(size.is_some_and(|n| n <= MAX_RETAINED_BYTES))?;
    native_body_binding(target, source, body)
}
fn same_source(
    a: &OrdinaryHistoryDomainUpdateSource,
    b: &OrdinaryHistoryDomainUpdateSource,
) -> bool {
    a.original == b.original
        && a.turn.record == b.turn.record
        && a.turn.body == b.turn.body
        && a.turn.revision == b.turn.revision
        && a.domain.record == b.domain.record
        && a.domain.body == b.domain.body
        && a.domain.revision == b.domain.revision
        && a.domain.epoch == b.domain.epoch
        && a.domain.lifecycle_revision == b.domain.lifecycle_revision
        && same_run(&a.run, &b.run)
}

impl CoordinatorService {
    fn ordinary_domain_native_run(
        &self,
        session: &CoreSession,
        gate: &DispatchGuard<'_>,
        run: &ProjectRunHandle,
    ) -> Result<ProjectRun> {
        let native = self.inspect_project_run(session, run)?;
        let current = crate::project_activity::historical::current(&self.store, gate)?;
        let captured = current
            .anchor()
            .projection()
            .value
            .get("runs")
            .and_then(|runs| runs.get(native.run_id.to_string()))
            .ok_or_else(|| invalid("The original native registration needs recovery."))?;
        // The live handle is never reconstructed from this snapshot. Check its
        // complete current row against an authenticated primary/companion pair;
        // mutable registry bytes alone cannot supply its native association.
        ensure(*captured == serde_json::to_value(&native).map_err(persist)?)?;
        let NativeCommandEvidence::Authenticated(captured) = self
            .store
            .observe_project_run_registration(gate, native.run_id)
            .map_err(persist)?
        else {
            return Err(invalid("The immutable native registration needs recovery."));
        };
        let original = crate::project_activity::historical::original(&captured, native.run_id)?;
        let value = original.value();
        ensure(
            value.run_id == native.run_id
                && value.project_id == native.project_id
                && value.conversation_id == native.conversation_id
                && value.working_copy == native.working_copy
                && value.provider == native.provider
                && value.parent_run_id == native.parent_run_id
                && value.core_instance == session.instance()
                && value.core_generation == session.generation(),
        )?;
        Ok(native)
    }
    fn ordinary_domain_source(
        &self,
        session: &CoreSession,
        gate: &DispatchGuard<'_>,
        blobs: &BlobStore,
        identity: &RequestIdentity,
        target: &OrdinaryHistoryRequestDomain,
        run: &ProjectRunHandle,
    ) -> Result<OrdinaryHistoryDomainUpdateSource> {
        let native = self.ordinary_domain_native_run(session, gate, run)?;
        let (original, turn, body) = match self
            .store
            .read_ordinary_archive_request_with_dispatch(
                gate,
                blobs,
                identity.project_id,
                identity.request_id,
            )
            .map_err(persist)?
        {
            ExactRequestRead::Present {
                request,
                turn,
                body,
            } => (request, turn, body),
            _ => return Err(invalid("The original accepted request needs recovery.")),
        };
        ensure(original.identity == *identity && turn.identity == *identity)?;
        let proof = self
            .store
            .authenticated_latest_projection(&identity.turn_key())
            .map_err(persist)?
            .ok_or_else(|| invalid("The original indexed turn is unavailable."))?;
        ensure(proof.ownership == InventoryOwnership::project(identity.project_id.to_string()))?;
        let indexed: IndexedTurnRecord =
            serde_json::from_value(proof.projection).map_err(persist)?;
        ensure(indexed.identity == *identity && indexed.body == turn.body)?;
        let (kind, id) = target.locator(identity)?;
        let domain = required(
            self.store
                .read_archive_domain(gate, blobs, kind, identity.project_id, id)
                .map_err(persist)?,
        )?;
        let source = OrdinaryHistoryDomainUpdateSource {
            original,
            turn: ArchiveTurnView {
                record: indexed,
                body,
                revision: proof.result.revision,
            },
            domain,
            run: native,
        };
        validate_source(target, &source)?;
        Ok(source)
    }
    /// Pure native callback: validate the actual desktop DTO and return its
    /// exact new bytes. It must not launch helpers, release owners or call Store.
    /// Existing historical locators and missing domains are explicitly refused.
    pub fn prepare_ordinary_history_domain_update(
        self: &Arc<Self>,
        session: &CoreSession,
        blobs: &Arc<BlobStore>,
        run: &Arc<ProjectRunHandle>,
        identity: &RequestIdentity,
        target: OrdinaryHistoryRequestDomain,
        build: impl FnOnce(&OrdinaryHistoryDomainUpdateSource) -> Result<Vec<u8>>,
    ) -> Result<PreparedOrdinaryHistoryDomainUpdate> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[identity.project_id])?;
        let source = self.ordinary_domain_source(session, &gate, blobs, identity, &target, run)?;
        let body = build(&source)?;
        validate_content(&target, &source, &body)?;
        let mut record = source.domain.record.clone();
        record.body = reference(&body);
        let changes = vec![ArchiveRecordChange::Domain {
            expected_revision: source.domain.revision,
            record,
        }];
        // The Store publisher supplies the current authenticated lifecycle
        // guard. The retained lifecycle revision is separately compared by
        // same_source under this same dispatch exclusion; do not duplicate it.
        let guards = vec![
            ProjectionGuard {
                key: source.domain.record.key(),
                expected_revision: source.domain.revision,
            },
            ProjectionGuard {
                key: source.turn.record.key(),
                expected_revision: source.turn.revision,
            },
        ];
        Ok(PreparedOrdinaryHistoryDomainUpdate {
            service: Arc::clone(self),
            blobs: Arc::clone(blobs),
            run: Arc::clone(run),
            core: (session.instance(), session.generation()),
            publication: Uuid::new_v4(),
            target,
            source,
            body,
            changes,
            guards,
        })
    }
    /// Receipt-first exact retry of the same bounded data recipe. No Fresh,
    /// native effect or rebase occurs, even after a lost first acknowledgement.
    pub fn publish_ordinary_history_domain_update(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        prepared: &PreparedOrdinaryHistoryDomainUpdate,
    ) -> Result<ArchivePublicationReceipt> {
        ensure(
            std::ptr::eq(self, prepared.service.as_ref())
                && std::ptr::eq(blobs, prepared.blobs.as_ref()),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let identity = &prepared.source.original.identity;
        self.ordinary_history_scope(session, &[identity.project_id])?;
        ensure(prepared.core == (session.instance(), session.generation()))?;
        let current = self.ordinary_domain_native_run(session, &gate, &prepared.run)?;
        ensure(same_run(&prepared.source.run, &current))?;
        if let Some(receipt) = self
            .store
            .read_archive_update_receipt(
                &gate,
                prepared.publication,
                identity.request_id,
                identity.project_id,
                &prepared.changes,
                &prepared.guards,
            )
            .map_err(persist)?
        {
            return Ok(receipt);
        }
        let source = self.ordinary_domain_source(
            session,
            &gate,
            blobs,
            identity,
            &prepared.target,
            &prepared.run,
        )?;
        ensure(same_source(&source, &prepared.source))?;
        validate_content(&prepared.target, &source, &prepared.body)?;
        blob_intent::retain(self, session, &gate, prepared)?;
        ensure(blobs.put(&prepared.body).map_err(persist)? == reference(&prepared.body))?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::BodiesStored)?;
        working_copy::check_session(self, session)?;
        let receipt = self
            .store
            .publish_archive_update(
                &gate,
                blobs,
                prepared.publication,
                identity.request_id,
                identity.project_id,
                &prepared.changes,
                &prepared.guards,
            )
            .map_err(persist)?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::Committed)?;
        Ok(receipt)
    }
}

#[cfg(test)]
#[path = "ordinary_history_domains_tests.rs"]
mod tests;

#[path = "ordinary_history_domain_backfill.rs"]
mod backfill;
pub use backfill::{
    DomainOriginNativeRun, OrdinaryHistoryDomainBackfillRun, OrdinaryHistoryDomainBackfillSource,
    OrdinaryHistoryDomainBackfillValidator, PreparedOrdinaryHistoryDomainBackfill,
};

#[path = "ordinary_history_auxiliary_origins.rs"]
mod auxiliary_origins;
pub use auxiliary_origins::{
    OrdinaryHistoryAuxiliaryValidator, PreparedOrdinaryHistoryAuxiliaryBackfill,
};

#[path = "ordinary_history_domain_blob_intent.rs"]
mod blob_intent;
