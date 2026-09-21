//! Authenticated, immutable integration candidates. Only encrypted archive data
//! is read. No live source, provider, lifecycle, native process or apply operation.
use crate::{
    capture_archive::{CaptureArchiveService, CaptureRecord},
    execution::{self, CoreSession, ExecutionAuthority},
    plan_desktop::ProductionSelectionRequest,
    plans::{self, PlanRegistry, TeamPlanStatus},
    project_checks::{
        artifact_requests::ArtifactCheckPin, CheckProvenance, CheckProvenanceActor, CheckSource,
    },
    service::{CoordinatorService, PROJECTION_KEY},
    worker_artifact::{authenticated_check_input, WorkerArtifactRecord},
    Error, Result,
};
use codeswitch_storage::{
    BlobRef, BlobStore, CommandEvidence, NewEvent, ProjectionGuard, ProjectionUpdate, Store,
};
use codeswitch_workspace::{
    merge_snapshots, MergedSnapshotTreeRecord, SnapshotMerge, SnapshotMergeLimits,
    VolumeCancellation,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "integration_candidate_types.rs"]
mod types;
pub use types::*;
#[path = "integration_check_selection.rs"]
pub(crate) mod check_selection;
pub use check_selection::*;
#[path = "integration_candidate_inspection.rs"]
mod inspection;
pub use inspection::*;
#[path = "integration_destination.rs"]
mod destination;
#[cfg(test)]
pub(crate) use destination::destination_hooks;
pub use destination::*;
#[path = "integration_application_review.rs"]
mod application_review;
pub use application_review::*;
#[path = "integration_candidate_inputs.rs"]
mod inputs;
use inputs::*;
#[path = "integration_candidate_ledger.rs"]
mod ledger;
use ledger::*;
#[path = "integration_candidate_inventory.rs"]
mod inventory;
pub use inventory::{
    IntegrationCandidatePublicationBytes, IntegrationCandidatePublicationInspection,
};

pub const MAX_INTEGRATION_CANDIDATES: usize = 64;
const MAX_INLINE: usize = 32 * 1024;
const MAX_MERGE_RECORD: usize = 16 * 1024 * 1024;

pub struct IntegrationCandidates<'a> {
    coordinator: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn integration_candidates(&self) -> IntegrationCandidates<'_> {
        IntegrationCandidates { coordinator: self }
    }
}
pub enum IntegrationCandidatePreparation<'a> {
    Existing(Box<IntegrationCandidateReceipt>),
    Prepared(Box<PreparedIntegrationCandidate<'a>>),
}

