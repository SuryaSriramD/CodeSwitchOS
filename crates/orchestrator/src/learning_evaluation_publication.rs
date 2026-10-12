//! Fresh output-byte attribution. The evaluation ledger is separately committed;
//! its fresh writes are inventoried, while legacy originals remain unchanged.
//! None of these records grants execution.
use super::*;
use crate::{learning::LearningSource, project_lifecycle::active_project_fence};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource, NewEvent,
};
use serde_json::Value;
use std::collections::BTreeMap;

const RECORD_BYTES: usize = 64 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningOutputSource {
    pub command_id: String,
    pub revision: u64,
    pub digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningOutputExpected {
    pub version: u8,
    pub project_id: Uuid,
    pub evaluation_id: Uuid,
    pub arm: EvaluationArm,
    pub candidate: LearningCandidateRef,
    pub candidate_source: LearningSource,
    pub candidate_metadata: BlobRef,
    pub run_id: Uuid,
    pub command_id: Uuid,
    pub working_copy: WorkingCopyBinding,
    pub source_ledger: LearningOutputSource,
    pub source_record_digest: String,
    pub evaluation_identity_digest: String,
    pub lifecycle_generation: u64,
    pub output: BlobRef,
    pub capture_digest: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Published {
    version: u8,
    project_id: Uuid,
    evaluation_id: Uuid,
    arm: EvaluationArm,
    expected_digest: String,
    output: BlobRef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningOutputPublicationState {
    Expected,
    PublishedButUnlinked,
    Linked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningOutputBytes {
    Intact,
    Missing,
    Unverifiable,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningOutputInspection {
    pub expected: LearningOutputExpected,
    pub stage_source: LearningOutputSource,
    pub publication_source: Option<LearningOutputSource>,
    pub current_ledger_source: LearningOutputSource,
    pub state: LearningOutputPublicationState,
    pub bytes: LearningOutputBytes,
    pub historical_data_only: bool,
    pub non_atomic: bool,
    pub execution_available: bool,
}
fn bad() -> Error {
    invalid("Learning output publication cannot be verified. Retained evidence cannot be replayed or attached automatically.")
}
fn json(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(fail)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(fail)?))
}
fn location(project: Uuid, evaluation: Uuid, arm: EvaluationArm, published: bool) -> String {
    format!(
        "learning.output.{}.v1.{project}.{evaluation}.{}",
        if published { "published" } else { "expected" },
        arm.index()
    )
}
fn command(key: &str) -> String {
    format!("commit:{key}")
}
fn unique_record(ledger: &Ledger, evaluation: Uuid) -> Result<&EvaluationRecord> {
    let mut matches = ledger.records.iter().filter(|r| r.view.id == evaluation);
    let r = matches.next().ok_or_else(bad)?;
    if matches.next().is_some() || r.view.arms.len() != 2 {
        return Err(bad());
    }
    Ok(r)
}
// Mutable receipts, check results and comparison/promotion status are excluded.
// Frozen task/check/candidate/copy identities remain bound across later saves.
fn identity(r: &EvaluationRecord) -> Result<String> {
    let mut value = serde_json::json!({
        "id":r.view.id,"project":r.view.project_id,"candidate":r.view.candidate,
        "title":r.view.title,"objective":r.view.objective,"provider":r.view.provider,
        "review":r.view.review_digest,"baseline":r.view.baseline_digest,
        "context":r.view.frozen_context_digest,"baselineContext":r.view.baseline_context,
        "candidateContext":r.view.candidate_context,"checks":r.checks,"viewChecks":r.view.checks,
        "core":r.core_instance,"generation":r.core_generation,"original":r.original,
        "activeBefore":r.active_before,
        "arms":r.view.arms.iter().map(|a| (&a.arm,&a.run_id,&a.command_id,&a.working_copy,&a.conversation_id)).collect::<Vec<_>>()
    });
    if let Some(memory) = &r.memory_selection {
        value["memorySelection"] = serde_json::to_value(memory).map_err(fail)?;
    }
    digest(&value)
}
fn grant_matches(r: &EvaluationRecord, grant: &EvaluationRunGrant) -> Result<()> {
    let a = r.view.arms.get(grant.arm.index()).ok_or_else(bad)?;
    if r.view.id != grant.evaluation_id
        || r.view.project_id != grant.project_id
        || r.view.candidate != grant.candidate
        || r.view.provider != grant.provider
        || r.view.objective != grant.objective
        || r.view.review_digest != grant.review_digest
        || r.core_instance != grant.core_instance
        || r.core_generation != grant.core_generation
        || a.arm != grant.arm
        || a.run_id != grant.run_id
        || a.command_id != grant.command_id
        || a.working_copy.as_ref() != Some(&grant.working_copy)
        || !r.claimed[grant.arm.index()]
        || r.outputs[grant.arm.index()].is_some()
        || a.output_digest.is_some()
    {
        return Err(bad());
    }
    Ok(())
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let revision = working_copy::check_session(service, session)?;
    if project.is_nil()
        || !service
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(bad());
    }
    let lifecycle = active_project_fence(&service.store, project)?;
    Ok(vec![
        ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: revision,
        },
        lifecycle.projection_guard,
    ])
}
// Historical ledger recipes may predate ownership attribution. Observing an
// exact retained original never upgrades that original to a project mapping.
fn current_ledger(
    service: &CoordinatorService,
    project: Uuid,
) -> Result<(Ledger, LearningOutputSource)> {
    let k = key(project);
    let saved = service
        .store
        .load_projection(&k)
        .map_err(fail)?
        .ok_or_else(bad)?;
    let id = service
        .store
        .latest_command_id(&k)
        .map_err(fail)?
        .ok_or_else(bad)?;
    let proof = service
        .store
        .load_command_evidence(&k, &id)
        .map_err(fail)?
        .ok_or_else(bad)?;
    if proof.projection != saved.value
        || proof.result.revision != saved.revision
        || proof.result.duplicate
        || !proof.events.is_empty()
    {
        return Err(bad());
    }
    let ledger: Ledger = serde_json::from_value(saved.value.clone()).map_err(fail)?;
    if ledger.revision != saved.revision {
        return Err(bad());
    }
    Ok((
        ledger,
        LearningOutputSource {
            command_id: id,
            revision: saved.revision,
            digest: digest(&saved.value)?,
        },
    ))
}
fn historical_record(
    service: &CoordinatorService,
    e: &LearningOutputExpected,
) -> Result<EvaluationRecord> {
    let proof = service
        .store
        .load_command_evidence(&key(e.project_id), &e.source_ledger.command_id)
        .map_err(fail)?
        .ok_or_else(bad)?;
    if proof.result.revision != e.source_ledger.revision
        || proof.result.duplicate
        || !proof.events.is_empty()
        || digest(&proof.projection)? != e.source_ledger.digest
    {
        return Err(bad());
    }
    let ledger: Ledger = serde_json::from_value(proof.projection).map_err(fail)?;
    let r = unique_record(&ledger, e.evaluation_id)?;
    let a = &r.view.arms[e.arm.index()];
    if ledger.revision != e.source_ledger.revision
        || digest(r)? != e.source_record_digest
        || identity(r)? != e.evaluation_identity_digest
        || r.view.project_id != e.project_id
        || r.view.candidate != e.candidate
        || e.candidate.project_id != e.project_id
        || a.arm != e.arm
        || a.run_id != e.run_id
        || a.command_id != e.command_id
        || a.working_copy.as_ref() != Some(&e.working_copy)
        || !r.claimed[e.arm.index()]
        || r.outputs[e.arm.index()].is_some()
        || a.output_digest.is_some()
    {
        return Err(bad());
    }
    Ok(r.clone())
}
fn read_immutable<T: for<'a> Deserialize<'a>>(
    service: &CoordinatorService,
    project: Uuid,
    k: &str,
) -> Result<Option<(T, LearningOutputSource)>> {
    let s = &service.store;
    let id = command(k);
    let saved = s.load_projection(k).map_err(fail)?;
    let latest = s.latest_command_id(k).map_err(fail)?;
    let proof = s.authenticated_command_projection(k, &id).map_err(fail)?;
    let events = s.replay(k, 0, 2).map_err(fail)?;
    let Some(saved) = saved else {
        if latest.is_some() || proof.is_some() || !events.is_empty() {
            return Err(bad());
        }
        return Ok(None);
    };
    let owner = InventoryOwnership::project(project.to_string());
    let proof = proof.ok_or_else(bad)?;
    if serde_json::to_vec(&saved.value).map_err(fail)?.len() > RECORD_BYTES
        || saved.revision != 1
        || latest.as_deref() != Some(id.as_str())
        || proof.projection != saved.value
        || proof.result.revision != 1
        || proof.result.duplicate
        || proof.ownership != owner
        || s.projection_revision_with_ownership(k).map_err(fail)? != Some((1, owner.clone()))
        || events.len() != 1
        || proof.result.first_sequence != Some(events[0].sequence)
        || proof.result.last_sequence != Some(events[0].sequence)
        || events[0].project_id != k
        || events[0].kind != "learningOutputPublication"
        || events[0].payload != saved.value
        || s.event_ownership(events[0].sequence).map_err(fail)? != Some(owner)
    {
        return Err(bad());
    }
    let source = LearningOutputSource {
        command_id: id,
        revision: 1,
        digest: digest(&saved.value)?,
    };
    Ok(Some((
        serde_json::from_value(saved.value).map_err(fail)?,
        source,
    )))
}
fn read_expected(
    service: &CoordinatorService,
    project: Uuid,
    evaluation: Uuid,
    arm: EvaluationArm,
) -> Result<Option<(LearningOutputExpected, LearningOutputSource)>> {
    let value = read_immutable::<LearningOutputExpected>(
        service,
        project,
        &location(project, evaluation, arm, false),
    )?;
    if let Some((e, _)) = &value {
        if e.version != 1
            || e.project_id != project
            || e.evaluation_id != evaluation
            || e.arm != arm
            || e.output.size == 0
            || e.output.size > 64 * 1024 * 1024
            || e.output.hash.len() != 64
            || !e.output.hash.bytes().all(|b| b.is_ascii_hexdigit())
            || e.capture_digest.len() != 64
        {
            return Err(bad());
        }
        historical_record(service, e)?;
    }
    Ok(value)
}
fn read_published(
    service: &CoordinatorService,
    e: &LearningOutputExpected,
) -> Result<Option<LearningOutputSource>> {
    let value = read_immutable::<Published>(
        service,
        e.project_id,
        &location(e.project_id, e.evaluation_id, e.arm, true),
    )?;
    if let Some((p, _)) = &value {
        if p.version != 1
            || p.project_id != e.project_id
            || p.evaluation_id != e.evaluation_id
            || p.arm != e.arm
            || p.expected_digest != digest(e)?
            || p.output != e.output
        {
            return Err(bad());
        }
    }
    Ok(value.map(|(_, s)| s))
}
fn require_fresh(service: &CoordinatorService, grant: &EvaluationRunGrant) -> Result<()> {
    if read_expected(service, grant.project_id, grant.evaluation_id, grant.arm)?.is_some()
        || read_immutable::<Published>(
            service,
            grant.project_id,
            &location(grant.project_id, grant.evaluation_id, grant.arm, true),
        )?
        .is_some()
    {
        return Err(bad());
    }
    Ok(())
}
pub(super) fn before_capture(
    service: &CoordinatorService,
    session: &CoreSession,
    grant: &EvaluationRunGrant,
    source: &EvaluationRecord,
    revision: u64,
) -> Result<()> {
    let _gate = service.store.dispatch_guard().map_err(fail)?;
    registered(service, session, grant.project_id)?;
    if grant.core_instance != session.instance() || grant.core_generation != session.generation() {
        return Err(bad());
    }
    grant_matches(source, grant)?;
    let (current, _) = current_ledger(service, grant.project_id)?;
    if current.revision != revision
        || json(unique_record(&current, grant.evaluation_id)?)? != json(source)?
    {
        return Err(bad());
    }
    require_fresh(service, grant)
}
fn inventory(project: Uuid, resources: &[&BlobRef]) -> CommitInventory {
    let mut owner = InventoryAttribution::project(project.to_string());
    for resource in resources {
        let resource = InventoryResource::blob(resource);
        if !owner.resources.contains(&resource) {
            owner.resources.push(resource);
        }
    }
    owner
        .resources
        .sort_by(|a, b| (&a.kind, &a.identity).cmp(&(&b.kind, &b.identity)));
    CommitInventory {
        primary: owner.clone(),
        command: owner.clone(),
        companions: BTreeMap::new(),
        events: vec![owner],
    }
}
fn commit(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    k: &str,
    inventory: &CommitInventory,
    value: &impl Serialize,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let value = json(value)?;
    if serde_json::to_vec(&value).map_err(fail)?.len() > RECORD_BYTES {
        return Err(bad());
    }
    service
        .store
        .commit_with_inventory_with_dispatch(
            gate,
            k,
            0,
            &command(k),
            &value,
            &[NewEvent::new(k, "learningOutputPublication", value.clone())],
            &[],
            guards,
            inventory,
        )
        .map_err(fail)?;
    Ok(())
}

pub(super) struct CapturedOutput<'a> {
    pub bytes: &'a [u8],
    pub capture_digest: String,
}

