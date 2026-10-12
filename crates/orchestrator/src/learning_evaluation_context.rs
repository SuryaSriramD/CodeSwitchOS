//! Fresh learning delivery is reconstructed from exact original sources. The
//! serializable manifest is historical data; only this native preparation is
//! accepted at the existing provider write fence.
use super::*;
use crate::learning::{context_source, memory, LearningContextCandidateSource};
use codeswitch_storage::{CommitInventory, DispatchGuard, InventoryOwnership};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningContextMode {
    Active,
    Evaluation { run_id: Uuid },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningContextItem {
    pub evaluation_id: Uuid,
    pub included: bool,
    pub source: LearningContextCandidateSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_control: Option<memory::LearningMemoryContextControl>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningContextManifest {
    pub version: u32,
    pub project_id: Uuid,
    pub mode: LearningContextMode,
    pub evaluation_request: Option<Uuid>,
    pub lifecycle_generation: u64,
    pub lifecycle_revision: u64,
    /// Active selections use a conservative ledger revision fence. Evaluation
    /// arms bind their immutable reviewed inputs instead of mutable arm receipts.
    pub selection_revision: Option<u64>,
    pub selection_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_controls_format: Option<u32>,
    pub sources: Vec<LearningContextItem>,
    pub context_digest: String,
    pub context_bytes: usize,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
#[derive(Clone)]
pub struct PreparedLearningContext {
    manifest: LearningContextManifest,
    text: String,
    core_instance: Uuid,
    core_generation: u64,
}
impl PreparedLearningContext {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn manifest(&self) -> &LearningContextManifest {
        &self.manifest
    }
}
fn bad() -> Error {
    invalid("Selected learning or its supporting evidence changed or is unavailable. Review the selection and prepare a fresh turn; no retained instructions were silently reused.")
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(fail)?))
}
// Exact post-anchor originals are historical evidence, not grants. Missing
// legacy locators remain unavailable; they never establish an empty selection.
fn ledger(
    service: &CoordinatorService,
    project: Uuid,
    gate: &DispatchGuard<'_>,
) -> Result<Option<Ledger>> {
    let Some(projection) = service
        .store
        .read_learning_evaluation_projection_with_dispatch(gate, project)
        .map_err(fail)?
    else {
        return Ok(None);
    };
    if service
        .store
        .learning_memory_controls_activated_with_dispatch(gate)
        .map_err(fail)?
    {
        let current = service
            .store
            .read_native_namespace_current_with_dispatch(
                gate,
                codeswitch_storage::NativeNamespaceSelection::LearningEvaluation { project },
            )
            .map_err(fail)?
            .ok_or_else(bad)?;
        if current != projection {
            return Err(bad());
        }
    }
    let ledger: Ledger = serde_json::from_value(projection.value).map_err(fail)?;
    let unique: BTreeSet<_> = ledger.records.iter().map(|r| r.view.id).collect();
    if ledger.revision != projection.revision
        || ledger.records.len() > 32
        || ledger.previous.len() > 32
        || unique.len() != ledger.records.len()
        || ledger
            .records
            .iter()
            .any(|r| r.view.project_id != project || r.view.candidate.project_id != project)
    {
        return Err(bad());
    }
    Ok(Some(ledger))
}
fn reviewed(r: &EvaluationRecord) -> Result<()> {
    let expected = review_digest(r)?;
    if expected != r.view.review_digest
        || hash(r.view.baseline_context.as_bytes()) != r.view.frozen_context_digest
    {
        return Err(bad());
    }
    Ok(())
}
struct Lineage<'a, 's> {
    service: &'a CoordinatorService,
    gate: &'a DispatchGuard<'s>,
    session: &'a CoreSession,
    blobs: &'a BlobStore,
    ledger: &'a Ledger,
    seen: BTreeSet<Uuid>,
    limits: context_source::ContextReadLimits,
    items: Vec<LearningContextItem>,
    rendered: Vec<String>,
    apply_memory: bool,
}
impl Lineage<'_, '_> {
    fn promoted(&mut self, selection: Option<&ActiveLearningSelection>) -> Result<String> {
        let Some(selection) = selection else {
            return Ok(String::new());
        };
        if self.seen.len() >= 32 || !self.seen.insert(selection.evaluation_id) {
            return Err(bad());
        }
        let r = record(self.ledger, selection.evaluation_id)?;
        if r.view.phase != "evaluated" || r.view.candidate != selection.candidate {
            return Err(bad());
        }
        reviewed(r)?;
        let prior = self.promoted(r.active_before.as_ref())?;
        let (_, next, source) = context_source::candidate(
            self.service,
            self.gate,
            self.session,
            &r.view.candidate,
            self.blobs,
            &mut self.limits,
        )?;
        if next != r.view.candidate_context {
            return Err(bad());
        }
        let combined = if prior.is_empty() {
            next
        } else {
            format!("{prior}\n\n{next}")
        };
        if combined.len() > 24 * 1024 || combined != selection.context {
            return Err(bad());
        }
        let memory_control = if self.apply_memory && source.proposed_bundle.is_none() {
            Some(memory::context_control(self.service, self.gate, &source)?)
        } else {
            None
        };
        let included = memory_control
            .as_ref()
            .is_none_or(|control| control.included());
        if included {
            self.rendered.push(r.view.candidate_context.clone());
        }
        self.items.push(LearningContextItem {
            evaluation_id: r.view.id,
            included,
            source,
            memory_control,
        });
        Ok(combined)
    }
}
fn snapshot(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    mode: LearningContextMode,
    blobs: &BlobStore,
    gate: &DispatchGuard<'_>,
) -> Result<PreparedLearningContext> {
    let budget = service.store.evidence_read_budget(gate).map_err(fail)?;
    snapshot_in_budget(service, session, project, mode, blobs, gate, &budget)
}
// The export caller already owns the shared aggregate evidence budget. Reuse
// that exact scope rather than nesting a second SQL progress handler.
fn snapshot_in_budget(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    mode: LearningContextMode,
    blobs: &BlobStore,
    gate: &DispatchGuard<'_>,
    budget: &codeswitch_storage::EvidenceReadBudget<'_, '_>,
) -> Result<PreparedLearningContext> {
    working_copy::check_session(service, session)?;
    if !service
        .project_catalog(session)?
        .projects
        .iter()
        .any(|p| p.id == project.to_string())
    {
        return Err(bad());
    }
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    budget.check().map_err(fail)?;
    let observed = ledger(service, project, gate)?;
    let unavailable = observed.is_none();
    let empty = Ledger::default(); // Only a traversal placeholder; never an empty-selection proof.
    let ledger = observed.as_ref().unwrap_or(&empty);
    let mut lineage = Lineage {
        service,
        gate,
        session,
        blobs,
        ledger,
        seen: BTreeSet::new(),
        limits: Default::default(),
        items: vec![],
        rendered: vec![],
        apply_memory: service
            .store
            .learning_memory_controls_activated_with_dispatch(gate)
            .map_err(fail)?,
    };
    let mut omissions = vec![];
    let (text, selection_revision, selection_digest, evaluation_request) = match mode {
        LearningContextMode::Active if unavailable => {
            omissions.push("Project learning selection is unavailable. No learned instructions were included; missing legacy records do not prove an empty selection.".into());
            (
                String::new(),
                None,
                digest(&"learning-selection-unavailable:v1")?,
                None,
            )
        }
        LearningContextMode::Active => {
            lineage.promoted(ledger.active.as_ref())?;
            for item in lineage.items.iter().filter(|i| !i.included) {
                omissions.push(format!(
                    "Memory {} was omitted by its current control or unavailable control history.",
                    item.source.candidate.proposal_id
                ));
            }
            (
                lineage.rendered.join("\n\n"),
                Some(ledger.revision),
                digest(&ledger.active)?,
                None,
            )
        }
        LearningContextMode::Evaluation { run_id } => {
            if unavailable {
                return Err(bad());
            }
            let mut matches = ledger.records.iter().flat_map(|r| {
                r.view
                    .arms
                    .iter()
                    .filter(move |a| a.run_id == run_id)
                    .map(move |a| (r, a))
            });
            let (r, arm) = matches.next().ok_or_else(bad)?;
            if matches.next().is_some()
                || service.project_for_run(session, run_id)? != Some(project)
            {
                return Err(bad());
            }
            reviewed(r)?;
            lineage.promoted(r.active_before.as_ref())?;
            let controls = lineage
                .items
                .iter()
                .filter_map(|i| i.memory_control.clone())
                .collect::<Vec<_>>();
            match (&r.memory_selection, lineage.apply_memory) {
                (Some(expected), true) if *expected == controls => (),
                (None, false) => (),
                // Activating controls or changing an included restriction after
                // preparation invalidates this old comparison's frozen input.
                _ => return Err(bad()),
            }
            let prior = lineage.rendered.join("\n\n");
            if !prior.is_empty()
                && !r
                    .view
                    .baseline_context
                    .ends_with(&format!("\nPreviously promoted project learning:\n{prior}"))
            {
                return Err(bad());
            }
            let (_, candidate, source) = context_source::candidate(
                service,
                gate,
                session,
                &r.view.candidate,
                blobs,
                &mut lineage.limits,
            )?;
            if candidate != r.view.candidate_context {
                return Err(bad());
            }
            let included = arm.arm == EvaluationArm::Candidate;
            lineage.items.push(LearningContextItem {
                evaluation_id: r.view.id,
                included,
                source,
                memory_control: None, // Explicit evaluation candidate, not active memory.
            });
            let mut text = r.view.baseline_context.clone();
            if included {
                text.push_str("\n\nExplicit candidate instructions under evaluation:\n");
                text.push_str(&candidate);
            } else {
                omissions.push("Candidate instructions are excluded from the baseline arm; their sources are checked to preserve the reviewed comparison.".into());
            }
            (
                text,
                None,
                digest(
                    &serde_json::json!({"evaluation":r.view.id,"run":run_id,"arm":arm.arm,"review":r.view.review_digest,"activeBefore":r.active_before}),
                )?,
                Some(arm.command_id),
            )
        }
    };
    if text.len() > 120 * 1024 {
        return Err(bad());
    }
    budget.check().map_err(fail)?;
    Ok(PreparedLearningContext {
        manifest: LearningContextManifest {
            version: 1,
            project_id: project,
            mode,
            evaluation_request,
            lifecycle_generation: lifecycle.generation,
            lifecycle_revision: lifecycle.projection_guard.expected_revision,
            selection_revision,
            selection_digest,
            memory_controls_format: lineage.apply_memory.then_some(2),
            sources: lineage.items,
            context_digest: hash(text.as_bytes()),
            context_bytes: text.len(),
            omissions,
            execution_available: false,
        },
        text,
        core_instance: session.instance(),
        core_generation: session.generation(),
    })
}
pub(crate) fn recheck(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    prepared: &PreparedLearningContext,
    blobs: &BlobStore,
    gate: &DispatchGuard<'_>,
) -> Result<()> {
    if prepared.core_instance != session.instance()
        || prepared.core_generation != session.generation()
        || prepared.manifest.project_id != project
    {
        return Err(bad());
    }
    let now = snapshot(
        service,
        session,
        project,
        prepared.manifest.mode,
        blobs,
        gate,
    )?;
    if now.manifest != prepared.manifest || now.text != prepared.text {
        return Err(bad());
    }
    Ok(())
}
fn manifest_key(request: Uuid) -> String {
    format!("provider-learning-context.v1.{request}")
}
fn manifest_command(request: Uuid) -> String {
    format!("provider-learning-context:{request}")
}
fn manifest_inventory(manifest: &LearningContextManifest) -> Result<CommitInventory> {
    // This request references exact bytes. Shared source ownership remains
    // shared; neither this manifest nor its inventory grants execution.
    let mut resources = std::collections::BTreeMap::new();
    for item in &manifest.sources {
        let source = &item.source;
        let mut evidence_resources = Vec::new();
        for evidence in &source.evidence {
            evidence_resources.extend(evidence.blob.iter().cloned());
            if let crate::learning::LearningEvidenceRequest::NativeObservation { pin } =
                &evidence.request
            {
                evidence_resources.extend(crate::learning::native::source_resources(pin)?);
            }
        }
        for blob in std::iter::once(&source.metadata)
            .chain(source.proposed_bundle.iter())
            .chain(evidence_resources.iter())
        {
            let resource = codeswitch_storage::InventoryResource::blob(blob);
            if resources
                .insert(blob.hash.clone(), resource.clone())
                .is_some_and(|prior| prior != resource)
            {
                return Err(bad());
            }
        }
    }
    let mut inventory = CommitInventory::project(&manifest.project_id.to_string(), 0);
    inventory.primary.resources = resources.into_values().collect();
    inventory.command.resources = inventory.primary.resources.clone();
    Ok(inventory)
}
fn authenticate_original_manifest(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    request: Uuid,
    manifest: &LearningContextManifest,
) -> Result<()> {
    // Equal public head bytes alone do not authenticate the protected original
    // request or its private write footprint. Observe the exact no-event recipe.
    service
        .store
        .observe_inventoried_commit_with_dispatch(
            gate,
            &manifest_key(request),
            0,
            &manifest_command(request),
            &serde_json::to_value(manifest).map_err(fail)?,
            &[],
            &[],
            &manifest_inventory(manifest)?,
        )
        .map_err(fail)?;
    Ok(())
}
pub(crate) fn retain(
    service: &CoordinatorService,
    request: Uuid,
    prepared: &PreparedLearningContext,
    gate: &DispatchGuard<'_>,
) -> Result<()> {
    if prepared
        .manifest
        .evaluation_request
        .is_some_and(|expected| expected != request)
    {
        return Err(bad());
    }
    let key = manifest_key(request);
    let command = manifest_command(request);
    let value = serde_json::to_value(&prepared.manifest).map_err(fail)?;
    if serde_json::to_vec(&value).map_err(fail)?.len() > 256 * 1024 {
        return Err(bad());
    }
    if let Some(saved) = service
        .store
        .authenticated_latest_projection(&key)
        .map_err(fail)?
    {
        if saved.command_id != command
            || saved.result.revision != 1
            || saved.result.duplicate
            || saved.ownership
                != InventoryOwnership::project(prepared.manifest.project_id.to_string())
            || saved.projection != value
        {
            return Err(bad());
        }
    } else {
        let inventory = manifest_inventory(&prepared.manifest)?;
        service
            .store
            .commit_with_inventory_with_dispatch(
                gate,
                &key,
                0,
                &command,
                &value,
                &[],
                &[],
                &[],
                &inventory,
            )
            .map_err(fail)?;
    }
    authenticate_original_manifest(service, gate, request, &prepared.manifest)
}
pub(crate) fn verify_retained(
    service: &CoordinatorService,
    request: Uuid,
    prepared: Option<&PreparedLearningContext>,
    gate: &DispatchGuard<'_>,
) -> Result<()> {
    let saved = service
        .store
        .authenticated_latest_projection(&manifest_key(request))
        .map_err(fail)?;
    match (saved, prepared) {
        (None, None) => service
            .store
            .require_no_retained_provider_context_with_dispatch(
                gate,
                request,
                codeswitch_storage::ProviderContextKind::Learning,
            )
            .map_err(fail),
        (Some(saved), Some(prepared))
            if saved.command_id == manifest_command(request)
                && saved.result.revision == 1
                && !saved.result.duplicate
                && saved.ownership
                    == InventoryOwnership::project(prepared.manifest.project_id.to_string())
                && saved.projection
                    == serde_json::to_value(&prepared.manifest).map_err(fail)? =>
        {
            authenticate_original_manifest(service, gate, request, &prepared.manifest)
        }
        _ => Err(bad()),
    }
}
impl CoordinatorService {
    pub fn prepare_active_learning_context(
        &self,
        session: &CoreSession,
        project: Uuid,
        blobs: &BlobStore,
    ) -> Result<PreparedLearningContext> {
        self.resolve_working_copy(session, project, "original")?;
        let gate = self.store.dispatch_guard().map_err(fail)?;
        snapshot(
            self,
            session,
            project,
            LearningContextMode::Active,
            blobs,
            &gate,
        )
    }
    pub fn prepare_evaluation_run_context(
        &self,
        session: &CoreSession,
        run_id: Uuid,
        blobs: &BlobStore,
    ) -> Result<Option<PreparedLearningContext>> {
        let Some(project) = self.project_for_run(session, run_id)? else {
            return Ok(None);
        };
        let gate = self.store.dispatch_guard().map_err(fail)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(fail)?;
        let Some(ledger) = ledger(self, project, &gate)? else {
            return Ok(None);
        };
        budget.check().map_err(fail)?;
        drop(budget);
        if !ledger
            .records
            .iter()
            .any(|r| r.view.arms.iter().any(|a| a.run_id == run_id))
        {
            return Ok(None);
        }
        snapshot(
            self,
            session,
            project,
            LearningContextMode::Evaluation { run_id },
            blobs,
            &gate,
        )
        .map(Some)
    }
    /// Classification only: no historical instruction bytes are returned.
    pub fn is_learning_evaluation_run(&self, session: &CoreSession, run_id: Uuid) -> Result<bool> {
        let Some(project) = self.project_for_run(session, run_id)? else {
            return Ok(false);
        };
        let gate = self.store.dispatch_guard().map_err(fail)?;
        working_copy::check_session(self, session)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(fail)?;
        let result = ledger(self, project, &gate)?
            .ok_or_else(bad)?
            .records
            .iter()
            .any(|r| r.view.arms.iter().any(|a| a.run_id == run_id));
        budget.check().map_err(fail)?;
        drop(budget);
        drop(gate);
        Ok(result)
    }
    pub fn active_learning_context(
        &self,
        session: &CoreSession,
        project: Uuid,
        blobs: &BlobStore,
    ) -> Result<String> {
        Ok(self
            .prepare_active_learning_context(session, project, blobs)?
            .text)
    }
    pub fn evaluation_run_context(
        &self,
        session: &CoreSession,
        run_id: Uuid,
        blobs: &BlobStore,
    ) -> Result<Option<String>> {
        Ok(self
            .prepare_evaluation_run_context(session, run_id, blobs)?
            .map(|p| p.text))
    }
}

/// Only the current protected selection can make an existing promoted item
/// eligible for an explicit enable/restore operation. This returns identities,
/// never a promotion or inference capability.
pub(crate) fn authenticated_promoted_candidates(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
) -> Result<Vec<LearningCandidateRef>> {
    let current = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            codeswitch_storage::NativeNamespaceSelection::LearningEvaluation { project },
        )
        .map_err(fail)?
        .ok_or_else(bad)?;
    let observed = ledger(service, project, gate)?.ok_or_else(bad)?;
    if observed.revision != current.revision
        || serde_json::to_value(&observed).map_err(fail)? != current.value
    {
        return Err(bad());
    }
    let mut lineage = Lineage {
        service,
        gate,
        session,
        blobs,
        ledger: &observed,
        seen: BTreeSet::new(),
        limits: Default::default(),
        items: vec![],
        rendered: vec![],
        apply_memory: service
            .store
            .learning_memory_controls_activated_with_dispatch(gate)
            .map_err(fail)?,
    };
    lineage.promoted(observed.active.as_ref())?;
    Ok(lineage
        .items
        .into_iter()
        .map(|v| v.source.candidate)
        .collect())
}