/// Retains original authenticated inputs and, once computed, exact immutable
/// result bytes across persistence failures. Drop only discards memory; orphan
/// encrypted blobs are not deleted. This is not a native effect owner.
pub struct PreparedIntegrationCandidate<'a> {
    coordinator: &'a CoordinatorService,
    session: CoreSession,
    stop: VolumeCancellation,
    request: IntegrationCandidateRequest,
    inputs: Inputs,
    guards: Vec<ProjectionGuard>,
    merge: Option<SnapshotMerge>,
    record: Option<IntegrationCandidateRecord>,
    receipt: Option<IntegrationCandidateReceipt>,
}
impl<'a> IntegrationCandidates<'a> {
    /// Only an explicit trusted Rust user request may call this method. A future
    /// supervisor proposal needs its own admitted actor boundary.
    pub fn prepare_user(
        &self,
        session: &CoreSession,
        request: &IntegrationCandidateRequest,
        stop: &VolumeCancellation,
    ) -> Result<IntegrationCandidatePreparation<'a>> {
        validate_request(request)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        registered(
            self.coordinator,
            session,
            request.selection.expected_project_id,
        )?;
        let index = read_index(store, request.selection.expected_project_id)?;
        if let Some(old) = read_record(
            store,
            request.selection.expected_project_id,
            request.command_id,
        )? {
            exact_request(&old.record, request)?;
            return Ok(IntegrationCandidatePreparation::Existing(Box::new(old)));
        }
        if index.ids.len() >= MAX_INTEGRATION_CANDIDATES {
            return Err(capacity());
        }
        checkpoint(stop)?;
        let (inputs, guards) = current_inputs(self.coordinator, session, request)?;
        Ok(IntegrationCandidatePreparation::Prepared(Box::new(
            PreparedIntegrationCandidate {
                coordinator: self.coordinator,
                session: session.clone(),
                stop: stop.clone(),
                request: request.clone(),
                inputs,
                guards,
                merge: None,
                record: None,
                receipt: None,
            },
        )))
    }
    /// Off-selected historical lookup, fenced by the current reader core and
    /// originating registered project. A receipt never renews eligibility.
    pub fn receipt(
        &self,
        session: &CoreSession,
        request: &IntegrationCandidateRequest,
    ) -> Result<Option<IntegrationCandidateReceipt>> {
        validate_request(request)?;
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(
            self.coordinator,
            session,
            request.selection.expected_project_id,
        )?;
        read_index(
            &self.coordinator.store,
            request.selection.expected_project_id,
        )?;
        let receipt = read_record(
            &self.coordinator.store,
            request.selection.expected_project_id,
            request.command_id,
        )?;
        if let Some(receipt) = &receipt {
            exact_request(&receipt.record, request)?;
        }
        Ok(receipt)
    }
    pub fn list(
        &self,
        session: &CoreSession,
        project: Uuid,
        expected_index_revision: Option<u64>,
        after: usize,
        limit: usize,
    ) -> Result<IntegrationCandidatePage> {
        if limit == 0
            || limit > 16
            || after > MAX_INTEGRATION_CANDIDATES
            || (after != 0 && expected_index_revision.is_none())
        {
            return Err(invalid());
        }
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, project)?;
        let index = read_index(&self.coordinator.store, project)?;
        if after > index.ids.len() || expected_index_revision.is_some_and(|r| r != index.revision) {
            return Err(invalid());
        }
        let end = (after + limit).min(index.ids.len());
        let items = index.ids[after..end]
            .iter()
            .map(|id| read_record(&self.coordinator.store, project, *id)?.ok_or_else(invalid))
            .collect::<Result<_>>()?;
        Ok(IntegrationCandidatePage {
            items,
            index_revision: index.revision,
            next_after: (end < index.ids.len()).then_some(end),
        })
    }
    /// Reconstructs immutable *data* from the same authenticated archives. It
    /// does not require the historical plan to remain eligible; later physical
    /// preparation/check/review/adoption must independently recheck eligibility.
    pub fn open(
        &self,
        session: &CoreSession,
        project: Uuid,
        id: Uuid,
        blobs: &BlobStore,
        stop: &VolumeCancellation,
    ) -> Result<AuthenticatedIntegrationCandidate> {
        let (receipt, inputs) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, project)?;
            read_index(&self.coordinator.store, project)?;
            let receipt = read_record(&self.coordinator.store, project, id)?.ok_or_else(invalid)?;
            let inputs = historical_inputs(self.coordinator, &receipt.record)?;
            (receipt, inputs)
        };
        checkpoint(stop)?;
        let bytes = blobs.get(&receipt.record.frozen_record).map_err(persist)?;
        let merge = compute(
            self.coordinator,
            session,
            &receipt.record.request,
            &inputs,
            blobs,
            stop,
        )?;
        if frozen_bytes(&merge, stop)? != bytes || !matches_result(&receipt.record, &merge) {
            return Err(invalid());
        }
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, project)?;
        read_index(&self.coordinator.store, project)?;
        let after = read_record(&self.coordinator.store, project, id)?.ok_or_else(invalid)?;
        historical_inputs(self.coordinator, &after.record)?;
        if json(&receipt.record)? != json(&after.record)? {
            return Err(invalid());
        }
        checkpoint(stop)?;
        Ok(AuthenticatedIntegrationCandidate { receipt, merge })
    }
}
/// Private current preparation evidence. Historical data alone cannot supply it.
pub(crate) struct CurrentIntegrationCandidate {
    pub receipt: IntegrationCandidateReceipt,
    pub guards: Vec<ProjectionGuard>,
    pub source_scopes: [execution::PhysicalScope; 2],
}
/// Already-gated authenticated history for a sibling service's journal reader.
pub(crate) fn authenticated_preparation_source(
    store: &Store,
    project: Uuid,
    id: Uuid,
) -> Result<IntegrationCandidateReceipt> {
    let index = read_index(store, project)?;
    if !index.ids.contains(&id) {
        return Err(invalid());
    }
    let receipt = read_record(store, project, id)?.ok_or_else(invalid)?;
    if receipt.record.outcome != IntegrationCandidateOutcome::Clean
        || receipt.record.candidate.is_none()
    {
        return Err(invalid());
    }
    let (inputs, _, _) = source_inputs(store, &receipt.record.request)?;
    if inputs.proofs != receipt.record.inputs {
        return Err(invalid());
    }
    Ok(receipt)
}
pub(crate) fn preparation_source_scopes(
    store: &Store,
    record: &IntegrationCandidateRecord,
) -> Result<[execution::PhysicalScope; 2]> {
    let (inputs, _, _) = source_inputs(store, &record.request)?;
    if inputs.proofs != record.inputs {
        return Err(invalid());
    }
    Ok(inputs.source_scopes)
}
impl IntegrationCandidates<'_> {
    pub(crate) fn preparation_history(
        &self,
        session: &CoreSession,
        project: Uuid,
        id: Uuid,
    ) -> Result<IntegrationCandidateReceipt> {
        registered(self.coordinator, session, project)?;
        authenticated_preparation_source(&self.coordinator.store, project, id)
    }
    /// Caller holds the dispatch gate. Fresh expected catalog/team revisions
    /// belong to the separate preparation request; frozen source pins stay exact.
    pub(crate) fn preparation_binding(
        &self,
        session: &CoreSession,
        candidate: Uuid,
        current: &IntegrationCandidateRequest,
    ) -> Result<CurrentIntegrationCandidate> {
        validate_request(current)?;
        let receipt = authenticated_preparation_source(
            &self.coordinator.store,
            current.selection.expected_project_id,
            candidate,
        )?;
        let mut expected = receipt.record.request.clone();
        expected.expected_project_revision = current.expected_project_revision;
        expected.expected_team_revision = current.expected_team_revision;
        if json(&expected)? != json(current)? {
            return Err(invalid());
        }
        let (input, mut guards) = current_inputs(self.coordinator, session, current)?;
        if input.proofs != receipt.record.inputs {
            return Err(invalid());
        }
        guards.push(ProjectionGuard {
            key: record_key(current.selection.expected_project_id, candidate),
            expected_revision: receipt.record.revision,
        });
        Ok(CurrentIntegrationCandidate {
            receipt,
            guards,
            source_scopes: input.source_scopes,
        })
    }
}