pub(super) struct PublishedOutput {
    pub output: BlobRef,
    pub lifecycle_generation: u64,
}

/// This function publishes bytes only. Its caller separately saves the ledger. An interrupted record cannot reconstruct a native capture owner.
pub(super) fn publish(
    service: &CoordinatorService,
    session: &CoreSession,
    blobs: &BlobStore,
    grant: &EvaluationRunGrant,
    source: &EvaluationRecord,
    revision: u64,
    captured: CapturedOutput<'_>,
) -> Result<PublishedOutput> {
    let CapturedOutput {
        bytes,
        capture_digest,
    } = captured;
    codeswitch_storage::screen_bytes(bytes).map_err(fail)?;
    let output = BlobRef {
        hash: hash(bytes),
        size: bytes.len() as u64,
    };
    let candidate = service
        .learning()
        .inspect(session, &grant.candidate, blobs)?
        .receipt;
    let expected = {
        let gate = service.store.dispatch_guard().map_err(fail)?;
        let mut guards = registered(service, session, grant.project_id)?;
        if grant.core_instance != session.instance()
            || grant.core_generation != session.generation()
        {
            return Err(bad());
        }
        grant_matches(source, grant)?;
        require_fresh(service, grant)?;
        let (current, source_ledger) = current_ledger(service, grant.project_id)?;
        if current.revision != revision
            || json(unique_record(&current, grant.evaluation_id)?)? != json(source)?
        {
            return Err(bad());
        }
        let expected = LearningOutputExpected {
            version: 1,
            project_id: grant.project_id,
            evaluation_id: grant.evaluation_id,
            arm: grant.arm,
            candidate: grant.candidate.clone(),
            candidate_source: candidate.source,
            candidate_metadata: candidate.metadata,
            run_id: grant.run_id,
            command_id: grant.command_id,
            working_copy: grant.working_copy.clone(),
            source_ledger,
            source_record_digest: digest(source)?,
            evaluation_identity_digest: identity(source)?,
            lifecycle_generation: active_project_fence(&service.store, grant.project_id)?
                .generation,
            output: output.clone(),
            capture_digest,
        };
        guards.push(ProjectionGuard {
            key: key(grant.project_id),
            expected_revision: revision,
        });
        #[cfg(test)]
        hooks::at("beforeStage")?;
        commit(
            service,
            &gate,
            &location(grant.project_id, grant.evaluation_id, grant.arm, false),
            &inventory(grant.project_id, &[&output, &expected.candidate_metadata]),
            &expected,
            &guards,
        )?;
        expected
    };
    #[cfg(test)]
    hooks::at("afterStage")?;
    if blobs.put(bytes).map_err(fail)? != output {
        return Err(bad());
    }
    #[cfg(test)]
    hooks::at("afterBlob")?;
    // This authenticated physical read is outside Store's gate. The final receipt
    // records this observation; it cannot promise later bytes remain available.
    if blobs.get(&output).map_err(fail)? != bytes {
        return Err(bad());
    }
    {
        let gate = service.store.dispatch_guard().map_err(fail)?;
        let mut guards = registered(service, session, grant.project_id)?;
        if active_project_fence(&service.store, grant.project_id)?.generation
            != expected.lifecycle_generation
        {
            return Err(bad());
        }
        let (stored, _) = read_expected(service, grant.project_id, grant.evaluation_id, grant.arm)?
            .ok_or_else(bad)?;
        if json(&stored)? != json(&expected)? || read_published(service, &expected)?.is_some() {
            return Err(bad());
        }
        guards.push(ProjectionGuard {
            key: key(grant.project_id),
            expected_revision: revision,
        });
        guards.push(ProjectionGuard {
            key: location(grant.project_id, grant.evaluation_id, grant.arm, false),
            expected_revision: 1,
        });
        let published = Published {
            version: 1,
            project_id: grant.project_id,
            evaluation_id: grant.evaluation_id,
            arm: grant.arm,
            expected_digest: digest(&expected)?,
            output: output.clone(),
        };
        commit(
            service,
            &gate,
            &location(grant.project_id, grant.evaluation_id, grant.arm, true),
            &inventory(grant.project_id, &[&output]),
            &published,
            &guards,
        )?;
    }
    #[cfg(test)]
    hooks::at("afterPublication")?;
    Ok(PublishedOutput {
        output,
        lifecycle_generation: expected.lifecycle_generation,
    })
}

