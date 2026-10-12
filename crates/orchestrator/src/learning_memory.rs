//! Explicit per-item restrictions over authenticated staged and promoted memory.
//! No control record evaluates, promotes, dispatches, or restores a native owner.
use super::*;
use codeswitch_storage::{
    learning_memory_next_state, DispatchGuard, NativeMemoryCandidate, NativeMemoryControlRecord,
    NativeMemoryOperation, NativeMemoryStage, NativeMemoryStatus, NativeNamespaceCensus,
    NativeNamespaceCurrent, NativeNamespaceSelection,
};
pub use codeswitch_storage::{
    NativeMemoryOperation as LearningMemoryOperation, NativeMemoryStatus as LearningMemoryStatus,
};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningMemoryRequest {
    pub original: Uuid,
    pub scope: LearningScope,
    pub candidate: LearningCandidateRef,
    pub expected_revision: u64,
    pub expected_selection_revision: u64,
    pub operation: NativeMemoryOperation,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningMemoryView {
    pub project: Uuid,
    pub proposal: Uuid,
    pub record: Option<NativeMemoryControlRecord>,
    pub selection_revision: Option<u64>,
    pub unavailable: bool,
    pub inference_available: bool,
    pub omissions: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningMemoryProgress {
    pub complete: bool,
    pub inspected_sources: usize,
    pub original_records: u64,
    pub physical_rows: u64,
}
pub struct LearningMemoryInspection {
    scope: LearningScope,
    candidate: LearningCandidateRef,
    core_instance: Uuid,
    core_generation: u64,
    core_revision: u64,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
    sources: Vec<NativeNamespaceCurrent>,
}
pub struct PreparedLearningMemoryControl {
    request: LearningMemoryRequest,
    inspection: LearningMemoryInspection,
    record: NativeMemoryControlRecord,
    source: Option<LearningContextCandidateSource>,
    census: Option<NativeNamespaceCensus>,
    attempted: bool,
}
impl PreparedLearningMemoryControl {
    pub fn original(&self) -> Uuid {
        self.request.original
    }
    pub fn ready(&self) -> Result<bool> {
        Ok(self
            .census
            .as_ref()
            .map(|v| v.progress().map(|p| p.complete))
            .transpose()
            .map_err(persist)?
            .unwrap_or(true))
    }
}
fn unavailable() -> Error {
    Error::InvalidState("Memory control or its exact source is unavailable. Inspect the original item before another change; no missing history was treated as enabled.".into())
}
fn evaluation_key(project: Uuid) -> String {
    format!("project.learning-evaluations.v1.{project}")
}
fn selection(reference: &LearningCandidateRef) -> NativeNamespaceSelection {
    NativeNamespaceSelection::LearningMemoryControl {
        project: reference.project_id,
        proposal: reference.proposal_id,
    }
}
fn typed(reference: &LearningCandidateRef) -> Result<NativeMemoryCandidate> {
    serde_json::from_value(serde_json::to_value(reference).map_err(persist)?).map_err(persist)
}
fn sha(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn view(
    project: Uuid,
    proposal: Uuid,
    record: Option<NativeMemoryControlRecord>,
) -> LearningMemoryView {
    let unavailable = record.is_none();
    LearningMemoryView {
        project,
        proposal,
        record,
        selection_revision: None,
        unavailable,
        inference_available: false,
        omissions: if unavailable {
            vec!["Control history is unavailable; absence is not an enabled-state proof.".into()]
        } else {
            vec!["Evaluation and rollback evidence remains retained. A deleted control is a future-context tombstone; physical source cleanup requires the project lifecycle workflow.".into()]
        },
    }
}
fn exact_scope(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &LearningScope,
) -> Result<(u64, crate::project_lifecycle::ActiveProjectFence)> {
    selected(service, session, scope)?;
    let revision = crate::working_copy::check_session(service, session)?;
    let lifecycle =
        crate::project_lifecycle::active_project_fence(&service.store, scope.expected_project_id)?;
    Ok((revision, lifecycle))
}
fn validate_inspection(
    service: &CoordinatorService,
    session: &CoreSession,
    owner: &LearningMemoryInspection,
) -> Result<()> {
    let (core, lifecycle) = exact_scope(service, session, &owner.scope)?;
    if owner.core_instance != session.instance()
        || owner.core_generation != session.generation()
        || owner.core_revision != core
        || owner.lifecycle.generation != lifecycle.generation
        || owner.lifecycle.projection_guard != lifecycle.projection_guard
    {
        return Err(unavailable());
    }
    Ok(())
}
fn current_record(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    reference: &LearningCandidateRef,
) -> Result<Option<NativeMemoryControlRecord>> {
    let Some(projection) = service
        .store
        .read_native_namespace_current_with_dispatch(gate, selection(reference))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let record: NativeMemoryControlRecord =
        serde_json::from_value(projection.value).map_err(persist)?;
    record.validate().map_err(persist)?;
    if record.project != reference.project_id
        || record.proposal != reference.proposal_id
        || record.revision != projection.revision
    {
        return Err(unavailable());
    }
    let exact = service
        .store
        .read_learning_memory_control_original_with_dispatch(
            gate,
            record.project,
            record.proposal,
            record.original,
        )
        .map_err(persist)?
        .ok_or_else(unavailable)?;
    if exact != record {
        return Err(unavailable());
    }
    Ok(Some(record))
}
impl LearningMemoryInspection {
    pub fn progress(&self) -> LearningMemoryProgress {
        LearningMemoryProgress {
            complete: self.sources.iter().all(|v| v.progress().complete),
            inspected_sources: self
                .sources
                .iter()
                .filter(|v| v.progress().complete)
                .count(),
            original_records: self
                .sources
                .iter()
                .map(|v| v.progress().original_records)
                .fold(0, u64::saturating_add),
            physical_rows: self
                .sources
                .iter()
                .map(|v| v.progress().physical_rows)
                .fold(0, u64::saturating_add),
        }
    }
}
impl CoordinatorService {
    /// Called in the original retained metadata worker. Each source is a native
    /// bounded cold/current inspection; no source flag is deserialized as proof.
    pub fn prepare_learning_memory_inspection(
        &self,
        session: &CoreSession,
        scope: &LearningScope,
        reference: &LearningCandidateRef,
    ) -> Result<LearningMemoryInspection> {
        validate_reference(reference)?;
        if reference.project_id != scope.expected_project_id {
            return Err(unavailable());
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (core_revision, lifecycle) = exact_scope(self, session, scope)?;
        let mut sources = Vec::new();
        for selected in [
            NativeNamespaceSelection::LearningProposal {
                project: reference.project_id,
                proposal: reference.proposal_id,
            },
            NativeNamespaceSelection::LearningEvaluation {
                project: reference.project_id,
            },
            selection(reference),
        ] {
            let optional = matches!(
                selected,
                NativeNamespaceSelection::LearningMemoryControl { .. }
            );
            match self
                .store
                .prepare_native_namespace_current_with_dispatch(&gate, selected)
                .map_err(persist)?
            {
                Some(source) => sources.push(source),
                None if optional => (),
                None => return Err(unavailable()),
            }
        }
        Ok(LearningMemoryInspection {
            scope: scope.clone(),
            candidate: reference.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            core_revision,
            lifecycle,
            sources,
        })
    }
    pub fn advance_learning_memory_inspection(
        &self,
        session: &CoreSession,
        owner: &mut LearningMemoryInspection,
    ) -> Result<LearningMemoryProgress> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, owner)?;
        let source = owner
            .sources
            .iter_mut()
            .find(|v| !v.progress().complete)
            .ok_or_else(unavailable)?;
        self.store
            .advance_native_namespace_current_with_dispatch(&gate, source)
            .map_err(persist)?;
        Ok(owner.progress())
    }
    pub fn inspect_learning_memory_control(
        &self,
        session: &CoreSession,
        owner: &LearningMemoryInspection,
    ) -> Result<LearningMemoryView> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, owner)?;
        if !owner.progress().complete {
            return Err(unavailable());
        }
        let mut value = view(
            owner.candidate.project_id,
            owner.candidate.proposal_id,
            current_record(self, &gate, &owner.candidate)?,
        );
        value.selection_revision = Some(
            self.store
                .read_native_namespace_current_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::LearningEvaluation {
                        project: owner.candidate.project_id,
                    },
                )
                .map_err(persist)?
                .ok_or_else(unavailable)?
                .revision,
        );
        Ok(value)
    }
    pub fn prepare_learning_memory_control(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &LearningMemoryRequest,
        inspection: LearningMemoryInspection,
    ) -> Result<PreparedLearningMemoryControl> {
        if request.original.is_nil()
            || request.original.get_version_num() != 4
            || request.scope != inspection.scope
            || request.candidate != inspection.candidate
            || !inspection.progress().complete
        {
            return Err(unavailable());
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, &inspection)?;
        if self
            .store
            .read_learning_memory_control_original_with_dispatch(
                &gate,
                request.candidate.project_id,
                request.candidate.proposal_id,
                request.original,
            )
            .map_err(persist)?
            .is_some()
        {
            return Err(Error::InvalidState("This original memory change already has a retained receipt. Read it without creating another change.".into()));
        }
        let (record, source) = prepare_record(self, &gate, session, blobs, request, &inspection)?;
        let census = if record.revision == 1 {
            Some(
                self.store
                    .begin_native_namespace_census_with_dispatch(
                        &gate,
                        selection(&request.candidate),
                        request.original,
                    )
                    .map_err(persist)?,
            )
        } else {
            None
        };
        Ok(PreparedLearningMemoryControl {
            request: request.clone(),
            inspection,
            record,
            source,
            census,
            attempted: false,
        })
    }
    pub fn advance_learning_memory_control(
        &self,
        session: &CoreSession,
        owner: &mut PreparedLearningMemoryControl,
    ) -> Result<codeswitch_storage::NativeNamespaceProgress> {
        if owner.attempted {
            return Err(unavailable());
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, &owner.inspection)?;
        self.store
            .advance_native_namespace_census_with_dispatch(
                &gate,
                owner.census.as_mut().ok_or_else(unavailable)?,
            )
            .map_err(persist)
    }
    /// The retained desktop owner validates runtime/resources and independent
    /// Stop around this sealed, fixed submission under the same Store gate.
    pub fn prepare_learning_memory_submission<'a>(
        &'a self,
        session: &'a CoreSession,
        blobs: &'a BlobStore,
        owner: &'a mut PreparedLearningMemoryControl,
    ) -> Result<LearningMemorySubmission<'a>> {
        if owner.attempted || !owner.ready()? {
            return Err(unavailable());
        }
        owner.attempted = true;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, &owner.inspection)?;
        let (record, source) = prepare_record(
            self,
            &gate,
            session,
            blobs,
            &owner.request,
            &owner.inspection,
        )?;
        if record != owner.record || source != owner.source {
            return Err(unavailable());
        }
        Ok(LearningMemorySubmission {
            service: self,
            gate,
            owner: Some(owner),
        })
    }
    /// Read-only original recovery. No current scan, publisher or action is
    /// reconstructed from a known receipt, even after a restart or lost reply.
    pub fn read_original_learning_memory_control(
        &self,
        session: &CoreSession,
        scope: &LearningScope,
        proposal: Uuid,
        original: Uuid,
    ) -> Result<LearningMemoryView> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        exact_scope(self, session, scope)?;
        let record = self
            .store
            .read_learning_memory_control_original_with_dispatch(
                &gate,
                scope.expected_project_id,
                proposal,
                original,
            )
            .map_err(persist)?;
        Ok(view(scope.expected_project_id, proposal, record))
    }
    pub fn learning_memory_control_history(
        &self,
        session: &CoreSession,
        owner: &LearningMemoryInspection,
        before: Option<u64>,
        limit: usize,
    ) -> Result<LearningMemoryHistory> {
        if limit == 0 || limit > 20 || !owner.progress().complete {
            return Err(unavailable());
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        validate_inspection(self, session, owner)?;
        let current = current_record(self, &gate, &owner.candidate)?.ok_or_else(unavailable)?;
        let upper = before.unwrap_or(current.revision + 1);
        if upper == 0 || upper > current.revision + 1 {
            return Err(unavailable());
        }
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let mut records = vec![];
        let mut revision = upper - 1;
        while revision > 0 && records.len() < limit {
            records.push(
                self.store
                    .read_learning_memory_control_version_with_dispatch(
                        &gate,
                        current.project,
                        current.proposal,
                        revision,
                    )
                    .map_err(persist)?,
            );
            revision -= 1;
        }
        budget.check().map_err(persist)?;
        Ok(LearningMemoryHistory {
            project: current.project,
            proposal: current.proposal,
            current_revision: current.revision,
            next_before: (revision > 0).then_some(revision + 1),
            records,
            historical_data_only: true,
        })
    }
}
pub struct LearningMemorySubmission<'a> {
    service: &'a CoordinatorService,
    gate: DispatchGuard<'a>,
    owner: Option<&'a mut PreparedLearningMemoryControl>,
}
impl LearningMemorySubmission<'_> {
    pub fn execute(&mut self) -> Result<LearningMemoryView> {
        let owner = self.owner.take().ok_or_else(unavailable)?;
        let receipt = if let Some(census) = &mut owner.census {
            self.service
                .store
                .initialize_learning_memory_control_with_dispatch(&self.gate, census, &owner.record)
        } else {
            self.service
                .store
                .commit_learning_memory_control_with_dispatch(&self.gate, &owner.record)
        }
        .map_err(persist)?;
        if receipt.original != owner.request.original
            || receipt.projection.value != serde_json::to_value(&owner.record).map_err(persist)?
        {
            return Err(unavailable());
        }
        // The first compatibility activation adds a second protected original
        // and intentionally invalidates current caches. Return only this exact
        // committed original; a new bounded inspection warms current selection.
        let committed = self
            .service
            .store
            .read_learning_memory_control_original_with_dispatch(
                &self.gate,
                owner.record.project,
                owner.record.proposal,
                owner.record.original,
            )
            .map_err(persist)?
            .ok_or_else(unavailable)?;
        if committed != owner.record {
            return Err(unavailable());
        }
        Ok(view(committed.project, committed.proposal, Some(committed)))
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningMemoryHistory {
    pub project: Uuid,
    pub proposal: Uuid,
    pub current_revision: u64,
    pub next_before: Option<u64>,
    pub records: Vec<NativeMemoryControlRecord>,
    pub historical_data_only: bool,
}
fn prepare_record(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    request: &LearningMemoryRequest,
    inspection: &LearningMemoryInspection,
) -> Result<(
    NativeMemoryControlRecord,
    Option<LearningContextCandidateSource>,
)> {
    let budget = service.store.evidence_read_budget(gate).map_err(persist)?;
    let prior = current_record(service, gate, &request.candidate)?;
    if prior.as_ref().map_or(0, |v| v.revision) != request.expected_revision {
        return Err(unavailable());
    }
    let evaluation = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            NativeNamespaceSelection::LearningEvaluation {
                project: request.candidate.project_id,
            },
        )
        .map_err(persist)?
        .ok_or_else(unavailable)?;
    if evaluation.revision != request.expected_selection_revision {
        return Err(unavailable());
    }
    let stage = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            NativeNamespaceSelection::LearningProposal {
                project: request.candidate.project_id,
                proposal: request.candidate.proposal_id,
            },
        )
        .map_err(persist)?
        .ok_or_else(unavailable)?;
    let saved = ledger::read_head(
        &service.store,
        request.candidate.project_id,
        request.candidate.proposal_id,
    )?
    .ok_or_else(unavailable)?;
    if stage.value != serde_json::to_value(&saved.head).map_err(persist)?
        || saved.head.request.reference != request.candidate
    {
        return Err(unavailable());
    }
    let rollback = match request.operation {
        NativeMemoryOperation::Rollback { revision } => Some(
            service
                .store
                .read_learning_memory_control_version_with_dispatch(
                    gate,
                    request.candidate.project_id,
                    request.candidate.proposal_id,
                    revision,
                )
                .map_err(persist)?,
        ),
        _ => None,
    };
    let reference = typed(&request.candidate)?;
    let state = learning_memory_next_state(
        &request.operation,
        &reference,
        prior.as_ref(),
        rollback.as_ref(),
    )
    .map_err(persist)?;
    let source = if state.status == NativeMemoryStatus::Enabled {
        let candidate = load_candidate(&saved.head, blobs)?;
        if !matches!(candidate.content, LearningContent::MemoryAdd { .. }) {
            return Err(unavailable());
        }
        let promoted = crate::learning_evaluation::context::authenticated_promoted_candidates(
            service,
            gate,
            session,
            blobs,
            request.candidate.project_id,
        )?;
        if !promoted.contains(&request.candidate) {
            return Err(Error::Permission("Enable or restore only the exact memory version already evaluated and explicitly promoted.".into()));
        }
        Some(
            context_source::candidate(
                service,
                gate,
                session,
                &request.candidate,
                blobs,
                &mut Default::default(),
            )?
            .2,
        )
    } else {
        None
    };
    let mut guards = vec![
        ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: inspection.core_revision,
        },
        inspection.lifecycle.projection_guard.clone(),
        ProjectionGuard {
            key: ledger::key(request.candidate.project_id, request.candidate.proposal_id),
            expected_revision: request.candidate.version,
        },
        ProjectionGuard {
            key: evaluation_key(request.candidate.project_id),
            expected_revision: evaluation.revision,
        },
    ];
    guards.sort_by(|a, b| a.key.cmp(&b.key));
    let record = NativeMemoryControlRecord {
        format: 1,
        revision: request
            .expected_revision
            .checked_add(1)
            .ok_or_else(unavailable)?,
        original: request.original,
        project: request.candidate.project_id,
        proposal: request.candidate.proposal_id,
        candidate: reference,
        stage: NativeMemoryStage {
            command_id: saved.source.command_id,
            event_id: saved.source.event_id,
            event_sequence: saved.source.event_sequence,
            revision: saved.source.revision,
        },
        metadata: saved.head.metadata,
        resources: saved.head.resources,
        selection_revision: evaluation.revision,
        selection_digest: sha(&evaluation.value)?,
        lifecycle_generation: inspection.lifecycle.generation,
        lifecycle_revision: inspection.lifecycle.projection_guard.expected_revision,
        operation: request.operation.clone(),
        state,
        previous_digest: prior
            .as_ref()
            .map(|v| v.digest().map_err(persist))
            .transpose()?,
        guards,
    };
    record.validate().map_err(persist)?;
    budget.check().map_err(persist)?;
    Ok((record, source))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningMemoryMetadataOperation {
    Inspect {
        scope: LearningScope,
        candidate: LearningCandidateRef,
    },
    Change {
        request: LearningMemoryRequest,
    },
    History {
        scope: LearningScope,
        candidate: LearningCandidateRef,
        before: Option<u64>,
        limit: usize,
    },
    Original {
        scope: LearningScope,
        candidate: LearningCandidateRef,
        original: Uuid,
    },
}
impl LearningMemoryMetadataOperation {
    pub fn scope(&self) -> &LearningScope {
        match self {
            Self::Change { request } => &request.scope,
            Self::Inspect { scope, .. }
            | Self::History { scope, .. }
            | Self::Original { scope, .. } => scope,
        }
    }
    pub fn candidate(&self) -> &LearningCandidateRef {
        match self {
            Self::Change { request } => &request.candidate,
            Self::Inspect { candidate, .. }
            | Self::History { candidate, .. }
            | Self::Original { candidate, .. } => candidate,
        }
    }
    pub fn project(&self) -> Uuid {
        self.scope().expected_project_id
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum LearningMemoryMetadataResult {
    View(Box<LearningMemoryView>),
    History(Box<LearningMemoryHistory>),
}
impl CoordinatorService {
    pub fn recover_learning_memory_change(
        &self,
        session: &CoreSession,
        request: &LearningMemoryRequest,
    ) -> Result<Option<LearningMemoryView>> {
        let value = self.read_original_learning_memory_control(
            session,
            &request.scope,
            request.candidate.proposal_id,
            request.original,
        )?;
        if let Some(record) = &value.record {
            if record.candidate != typed(&request.candidate)?
                || record.operation != request.operation
                || record.revision
                    != request
                        .expected_revision
                        .checked_add(1)
                        .ok_or_else(unavailable)?
                || record.selection_revision != request.expected_selection_revision
            {
                return Err(unavailable());
            }
            Ok(Some(value))
        } else {
            Ok(None)
        }
    }
    /// Final same-Store read publication fence. This checks metadata only and
    /// never reconstructs a write owner from an original or historical version.
    pub fn revalidate_learning_memory_metadata_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        operation: &LearningMemoryMetadataOperation,
        result: &LearningMemoryMetadataResult,
    ) -> Result<()> {
        exact_scope(self, session, operation.scope())?;
        let reference = operation.candidate();
        match (operation, result) {
            (
                LearningMemoryMetadataOperation::Inspect { .. },
                LearningMemoryMetadataResult::View(view),
            ) => {
                let current = current_record(self, gate, reference)?;
                let selection = self
                    .store
                    .read_native_namespace_current_with_dispatch(
                        gate,
                        NativeNamespaceSelection::LearningEvaluation {
                            project: reference.project_id,
                        },
                    )
                    .map_err(persist)?
                    .ok_or_else(unavailable)?;
                if view.selection_revision != Some(selection.revision)
                    || current != view.record
                    || view.project != reference.project_id
                    || view.proposal != reference.proposal_id
                {
                    return Err(unavailable());
                }
            }
            (
                LearningMemoryMetadataOperation::History { before, limit, .. },
                LearningMemoryMetadataResult::History(page),
            ) => {
                let current = current_record(self, gate, reference)?;
                if page.project != reference.project_id
                    || page.proposal != reference.proposal_id
                    || current.as_ref().map(|r| r.revision) != Some(page.current_revision)
                {
                    return Err(unavailable());
                }
                let upper = before.unwrap_or(
                    page.current_revision
                        .checked_add(1)
                        .ok_or_else(unavailable)?,
                );
                if *limit == 0
                    || *limit > 20
                    || upper == 0
                    || upper > page.current_revision + 1
                    || !page.historical_data_only
                {
                    return Err(unavailable());
                }
                let count = usize::try_from(upper - 1).map_err(persist)?.min(*limit);
                if page.records.len() != count {
                    return Err(unavailable());
                }
                let budget = self.store.evidence_read_budget(gate).map_err(persist)?;
                for (index, saved) in page.records.iter().enumerate() {
                    let revision = upper - 1 - index as u64;
                    let exact = self
                        .store
                        .read_learning_memory_control_version_with_dispatch(
                            gate,
                            reference.project_id,
                            reference.proposal_id,
                            revision,
                        )
                        .map_err(persist)?;
                    if exact != *saved {
                        return Err(unavailable());
                    }
                }
                let remaining = upper - 1 - count as u64;
                if page.next_before != (remaining > 0).then_some(remaining + 1) {
                    return Err(unavailable());
                }
                budget.check().map_err(persist)?;
            }
            (
                LearningMemoryMetadataOperation::Original { original, .. },
                LearningMemoryMetadataResult::View(view),
            ) => {
                let saved = self
                    .store
                    .read_learning_memory_control_original_with_dispatch(
                        gate,
                        reference.project_id,
                        reference.proposal_id,
                        *original,
                    )
                    .map_err(persist)?;
                if saved != view.record
                    || view.project != reference.project_id
                    || view.proposal != reference.proposal_id
                {
                    return Err(unavailable());
                }
            }
            (
                LearningMemoryMetadataOperation::Change { request },
                LearningMemoryMetadataResult::View(view),
            ) => {
                let saved = self
                    .store
                    .read_learning_memory_control_original_with_dispatch(
                        gate,
                        reference.project_id,
                        reference.proposal_id,
                        request.original,
                    )
                    .map_err(persist)?
                    .ok_or_else(unavailable)?;
                if Some(&saved) != view.record.as_ref()
                    || saved.candidate != typed(reference)?
                    || saved.operation != request.operation
                    || saved.revision
                        != request
                            .expected_revision
                            .checked_add(1)
                            .ok_or_else(unavailable)?
                    || saved.selection_revision != request.expected_selection_revision
                {
                    return Err(unavailable());
                }
            }
            _ => return Err(unavailable()),
        }
        Ok(())
    }
}

/// Borrowed Store-held read publication, with no generic execution callback.
pub struct LearningMemoryReadPublication<'a> {
    _gate: DispatchGuard<'a>,
    result: Option<LearningMemoryMetadataResult>,
}
impl LearningMemoryReadPublication<'_> {
    pub fn publish(&mut self) -> Result<LearningMemoryMetadataResult> {
        self.result.take().ok_or_else(unavailable)
    }
}
impl CoordinatorService {
    pub fn prepare_learning_memory_read_publication<'a>(
        &'a self,
        session: &CoreSession,
        operation: &LearningMemoryMetadataOperation,
        result: LearningMemoryMetadataResult,
    ) -> Result<LearningMemoryReadPublication<'a>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.revalidate_learning_memory_metadata_with_dispatch(&gate, session, operation, &result)?;
        Ok(LearningMemoryReadPublication {
            _gate: gate,
            result: Some(result),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningMemoryContextControl {
    Unavailable {
        candidate: LearningCandidateRef,
    },
    Observed {
        candidate: LearningCandidateRef,
        original: Uuid,
        revision: u64,
        digest: String,
        state: codeswitch_storage::NativeMemoryState,
    },
}
impl LearningMemoryContextControl {
    pub(crate) fn included(&self) -> bool {
        matches!(self, Self::Observed { state, .. } if state.status == NativeMemoryStatus::Enabled)
    }
}
pub(crate) fn context_control(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    source: &LearningContextCandidateSource,
) -> Result<LearningMemoryContextControl> {
    let reference = &source.candidate;
    let Some(control) = current_record(service, gate, reference)? else {
        return Ok(LearningMemoryContextControl::Unavailable {
            candidate: reference.clone(),
        });
    };
    if control.candidate != typed(reference)?
        || control.metadata != source.metadata
        || control.stage.command_id != source.source.command_id
        || control.stage.event_id != source.source.event_id
        || control.stage.event_sequence != source.source.event_sequence
        || control.stage.revision != source.source.revision
    {
        return Err(unavailable());
    }
    Ok(LearningMemoryContextControl::Observed {
        candidate: reference.clone(),
        original: control.original,
        revision: control.revision,
        digest: control.digest().map_err(persist)?,
        state: control.state,
    })
}

// Historical export validates the exact staged version; it does not require the
// old candidate to remain the current proposal and never reconstructs context.
pub(crate) fn authenticate_export_stage(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &NativeMemoryControlRecord,
) -> Result<()> {
    let stage = ledger::read_version(
        &service.store,
        record.project,
        record.proposal,
        record.candidate.version,
    )?;
    let reference: LearningCandidateRef =
        serde_json::from_value(serde_json::to_value(&record.candidate).map_err(persist)?)
            .map_err(persist)?;
    if context_source::retained_resources(service, gate, &reference)? != record.resources {
        return Err(unavailable());
    }

    if serde_json::to_value(&stage.head.request.reference).map_err(persist)?
        != serde_json::to_value(&record.candidate).map_err(persist)?
        || stage.head.metadata != record.metadata
        || stage.head.resources != record.resources
        || serde_json::to_value(&stage.source).map_err(persist)?
            != serde_json::to_value(&record.stage).map_err(persist)?
    {
        return Err(unavailable());
    }
    Ok(())
}