impl PreparedIntegrationCandidate<'_> {
    pub fn receipt(&self) -> Option<&IntegrationCandidateReceipt> {
        self.receipt.as_ref()
    }
    pub fn merge(&self) -> Option<&SnapshotMerge> {
        self.receipt.as_ref().and(self.merge.as_ref())
    }
    /// Retry the same retained value after a persistence error. Once computed,
    /// no retry decodes or merges again. A saved acknowledgment wins even after
    /// Stop/scope change, but only as historical evidence of the exact commit.
    pub fn publish(&mut self, blobs: &BlobStore) -> Result<IntegrationCandidateReceipt> {
        let stop = &self.stop;
        {
            let store = &self.coordinator.store;
            let _gate = store.dispatch_guard().map_err(persist)?;
            registered(
                self.coordinator,
                &self.session,
                self.request.selection.expected_project_id,
            )?;
            read_index(store, self.request.selection.expected_project_id)?;
            if let Some(old) = read_record(
                store,
                self.request.selection.expected_project_id,
                self.request.command_id,
            )? {
                exact_request(&old.record, &self.request)?;
                if self
                    .record
                    .as_ref()
                    .is_some_and(|r| json(r).ok() != json(&old.record).ok())
                {
                    return Err(invalid());
                }
                self.receipt = Some(old.clone());
                return Ok(old);
            }
            self.recheck()?;
        }
        checkpoint(stop)?;
        if self.merge.is_none() {
            self.merge = Some(compute(
                self.coordinator,
                &self.session,
                &self.request,
                &self.inputs,
                blobs,
                stop,
            )?);
        }
        let merge = self.merge.as_ref().ok_or_else(invalid)?;
        let bytes = frozen_bytes(merge, stop)?;
        let descriptor = BlobRef {
            hash: digest_bytes(&bytes),
            size: bytes.len() as u64,
        };
        if self.record.is_none() {
            self.record = Some(IntegrationCandidateRecord {
                revision: 1,
                candidate_id: self.request.command_id,
                request: self.request.clone(),
                request_digest: digest(&self.request)?,
                requested_by: CheckProvenance {
                    actor: CheckProvenanceActor::User,
                    core_instance: self.session.instance(),
                    core_generation: self.session.generation(),
                },
                inputs: self.inputs.proofs.clone(),
                merge_digest: merge.digest().into(),
                frozen_record: descriptor.clone(),
                outcome: if merge.candidate().is_some() {
                    IntegrationCandidateOutcome::Clean
                } else {
                    IntegrationCandidateOutcome::Conflicts
                },
                candidate: merge.record().candidate.clone(),
                conflict_count: merge.record().conflicts.len(),
                execution_available: false,
            });
        }
        let record = self.record.as_ref().ok_or_else(invalid)?;
        if record.frozen_record != descriptor || !matches_result(record, merge) {
            return Err(invalid());
        }
        if let Some(old) = inventory::stage(self)? {
            self.receipt = Some(old.clone());
            return Ok(old);
        }
        // Content-addressed publication is idempotent. No live/source I/O occurs.
        #[cfg(test)]
        if hooks::FAIL_BEFORE_BLOB.replace(false) {
            return Err(persist("synthetic blob publication failure"));
        }
        let reference = blobs.put(&bytes).map_err(persist)?;
        if reference != descriptor || blobs.get(&reference).map_err(persist)? != bytes {
            return Err(invalid());
        }
        #[cfg(test)]
        if hooks::STOP_AFTER_BLOB.replace(false) {
            self.stop.cancel();
        }
        checkpoint(stop)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        registered(
            self.coordinator,
            &self.session,
            self.request.selection.expected_project_id,
        )?;
        let mut index = read_index(store, self.request.selection.expected_project_id)?;
        if let Some(old) = read_record(
            store,
            self.request.selection.expected_project_id,
            self.request.command_id,
        )? {
            if json(record)? != json(&old.record)? {
                return Err(invalid());
            }
            self.receipt = Some(old.clone());
            return Ok(old);
        }
        self.recheck()?;
        inventory::authenticate_current(self)?;
        let mut guards = self.guards.clone();
        guards.push(inventory::require_exact(self)?);
        checkpoint(stop)?;
        if index.ids.len() >= MAX_INTEGRATION_CANDIDATES {
            return Err(capacity());
        }
        let prior = index.revision;
        index.revision = prior.checked_add(1).ok_or_else(invalid)?;
        index.ids.push(record.candidate_id);
        validate_record(record)?;
        let project = self.request.selection.expected_project_id;
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                &record_key(project, record.candidate_id),
                0,
                &command(project, record.candidate_id),
                &json(record)?,
                &[
                    NewEvent::new(
                        record_domain(record.candidate_id),
                        "integrationCandidateFrozen",
                        json(record)?,
                    ),
                    NewEvent::new(
                        index_domain(project),
                        "integrationCandidateIndexChanged",
                        json(&index)?,
                    ),
                ],
                &[ProjectionUpdate {
                    key: index_key(project),
                    expected_revision: prior,
                    value: json(&index)?,
                }],
                &guards,
                &inventory::final_inventory(record),
            )
            .map_err(persist)?;
        #[cfg(test)]
        hooks::after_commit()?;
        let mut receipt = read_record(store, project, record.candidate_id)?.ok_or_else(invalid)?;
        receipt.duplicate = false;
        self.receipt = Some(receipt.clone());
        Ok(receipt)
    }
    fn recheck(&self) -> Result<()> {
        let (inputs, guards) = current_inputs(self.coordinator, &self.session, &self.request)?;
        if inputs.proofs != self.inputs.proofs || guards != self.guards {
            return Err(invalid());
        }
        Ok(())
    }
}

