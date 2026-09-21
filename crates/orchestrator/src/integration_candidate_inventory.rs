//! Expected encrypted bytes and fresh ownership; no publication or execution authority.
use super::*;
use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryResource};
use std::collections::BTreeMap;

const STAGE_LIMIT: usize = MAX_INLINE + 128;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedPublication {
    version: u8,
    candidate: IntegrationCandidateRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationCandidatePublicationBytes {
    Intact,
    Missing,
    Unverifiable,
}

/// Observations of saved data only. Blob and SQL reads are not one atomic snapshot.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationCandidatePublicationInspection {
    pub record: IntegrationCandidateRecord,
    pub stage_source: CheckSource,
    pub published: Option<IntegrationCandidateReceipt>,
    pub bytes: IntegrationCandidatePublicationBytes,
    pub historical_data_only: bool,
    pub non_atomic: bool,
    pub execution_available: bool,
}

fn key(project: Uuid, candidate: Uuid) -> String {
    format!("integration.candidate-publication.v1.{project}.{candidate}")
}
fn command(project: Uuid, candidate: Uuid) -> String {
    format!("integration-candidate-publication:{project}:{candidate}")
}
fn domain(candidate: Uuid) -> String {
    format!("integration-candidate-publication:{candidate}")
}
fn value(record: &IntegrationCandidateRecord) -> Result<Value> {
    validate_record(record)?;
    let stage = ExpectedPublication {
        version: 1,
        candidate: record.clone(),
    };
    if !bounded_metadata(&stage, STAGE_LIMIT)? {
        return Err(invalid());
    }
    json(&stage)
}
fn attribution(record: &IntegrationCandidateRecord) -> InventoryAttribution {
    let mut owner =
        InventoryAttribution::project(record.request.selection.expected_project_id.to_string());
    owner
        .resources
        .push(InventoryResource::blob(&record.frozen_record));
    owner
}

/// Added only at fresh writes. The existing final ACK paths retain their old semantics.
pub(super) fn authenticate_current(owner: &PreparedIntegrationCandidate<'_>) -> Result<()> {
    let service = owner.coordinator;
    let request = &owner.request;
    let (_, project) = crate::service::projects::authenticated_current_project(
        &service.store,
        request.selection.expected_project_id,
    )?;
    let (selection, guards) = service.selected_plan_bounded(&request.selection)?;
    if project.expected_revision != request.expected_project_revision
        || guards.first() != Some(&project)
        || guards.iter().any(|g| !owner.guards.contains(g))
    {
        return Err(invalid());
    }
    let selected = guards.get(1).ok_or_else(invalid)?;
    let (authenticated_selection, authenticated_guard, source) = service
        .authenticated_plan_selection(selection.project_id)?
        .ok_or_else(invalid)?;
    if json(&authenticated_selection)? != json(&selection)? || &authenticated_guard != selected {
        return Err(invalid());
    }
    if source == crate::conversations::PlanSelectionSource::LegacyPrimary {
        let saved = service
            .store
            .load_projection(&selected.key)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let latest = service
            .store
            .latest_command_id(&selected.key)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let proof = service
            .store
            .load_command_evidence(&selected.key, &latest)
            .map_err(persist)?;
        // Corruption-view tests replace only the observed original evidence. They
        // never bypass validation or mint a successful authority result.
        #[cfg(test)]
        let proof = super::hooks::SELECTION_PROOF
            .with_borrow(|value| value.clone())
            .unwrap_or(proof);
        let proof = proof.ok_or_else(invalid)?;
        let event = proof.events.first().ok_or_else(invalid)?;
        if saved.revision != selected.expected_revision
            || saved.value != json(&selection)?
            || proof.projection != saved.value
            || proof.result.revision != selection.revision
            || proof.result.duplicate
            || proof.events.len() != 1
            || event.kind != "productionPlanSelectionReserved"
            || event.project_id != selection.project_id.to_string()
            || event.sequence == 0
            || Uuid::parse_str(&event.id).ok().is_none_or(|id| id.is_nil())
            || event.payload
                != serde_json::json!({"teamId":selection.team_id,"conversationId":selection.conversation_id,"actor":"user"})
        {
            return Err(invalid());
        }
    }
    let team = PlanRegistry::new(&service.store)
        .authenticated_snapshot(selection.team_id)?
        .ok_or_else(invalid)?;
    if team.revision != request.expected_team_revision
        || !owner.guards.contains(&ProjectionGuard {
            key: plans::projection_key(selection.team_id),
            expected_revision: team.revision,
        })
    {
        return Err(invalid());
    }
    Ok(())
}

fn read(
    service: &CoordinatorService,
    project: Uuid,
    candidate: Uuid,
) -> Result<Option<(IntegrationCandidateRecord, CheckSource)>> {
    if project.is_nil() || candidate.is_nil() {
        return Err(invalid());
    }
    let store = &service.store;
    let k = key(project, candidate);
    let c = command(project, candidate);
    let saved = store.load_projection(&k).map_err(persist)?;
    let latest = store.latest_command_id(&k).map_err(persist)?;
    let proof = store.load_command_evidence(&k, &c).map_err(persist)?;
    let events = store.replay(&domain(candidate), 0, 2).map_err(persist)?;
    let Some(saved) = saved else {
        if latest.is_some() || proof.is_some() || !events.is_empty() {
            return Err(invalid());
        }
        return Ok(None);
    };
    if !bounded_metadata(&saved.value, STAGE_LIMIT)? {
        return Err(invalid());
    }
    let stage: ExpectedPublication =
        serde_json::from_value(saved.value.clone()).map_err(|_| invalid())?;
    let record = stage.candidate;
    let proof = proof.ok_or_else(invalid)?;
    if stage.version != 1
        || saved.revision != 1
        || latest.as_deref() != Some(c.as_str())
        || record.candidate_id != candidate
        || record.request.selection.expected_project_id != project
        || saved.value != value(&record)?
        || proof.projection != saved.value
        || proof.result.revision != 1
        || proof.result.duplicate
        || proof.events.len() != 1
        || events != proof.events
        || events[0].project_id != domain(candidate)
        || events[0].kind != "integrationCandidatePublicationExpected"
        || events[0].payload != saved.value
    {
        return Err(invalid());
    }
    historical_inputs(service, &record)?;
    Ok(Some((record, source(&c, &proof)?)))
}