#[derive(Serialize)]
struct InspectionSnapshot {
    expected: LearningOutputExpected,
    stage_source: LearningOutputSource,
    publication_source: Option<LearningOutputSource>,
    current_ledger_source: LearningOutputSource,
    state: LearningOutputPublicationState,
}

impl CoordinatorService {
    /// `None` means no record from this format, not absence of a legacy output.
    /// Reads neither repair nor attach a published output and never create grants.
    pub fn inspect_learning_output_publication(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        project: Uuid,
        evaluation: Uuid,
        arm: EvaluationArm,
    ) -> Result<Option<LearningOutputInspection>> {
        if project.is_nil() || evaluation.is_nil() {
            return Err(bad());
        }
        let inspect = || -> Result<Option<InspectionSnapshot>> {
            let _gate = self.store.dispatch_guard().map_err(fail)?;
            registered(self, session, project)?;
            let Some((e, stage)) = read_expected(self, project, evaluation, arm)? else {
                if read_immutable::<Published>(
                    self,
                    project,
                    &location(project, evaluation, arm, true),
                )?
                .is_some()
                {
                    return Err(bad());
                }
                return Ok(None);
            };
            if active_project_fence(&self.store, project)?.generation != e.lifecycle_generation {
                return Err(bad());
            }
            let published = read_published(self, &e)?;
            let (ledger, source) = current_ledger(self, project)?;
            let r = unique_record(&ledger, evaluation)?;
            if identity(r)? != e.evaluation_identity_digest {
                return Err(bad());
            }
            let linked = match (
                &r.outputs[arm.index()],
                &r.view.arms[arm.index()].output_digest,
            ) {
                (None, None) => false,
                (Some(blob), Some(capture))
                    if *blob == e.output && *capture == e.capture_digest =>
                {
                    true
                }
                _ => return Err(bad()),
            };
            let state = match (published.is_some(), linked) {
                (false, false) => LearningOutputPublicationState::Expected,
                (true, false) => LearningOutputPublicationState::PublishedButUnlinked,
                (true, true) => LearningOutputPublicationState::Linked,
                (false, true) => return Err(bad()),
            };
            Ok(Some(InspectionSnapshot {
                expected: e,
                stage_source: stage,
                publication_source: published,
                current_ledger_source: source,
                state,
            }))
        };
        let Some(before) = inspect()? else {
            return Ok(None);
        };
        let candidate = self
            .learning()
            .inspect(session, &before.expected.candidate, blobs)?
            .receipt;
        if candidate.source != before.expected.candidate_source
            || candidate.metadata != before.expected.candidate_metadata
        {
            return Err(bad());
        }
        let bytes = match blobs.get(&before.expected.output) {
            Ok(_) => LearningOutputBytes::Intact,
            Err(codeswitch_storage::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                LearningOutputBytes::Missing
            }
            Err(_) => LearningOutputBytes::Unverifiable,
        };
        if json(&inspect()?.ok_or_else(bad)?)? != json(&before)? {
            return Err(bad());
        }
        let InspectionSnapshot {
            expected,
            stage_source,
            publication_source,
            current_ledger_source,
            state,
        } = before;
        Ok(Some(LearningOutputInspection {
            expected,
            stage_source,
            publication_source,
            current_ledger_source,
            state,
            bytes,
            historical_data_only: true,
            non_atomic: true,
            execution_available: false,
        }))
    }
}
#[cfg(test)]
pub(super) mod hooks {
    use super::*;
    thread_local! { pub static FAIL_AT:std::cell::Cell<Option<&'static str>> = const {std::cell::Cell::new(None)}; }
    thread_local! { pub static LIFECYCLE_BEFORE_LEDGER:std::cell::Cell<Option<(u64,bool)>> = const {std::cell::Cell::new(None)}; }
    pub fn change_lifecycle_before_ledger(
        service: &CoordinatorService,
        project: Uuid,
    ) -> Result<()> {
        let Some((generation, deleting)) = LIFECYCLE_BEFORE_LEDGER.take() else {
            return Ok(());
        };
        let key = crate::project_lifecycle::project_lifecycle_key(project);
        let revision = service
            .store
            .load_projection(&key)
            .map_err(fail)?
            .map_or(0, |p| p.revision);
        let lifecycle = crate::project_lifecycle::ProjectLifecycle {
            schema_version: 1,
            project_id: project,
            generation,
            state: if deleting {
                crate::project_lifecycle::ProjectLifecycleState::Deleting
            } else {
                crate::project_lifecycle::ProjectLifecycleState::Active
            },
        };
        service
            .store
            .commit_with_inventory(
                &key,
                revision,
                &Uuid::new_v4().to_string(),
                &json(&lifecycle)?,
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
            )
            .map_err(fail)?;
        Ok(())
    }
    pub fn at(point: &str) -> Result<()> {
        if FAIL_AT.with(|p| p.get() == Some(point)) {
            FAIL_AT.set(None);
            Err(invalid("Synthetic publication interruption"))
        } else {
            Ok(())
        }
    }
}