fn compute(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &IntegrationCandidateRequest,
    inputs: &Inputs,
    blobs: &BlobStore,
    stop: &VolumeCancellation,
) -> Result<SnapshotMerge> {
    Ok(compute_retained(service, session, request, inputs, blobs, stop)?.merge)
}

struct ComputedCandidate {
    baseline: codeswitch_workspace::Snapshot,
    left: crate::worker_artifact::AuthenticatedArtifactSnapshot,
    right: crate::worker_artifact::AuthenticatedArtifactSnapshot,
    merge: SnapshotMerge,
}

fn compute_retained(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &IntegrationCandidateRequest,
    inputs: &Inputs,
    blobs: &BlobStore,
    stop: &VolumeCancellation,
) -> Result<ComputedCandidate> {
    checkpoint(stop)?;
    #[cfg(test)]
    hooks::COMPUTES.with_borrow_mut(|n| *n += 1);
    let check = || {
        checkpoint(stop)?;
        registered(service, session, request.selection.expected_project_id).map(|_| ())
    };
    check()?;
    let baseline = inputs.capture.open_with_cancellation(blobs, stop)?;
    check()?;
    let left = service.worker_artifacts().decode_check_input(
        session,
        &request.artifacts[0].artifact,
        blobs,
        stop,
        &check,
    )?;
    let right = service.worker_artifacts().decode_check_input(
        session,
        &request.artifacts[1].artifact,
        blobs,
        stop,
        &check,
    )?;
    let merge = merge_snapshots(
        &baseline,
        left.snapshot(),
        right.snapshot(),
        SnapshotMergeLimits::default(),
        stop,
    )
    .map_err(|_| invalid())?;
    check()?;
    Ok(ComputedCandidate {
        baseline,
        left,
        right,
        merge,
    })
}
fn matches_result(record: &IntegrationCandidateRecord, merge: &SnapshotMerge) -> bool {
    record.merge_digest == merge.digest()
        && record.candidate == merge.record().candidate
        && record.conflict_count == merge.record().conflicts.len()
        && (record.outcome == IntegrationCandidateOutcome::Clean) == merge.candidate().is_some()
}
fn frozen_bytes(merge: &SnapshotMerge, stop: &VolumeCancellation) -> Result<Vec<u8>> {
    struct Writer<'a> {
        bytes: Vec<u8>,
        stop: &'a VolumeCancellation,
    }
    impl std::io::Write for Writer<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.stop.is_cancelled()
                || self
                    .bytes
                    .len()
                    .checked_add(bytes.len())
                    .is_none_or(|n| n > MAX_MERGE_RECORD)
            {
                return Err(std::io::Error::other("bounded merge record"));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer {
        bytes: Vec::new(),
        stop,
    };
    serde_json::to_writer(&mut writer, merge.record()).map_err(|_| invalid())?;
    checkpoint(stop)?;
    Ok(writer.bytes)
}
fn exact_request(
    record: &IntegrationCandidateRecord,
    request: &IntegrationCandidateRequest,
) -> Result<()> {
    if record.request_digest != digest(request)? || json(&record.request)? != json(request)? {
        return Err(invalid());
    }
    Ok(())
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<ProjectionGuard> {
    let authority = ExecutionAuthority::new(&service.store).snapshot()?;
    if authority.core_instance != Some(session.instance())
        || authority.core_generation != session.generation()
        || project.is_nil()
        || !service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(invalid());
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: authority.revision,
    })
}
fn checkpoint(stop: &VolumeCancellation) -> Result<()> {
    if stop.is_cancelled() {
        return Err(Error::InvalidState(
            "Integration candidate computation was cancelled".into(),
        ));
    }
    Ok(())
}
fn json(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(digest_bytes(
        &serde_json::to_vec(&json(value)?).map_err(persist)?,
    ))
}
fn digest_bytes(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}
// Bounded counting only: validation never first allocates the rejected JSON.
fn bounded_metadata(value: &impl Serialize, limit: usize) -> Result<bool> {
    struct Counter {
        count: usize,
        limit: usize,
        overflow: bool,
    }
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self
                .count
                .checked_add(bytes.len())
                .is_none_or(|n| n > self.limit)
            {
                self.overflow = true;
                return Err(std::io::Error::other("metadata limit"));
            }
            self.count += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter {
        count: 0,
        limit,
        overflow: false,
    };
    match serde_json::to_writer(&mut counter, value) {
        Ok(()) => Ok(true),
        Err(_) if counter.overflow => Ok(false),
        Err(_) => Err(invalid()),
    }
}
fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn invalid() -> Error {
    Error::InvalidState(
        "Integration candidate inputs or immutable evidence could not be authenticated".into(),
    )
}
fn capacity() -> Error {
    Error::InvalidState("Initial project integration candidate capacity of 64 is exhausted".into())
}
fn persist(_: impl std::fmt::Display) -> Error {
    Error::Persistence("Integration candidate persistence is unavailable; retain the exact request or prepared result".into())
}