pub(super) fn require_exact(owner: &PreparedIntegrationCandidate<'_>) -> Result<ProjectionGuard> {
    let record = owner.record.as_ref().ok_or_else(invalid)?;
    let project = record.request.selection.expected_project_id;
    let (saved, _) = read(owner.coordinator, project, record.candidate_id)?.ok_or_else(invalid)?;
    if json(&saved)? != json(record)? {
        return Err(invalid());
    }
    Ok(ProjectionGuard {
        key: key(project, record.candidate_id),
        expected_revision: 1,
    })
}

/// Commit the exact expected bytes before BlobStore publication. Retained retries
/// must still have current original authority, even when this stage already exists.
pub(super) fn stage(
    owner: &PreparedIntegrationCandidate<'_>,
) -> Result<Option<IntegrationCandidateReceipt>> {
    let record = owner.record.as_ref().ok_or_else(invalid)?;
    let store = &owner.coordinator.store;
    let gate = store.dispatch_guard().map_err(persist)?;
    let project = record.request.selection.expected_project_id;
    registered(owner.coordinator, &owner.session, project)?;
    read_index(store, project)?;
    if let Some(old) = read_record(store, project, record.candidate_id)? {
        if json(&old.record)? != json(record)? {
            return Err(invalid());
        }
        return Ok(Some(old));
    }
    owner.recheck()?;
    authenticate_current(owner)?;
    checkpoint(&owner.stop)?;
    if read(owner.coordinator, project, record.candidate_id)?.is_some() {
        require_exact(owner)?;
        return Ok(None);
    }
    let expected = value(record)?;
    let attribution = attribution(record);
    let inventory = CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: BTreeMap::new(),
        events: vec![attribution],
    };
    // The negative test seam adds a guard after all genuine source checks.
    // Production uses the original guard slice unchanged.
    #[cfg(test)]
    let test_guards = {
        let mut guards = owner.guards.clone();
        if let Some(stale) = super::hooks::STAGE_GUARD.take() {
            guards.push(stale);
        }
        guards
    };
    #[cfg(test)]
    let guards = &test_guards;
    #[cfg(not(test))]
    let guards = &owner.guards;
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key(project, record.candidate_id),
            0,
            &command(project, record.candidate_id),
            &expected,
            &[NewEvent::new(
                domain(record.candidate_id),
                "integrationCandidatePublicationExpected",
                expected.clone(),
            )],
            &[],
            guards,
            &inventory,
        )
        .map_err(persist)?;
    #[cfg(test)]
    if super::hooks::LOST_STAGE_ACK.replace(false) {
        return Err(persist("synthetic expected-publication ACK loss"));
    }
    require_exact(owner)?;
    Ok(None)
}

pub(super) fn final_inventory(record: &IntegrationCandidateRecord) -> CommitInventory {
    let retained = attribution(record);
    let project =
        InventoryAttribution::project(record.request.selection.expected_project_id.to_string());
    CommitInventory {
        primary: retained.clone(),
        command: retained.clone(),
        companions: BTreeMap::from([(
            index_key(record.request.selection.expected_project_id),
            project.clone(),
        )]),
        events: vec![retained, project],
    }
}

impl IntegrationCandidates<'_> {
    /// Exact-request historical inspection. It cannot rebuild a prepared owner,
    /// finish publication, change current eligibility or authorize execution.
    pub fn publication_inspection(
        &self,
        session: &CoreSession,
        request: &IntegrationCandidateRequest,
        blobs: &BlobStore,
    ) -> Result<Option<IntegrationCandidatePublicationInspection>> {
        validate_request(request)?;
        let project = request.selection.expected_project_id;
        let inspect = || -> Result<Option<(IntegrationCandidateRecord, CheckSource, Option<IntegrationCandidateReceipt>)>> {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, project)?;
            read_index(&self.coordinator.store, project)?;
            let Some((record, source)) = read(self.coordinator, project, request.command_id)? else { return Ok(None); };
            exact_request(&record, request)?;
            let published = read_record(&self.coordinator.store, project, request.command_id)?;
            if published.as_ref().is_some_and(|r| json(&r.record).ok() != json(&record).ok()) { return Err(invalid()); }
            Ok(Some((record, source, published)))
        };
        let Some((record, stage_source, published)) = inspect()? else {
            return Ok(None);
        };
        let bytes = match blobs.get(&record.frozen_record) {
            Ok(_) => IntegrationCandidatePublicationBytes::Intact,
            Err(codeswitch_storage::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                IntegrationCandidatePublicationBytes::Missing
            }
            Err(_) => IntegrationCandidatePublicationBytes::Unverifiable,
        };
        let after = inspect()?.ok_or_else(invalid)?;
        if json(&(&record, &stage_source, &published))? != json(&after)? {
            return Err(invalid());
        }
        Ok(Some(IntegrationCandidatePublicationInspection {
            record,
            stage_source,
            published,
            bytes,
            historical_data_only: true,
            non_atomic: true,
            execution_available: false,
        }))
    }
}