pub(super) fn current_ledger_for_inspection(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
) -> Result<Option<Ledger>> {
    ledger(service, project, gate)
}

// Export calls the same source reconstruction, with an additional protected
// current-ledger proof even before memory-control activation. Historical export
// cannot label an older valid retained head as the current active selection.
pub(crate) fn export_active_snapshot(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    project: Uuid,
    blobs: &BlobStore,
    budget: &codeswitch_storage::EvidenceReadBudget<'_, '_>,
) -> Result<PreparedLearningContext> {
    let current = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            codeswitch_storage::NativeNamespaceSelection::LearningEvaluation { project },
        )
        .map_err(fail)?
        .ok_or_else(bad)?;
    let observed = ledger(service, project, gate)?.ok_or_else(bad)?;
    if current.revision != observed.revision
        || current.value != serde_json::to_value(&observed).map_err(fail)?
    {
        return Err(bad());
    }
    let prepared = snapshot_in_budget(
        service,
        session,
        project,
        LearningContextMode::Active,
        blobs,
        gate,
        budget,
    )?;
    for item in &prepared.manifest.sources {
        let r = &item.source.candidate;
        let current = service
            .store
            .read_native_namespace_current_with_dispatch(
                gate,
                codeswitch_storage::NativeNamespaceSelection::LearningProposal {
                    project,
                    proposal: r.proposal_id,
                },
            )
            .map_err(fail)?
            .ok_or_else(bad)?;
        if current.revision != r.version
            || current.value.pointer("/request/reference")
                != Some(&serde_json::to_value(r).map_err(fail)?)
            || current.value.get("metadata")
                != Some(&serde_json::to_value(&item.source.metadata).map_err(fail)?)
        {
            return Err(bad());
        }
        context_source::retained_resources(service, gate, r)?;
    }
    budget.check().map_err(fail)?;
    Ok(prepared)
}
// Collect only identities from an authenticated current selection, for bounded
// source preparation. The subsequent export still reconstructs every source.
pub(crate) fn export_active_proposals(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
) -> Result<Vec<Uuid>> {
    let current = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            codeswitch_storage::NativeNamespaceSelection::LearningEvaluation { project },
        )
        .map_err(fail)?
        .ok_or_else(bad)?;
    let observed = ledger(service, project, gate)?.ok_or_else(bad)?;
    if current.value != serde_json::to_value(&observed).map_err(fail)?
        || current.revision != observed.revision
    {
        return Err(bad());
    }
    let mut selected = observed.active.as_ref();
    let mut seen = BTreeSet::new();
    let mut proposals = BTreeSet::new();
    while let Some(active) = selected {
        if seen.len() >= 32 || !seen.insert(active.evaluation_id) {
            return Err(bad());
        }
        let r = record(&observed, active.evaluation_id)?;
        if r.view.phase != "evaluated" || r.view.candidate != active.candidate {
            return Err(bad());
        }
        reviewed(r)?;
        proposals.insert(active.candidate.proposal_id);
        selected = r.active_before.as_ref();
    }
    Ok(proposals.into_iter().collect())
}