#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    use std::cell::RefCell;
    thread_local! {
        pub static LOST_ACK: RefCell<bool> = const { RefCell::new(false) };
        pub static LOST_STAGE_ACK: RefCell<bool> = const { RefCell::new(false) };
        pub static FAIL_BEFORE_BLOB: RefCell<bool> = const { RefCell::new(false) };
        pub static STOP_AFTER_BLOB: RefCell<bool> = const { RefCell::new(false) };
        pub static COMPUTES: RefCell<usize> = const { RefCell::new(0) };
        pub static STAGE_GUARD: RefCell<Option<ProjectionGuard>> = const { RefCell::new(None) };
        pub static SELECTION_PROOF: RefCell<Option<Option<CommandEvidence>>> = const { RefCell::new(None) };
        pub static PROJECTION: RefCell<Option<(String, Option<codeswitch_storage::Projection>)>> = const { RefCell::new(None) };
    }
    pub(super) fn after_commit() -> Result<()> {
        if LOST_ACK.replace(false) {
            Err(persist("synthetic lost ACK"))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn oversized_metadata_is_rejected_by_counting_without_encoding_a_full_buffer() {
        assert!(bounded_metadata(&"x".repeat(8000), 8192).unwrap());
        assert!(!bounded_metadata(&"\\\"".repeat(8000), 8192).unwrap());
        assert!(!bounded_metadata(&vec!["x".repeat(8192); 4], 8192).unwrap());
    }
}
