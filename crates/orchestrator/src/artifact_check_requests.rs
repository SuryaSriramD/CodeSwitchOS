//! Exact artifact/check intents, not validation results or execution capabilities.
//! The trusted Rust user broker is the only mutation boundary. There is no IPC,
//! supervisor tool, shell conversion, blob read, resource reservation or native IO.
use super::*;
use crate::{
    plan_desktop::ProductionSelectionRequest,
    plans::{self, ApprovedAssignment, PlanRegistry, TeamPlanSnapshot, TeamPlanStatus},
    worker_artifact::{authenticated_check_input, ArtifactCheckInput, WorkerArtifactRecord},
};
use codeswitch_storage::CommandEvidence;
#[cfg(test)]
use codeswitch_storage::DispatchGuard;

pub const MAX_REQUESTS_PER_PROJECT: usize = 64;
const MAX_INTENT_BYTES: usize = 32_768;

/// Inert bindings only. Deserialization grants no user, supervisor or execution
/// authority; no renderer/provider endpoint accepts this type.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCheckRequest {
    pub command_id: Uuid,
    pub selection: ProductionSelectionRequest,
    pub expected_project_revision: u64,
    pub expected_team_revision: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub artifact: ArtifactCheckPin,
    pub check: ApprovedCheckPin,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCheckPin {
    pub artifact_id: Uuid,
    pub revision: u64,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub archive_digest: String,
    pub working_tree_digest: String,
}
impl ArtifactCheckPin {
    pub fn from_record(record: &WorkerArtifactRecord) -> Self {
        Self {
            artifact_id: record.artifact_id,
            revision: record.revision,
            snapshot_id: record.snapshot_id().into(),
            capture_digest: record.capture_digest().into(),
            archive_digest: record.archive_digest().into(),
            working_tree_digest: record.working_tree_digest.clone(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedCheckPin {
    pub check_id: Uuid,
    pub catalog_revision: u64,
    pub definition_revision: u64,
    pub definition_hash: String,
    pub authorization_generation: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactCheckState {
    PendingPrerequisites,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckWorkspaceRequirement {
    SeparateValidationAllocation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestedCheckDefinition {
    pub definition: CheckDefinition,
    pub proposed_by: CheckProvenance,
    pub proposal_source: CheckSource,
    pub approved_by: CheckProvenance,
    pub approval_source: CheckSource,
}
/// Immutable historical facts. A saved record can never recreate a workspace,
/// approval, dispatch permit, model action, execution owner or check result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCheckRecord {
    pub revision: u64,
    pub request_id: Uuid,
    pub request: ArtifactCheckRequest,
    pub requested_by: CheckProvenance,
    pub conversation_id: Uuid,
    pub supervisor_id: Uuid,
    pub supervisor_generation: u64,
    pub worker_id: Uuid,
    pub source_job_id: Uuid,
    pub source_workspace_id: Uuid,
    pub artifact_publication: CheckSource,
    pub definition: RequestedCheckDefinition,
    pub state: ArtifactCheckState,
    pub workspace_requirement: CheckWorkspaceRequirement,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCheckReceipt {
    pub record: ArtifactCheckRecord,
    pub source: CheckSource,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactCheckBlocker {
    OriginatingCoreChanged,
    ProjectOrSelectionChanged,
    PlanOrAssignmentChanged,
    RequiredDependencyMaterializationUnavailable,
    CheckApprovalChangedOrUnavailable,
    ArtifactChangedOrUnavailable,
    SeparateValidationAllocationRequired,
    NativeCheckAdmissionRequired,
}
impl ArtifactCheckBlocker {
    fn message(self) -> &'static str {
        match self {
            Self::OriginatingCoreChanged => "Original check-request core changed; history cannot resume execution",
            Self::ProjectOrSelectionChanged => "Check request project or team selection changed",
            Self::PlanOrAssignmentChanged => "Check request requires the exact current approved plan and assignment",
            Self::RequiredDependencyMaterializationUnavailable => "Exact current dependency consumption proof is required for check requests",
            Self::CheckApprovalChangedOrUnavailable => "Check request requires the exact current User-approved Worker check",
            Self::ArtifactChangedOrUnavailable => "Check request requires authenticated settled output for the exact current assignment",
            Self::SeparateValidationAllocationRequired => "A separate validation workspace allocation is required",
            Self::NativeCheckAdmissionRequired => "Separate native check admission is required",
        }
    }
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCheckView {
    pub receipt: ArtifactCheckReceipt,
    pub read_core_instance: Uuid,
    pub read_core_generation: u64,
    pub blockers: Vec<ArtifactCheckBlocker>,
    pub execution_available: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedIntent {
    record: ArtifactCheckRecord,
    request_digest: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestIndex {
    revision: u64,
    requests: Vec<Uuid>,
}

pub struct ArtifactCheckRequests<'a> {
    coordinator: &'a CoordinatorService,
}
impl CoordinatorService {
    pub fn artifact_check_requests(&self) -> ArtifactCheckRequests<'_> {
        ArtifactCheckRequests { coordinator: self }
    }
}
impl ArtifactCheckRequests<'_> {
    /// Trusted Rust user boundary only. A future supervisor tool requires its own
    /// live admitted-owner proof; it must never call this as inferred User consent.
    pub fn request_user(
        &self,
        session: &CoreSession,
        request: &ArtifactCheckRequest,
    ) -> Result<ArtifactCheckReceipt> {
        validate_request(request)?;
        let store = &self.coordinator.store;
        let gate = store.dispatch_guard().map_err(persist)?;
        let project = request.selection.expected_project_id;
        registered(self.coordinator, session, project)?;
        let mut index = read_index(store, project)?;
        let request_digest = digest(request)?;
        if let Some((saved, source)) = read_intent(store, request.command_id)? {
            if saved.request_digest != request_digest
                || !index.requests.contains(&request.command_id)
            {
                return Err(integrity());
            }
            // Historical acknowledgment only: no renewed eligibility and no
            // second intent even if current approval or selection has changed.
            return Ok(receipt(saved, source, true));
        }
        if index.requests.len() == MAX_REQUESTS_PER_PROJECT {
            return Err(capacity());
        }
        let current = self.current_inputs(session, request).map_err(blocked)?;
        let approval = current.item.approval.ok_or_else(integrity)?;
        let publication = &current.artifact.publication;
        let event = publication.events.first().ok_or_else(integrity)?;
        let record = ArtifactCheckRecord {
            revision: 1,
            request_id: request.command_id,
            request: request.clone(),
            requested_by: CheckProvenance {
                actor: CheckProvenanceActor::User,
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            conversation_id: current.team.conversation_id,
            supervisor_id: current.team.supervisor_id,
            supervisor_generation: current.team.supervisor_generation,
            worker_id: current.assignment.worker_id,
            source_job_id: current.artifact.record.source.job.job_id,
            source_workspace_id: current.artifact.record.source.job.workspace_id,
            artifact_publication: CheckSource {
                command_id: format!("artifact:{}:4", request.artifact.artifact_id),
                event_id: event.id.clone(),
                event_sequence: event.sequence,
                revision: publication.result.revision,
            },
            definition: RequestedCheckDefinition {
                definition: current.item.version.definition,
                proposed_by: current.item.version.proposed_by,
                proposal_source: current.item.version.source,
                approved_by: approval.approved_by,
                approval_source: approval.source,
            },
            state: ArtifactCheckState::PendingPrerequisites,
            workspace_requirement: CheckWorkspaceRequirement::SeparateValidationAllocation,
            execution_available: false,
        };
        let saved = SavedIntent {
            record,
            request_digest,
        };
        validate_saved(&saved)?;
        let prior_revision = index.revision;
        index.revision += 1;
        index.requests.push(request.command_id);
        let value = json(&saved)?;
        let events = [
            NewEvent::new(
                request_domain(request.command_id),
                "artifactCheckRequested",
                value.clone(),
            ),
            NewEvent::new(
                index_domain(project),
                "artifactCheckIndexChanged",
                json(&index)?,
            ),
        ];
        #[cfg(test)]
        hooks::before_commit(store, &gate, &current.guards)?;
        store
            .commit_with_updates_with_dispatch(
                &gate,
                &request_key(request.command_id),
                0,
                &intent_command(project, request.command_id),
                &value,
                &events,
                &[ProjectionUpdate {
                    key: index_key(project),
                    expected_revision: prior_revision,
                    value: json(&index)?,
                }],
                &current.guards,
            )
            .map_err(persist)?;
        #[cfg(test)]
        hooks::after_commit()?;
        let (saved, source) = read_intent(store, request.command_id)?.ok_or_else(integrity)?;
        Ok(receipt(saved, source, false))
    }
    /// Original fact lookup is allowed after selection changes/restart. The
    /// registered project and current reader core are still authenticated.
    pub fn receipt(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        command_id: Uuid,
    ) -> Result<Option<ArtifactCheckReceipt>> {
        if command_id.is_nil() {
            return Err(integrity());
        }
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        registered(self.coordinator, session, project_id)?;
        let index = read_index(store, project_id)?;
        let saved = read_intent(store, command_id)?;
        if let Some((saved, source)) = saved {
            if saved.record.request.selection.expected_project_id != project_id
                || !index.requests.contains(&command_id)
            {
                return Err(integrity());
            }
            return Ok(Some(receipt(saved, source, true)));
        }
        Ok(None)
    }
    /// Status is a bounded current observation, not a persisted validation state.
    /// Every eventual execution consumer must independently check all bindings
    /// again and obtain its separate held workspace/admission capabilities.
    pub fn inspect(&self, session: &CoreSession, request_id: Uuid) -> Result<ArtifactCheckView> {
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        let (saved, source) = read_intent(store, request_id)?.ok_or_else(integrity)?;
        let project = saved.record.request.selection.expected_project_id;
        registered(self.coordinator, session, project)?;
        if !read_index(store, project)?.requests.contains(&request_id) {
            return Err(integrity());
        }
        let mut blockers = Vec::new();
        if saved.record.requested_by.core_instance != session.instance()
            || saved.record.requested_by.core_generation != session.generation()
        {
            blockers.push(ArtifactCheckBlocker::OriginatingCoreChanged);
        }
        if let Err(blocker) = self.current_inputs(session, &saved.record.request) {
            blockers.push(blocker);
        }
        blockers.extend([
            ArtifactCheckBlocker::SeparateValidationAllocationRequired,
            ArtifactCheckBlocker::NativeCheckAdmissionRequired,
        ]);
        Ok(ArtifactCheckView {
            receipt: receipt(saved, source, true),
            read_core_instance: session.instance(),
            read_core_generation: session.generation(),
            blockers,
            execution_available: false,
        })
    }
    /// Internal fresh preparation proof. Caller holds the short Store dispatch
    /// gate through its guarded commit; never derive this from inspect booleans.
    pub(crate) fn preparation_binding(
        &self,
        session: &CoreSession,
        request_id: Uuid,
    ) -> Result<CurrentArtifactCheck> {
        let store = &self.coordinator.store;
        let (saved, source) = read_intent(store, request_id)?.ok_or_else(integrity)?;
        let project = saved.record.request.selection.expected_project_id;
        registered(self.coordinator, session, project)?;
        let index = read_index(store, project)?;
        if !index.requests.contains(&request_id)
            || saved.record.requested_by.core_instance != session.instance()
            || saved.record.requested_by.core_generation != session.generation()
        {
            return Err(blocked(ArtifactCheckBlocker::OriginatingCoreChanged));
        }
        let current = self
            .current_inputs(session, &saved.record.request)
            .map_err(blocked)?;
        let mut guards = current.guards;
        guards.extend([
            ProjectionGuard {
                key: request_key(request_id),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: index_key(project),
                expected_revision: index.revision,
            },
        ]);
        Ok(CurrentArtifactCheck {
            record: saved.record,
            source,
            guards,
            source_volume_id: current.artifact.record.source.job.volume_id,
        })
    }
    fn current_inputs(
        &self,
        session: &CoreSession,
        request: &ArtifactCheckRequest,
    ) -> std::result::Result<CurrentInputs, ArtifactCheckBlocker> {
        use ArtifactCheckBlocker::*;
        let service = self.coordinator;
        let store = &service.store;
        let mut guards = registered(service, session, request.selection.expected_project_id)
            .map_err(|_| ProjectOrSelectionChanged)?;
        let (selection, selected_guards) = service
            .selected_plan_bounded(&request.selection)
            .map_err(|_| ProjectOrSelectionChanged)?;
        if selected_guards
            .iter()
            .find(|g| g.key == PROJECTION_KEY)
            .is_none_or(|g| g.expected_revision != request.expected_project_revision)
        {
            return Err(ProjectOrSelectionChanged);
        }
        guards.extend(selected_guards);
        let team = PlanRegistry::new(store)
            .snapshot(selection.team_id)
            .map_err(|_| PlanOrAssignmentChanged)?
            .ok_or(PlanOrAssignmentChanged)?;
        let approved = team
            .approved
            .as_ref()
            .filter(|_| team.status == TeamPlanStatus::Approved)
            .ok_or(PlanOrAssignmentChanged)?;
        let assignment = approved
            .assignments
            .iter()
            .find(|a| a.id == request.assignment_id)
            .ok_or(PlanOrAssignmentChanged)?
            .clone();
        if team.revision != request.expected_team_revision
            || team.project_id != selection.project_id
            || team.conversation_id != selection.conversation_id
            || team.supervisor_id != selection.supervisor_id
            || team.supervisor_provider != selection.supervisor_provider
            || approved.revision != request.approved_plan_revision
            || approved.content_hash != request.approved_plan_hash
            || assignment.generation != request.assignment_generation
        {
            return Err(PlanOrAssignmentChanged);
        }
        guards.push(ProjectionGuard {
            key: plans::projection_key(team.team_id),
            expected_revision: team.revision,
        });
        let (catalog, _) = read_catalog(store, selection.project_id)
            .map_err(|_| CheckApprovalChangedOrUnavailable)?
            .ok_or(CheckApprovalChangedOrUnavailable)?;
        let head = catalog
            .checks
            .get(&request.check.check_id)
            .ok_or(CheckApprovalChangedOrUnavailable)?;
        if catalog.revision != request.check.catalog_revision
            || head.status != CheckStatus::Approved
            || head.definition_revision != request.check.definition_revision
            || head.definition_hash != request.check.definition_hash
            || head.authorization_generation != request.check.authorization_generation
        {
            return Err(CheckApprovalChangedOrUnavailable);
        }
        let item = authenticated_item(store, &catalog, request.check.check_id, head)
            .map_err(|_| CheckApprovalChangedOrUnavailable)?;
        if item.version.definition.target != CheckTarget::Worker || item.approval.is_none() {
            return Err(CheckApprovalChangedOrUnavailable);
        }
        guards.extend([
            ProjectionGuard {
                key: catalog_key(selection.project_id),
                expected_revision: catalog.revision,
            },
            ProjectionGuard {
                key: definition_key(
                    selection.project_id,
                    request.check.check_id,
                    head.definition_revision,
                ),
                expected_revision: 1,
            },
        ]);
        let artifact = authenticated_check_input(store, request.artifact.artifact_id)
            .map_err(|_| ArtifactChangedOrUnavailable)?;
        let job = &artifact.record.source.job;
        if ArtifactCheckPin::from_record(&artifact.record) != request.artifact
            || job.project_id != selection.project_id
            || job.team_id != selection.team_id
            || job.request.selection.expected_selection_revision != selection.revision
            || job.request.assignment_id != assignment.id
            || job.request.assignment_generation != assignment.generation
            || job.request.approved_plan_revision != approved.revision
            || job.request.approved_plan_hash != approved.content_hash
            || artifact
                .record
                .source
                .allocation
                .binding
                .assignment_id
                .as_deref()
                != Some(assignment.id.to_string().as_str())
            || artifact.record.source.observation.conflicted_path_count != 0
        {
            return Err(ArtifactChangedOrUnavailable);
        }
        let repository_input = crate::worker_repository_input::require_assignment(
            store,
            &artifact.record.source.allocation,
            Some(job),
            &assignment,
        )
        .map_err(|_| RequiredDependencyMaterializationUnavailable)?;
        if repository_input
            .pin()
            .map_err(|_| ArtifactChangedOrUnavailable)?
            != artifact.record.source.consumption
        {
            return Err(ArtifactChangedOrUnavailable);
        }
        guards.extend(
            repository_input
                .require_current(store)
                .map_err(|_| RequiredDependencyMaterializationUnavailable)?,
        );
        guards.extend(artifact.guards.clone());
        let guards = crate::worker_repository_input::unique_guards(guards)
            .map_err(|_| ArtifactChangedOrUnavailable)?;
        Ok(CurrentInputs {
            guards,
            team,
            assignment,
            item,
            artifact,
        })
    }
}
/// Authenticate historical preparation input without requiring its old core,
/// plan, approval or selection to remain current. This returns data only.
pub(crate) fn authenticated_preparation_source(
    store: &Store,
    request_id: Uuid,
) -> Result<(ArtifactCheckRecord, CheckSource)> {
    let (saved, source) = read_intent(store, request_id)?.ok_or_else(integrity)?;
    let index = read_index(store, saved.record.request.selection.expected_project_id)?;
    if !index.requests.contains(&request_id) {
        return Err(integrity());
    }
    Ok((saved.record, source))
}

/// A short-lived metadata proof, never a workspace or native execution permit.
pub(crate) struct CurrentArtifactCheck {
    pub record: ArtifactCheckRecord,
    pub source: CheckSource,
    pub guards: Vec<ProjectionGuard>,
    pub source_volume_id: Uuid,
}

struct CurrentInputs {
    guards: Vec<ProjectionGuard>,
    team: TeamPlanSnapshot,
    assignment: ApprovedAssignment,
    item: CheckCatalogItem,
    artifact: ArtifactCheckInput,
}

fn validate_request(r: &ArtifactCheckRequest) -> Result<()> {
    if json_bytes(r)? > MAX_INTENT_BYTES
        || [
            r.command_id,
            r.selection.expected_project_id,
            r.selection.expected_team_id,
            r.assignment_id,
            r.artifact.artifact_id,
            r.check.check_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        || [
            r.expected_project_revision,
            r.selection.expected_selection_revision,
            r.expected_team_revision,
            r.approved_plan_revision,
            r.assignment_generation,
            r.artifact.revision,
            r.check.catalog_revision,
            r.check.definition_revision,
            r.check.authorization_generation,
        ]
        .contains(&0)
        || r.artifact.revision > crate::worker_artifact::MAX_ARTIFACT_VERSIONS
        || r.check.definition_revision > MAX_VERSIONS
        || [
            &r.approved_plan_hash,
            &r.artifact.snapshot_id,
            &r.artifact.capture_digest,
            &r.artifact.archive_digest,
            &r.artifact.working_tree_digest,
            &r.check.definition_hash,
        ]
        .iter()
        .any(|s| !hash(s))
    {
        return Err(integrity());
    }
    Ok(())
}
fn validate_saved(s: &SavedIntent) -> Result<()> {
    validate_request(&s.record.request)?;
    let r = &s.record;
    let input = &r.request;
    if json_bytes(s)? > MAX_INTENT_BYTES
        || r.revision != 1
        || r.request_id != input.command_id
        || r.execution_available
        || [
            r.conversation_id,
            r.supervisor_id,
            r.worker_id,
            r.source_job_id,
            r.source_workspace_id,
            r.requested_by.core_instance,
        ]
        .iter()
        .any(Uuid::is_nil)
        || r.supervisor_generation == 0
        || r.requested_by.core_generation == 0
        || s.request_digest != digest(input)?
        || r.definition.definition.target != CheckTarget::Worker
        || definition_hash(
            input.selection.expected_project_id,
            input.check.check_id,
            input.check.definition_revision,
            &r.definition.definition,
        )? != input.check.definition_hash
        || r.artifact_publication.command_id != format!("artifact:{}:4", input.artifact.artifact_id)
        || r.artifact_publication.revision != 4
        || r.definition.proposal_source.revision >= r.definition.approval_source.revision
        || r.definition.approval_source.revision > input.check.catalog_revision
        || r.definition.proposal_source.command_id == r.definition.approval_source.command_id
    {
        return Err(integrity());
    }
    validate_definition(&r.definition.definition)?;
    for p in [&r.definition.proposed_by, &r.definition.approved_by] {
        if p.core_instance.is_nil() || p.core_generation == 0 {
            return Err(integrity());
        }
    }
    for source in [
        &r.artifact_publication,
        &r.definition.proposal_source,
        &r.definition.approval_source,
    ] {
        if source.event_sequence == 0
            || source.revision == 0
            || Uuid::parse_str(&source.event_id)
                .ok()
                .filter(|id| !id.is_nil() && id.to_string() == source.event_id)
                .is_none()
        {
            return Err(integrity());
        }
    }
    for source in [&r.definition.proposal_source, &r.definition.approval_source] {
        let id = source
            .command_id
            .strip_prefix("project-check:")
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(integrity)?;
        if id.is_nil() || source.command_id != command_key(id) {
            return Err(integrity());
        }
    }
    Ok(())
}
fn projection(store: &Store, key: &str) -> Result<Option<codeswitch_storage::Projection>> {
    #[cfg(test)]
    if let Some(value) = hooks::PROJECTION
        .with_borrow(|o| o.as_ref().filter(|(k, _)| k == key).map(|(_, v)| v.clone()))
    {
        return Ok(value);
    }
    store.load_projection(key).map_err(persist)
}

fn read_intent(store: &Store, id: Uuid) -> Result<Option<(SavedIntent, CheckSource)>> {
    if id.is_nil() {
        return Err(integrity());
    }
    let p = projection(store, &request_key(id))?;
    let events = store.replay(&request_domain(id), 0, 2).map_err(persist)?;
    let Some(p) = p else {
        if !events.is_empty() {
            return Err(integrity());
        }
        return Ok(None);
    };
    if json_bytes(&p.value)? > MAX_INTENT_BYTES {
        return Err(integrity());
    }
    let saved: SavedIntent = serde_json::from_value(p.value.clone()).map_err(|_| integrity())?;
    validate_saved(&saved)?;
    if p.revision != 1 || saved.record.request_id != id || events.len() != 1 {
        return Err(integrity());
    }
    let project = saved.record.request.selection.expected_project_id;
    let evidence = store
        .load_command_evidence(&request_key(id), &intent_command(project, id))
        .map_err(persist)?
        .ok_or_else(integrity)?;
    validate_evidence(&saved, &evidence)?;
    if evidence.projection != p.value || events[0] != evidence.events[0] {
        return Err(integrity());
    }
    let event = &evidence.events[0];
    Ok(Some((
        saved,
        CheckSource {
            command_id: intent_command(project, id),
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: 1,
        },
    )))
}
fn validate_evidence(saved: &SavedIntent, e: &CommandEvidence) -> Result<()> {
    let r = &saved.record;
    if e.result.revision != 1
        || e.result.duplicate
        || e.events.len() != 2
        || e.projection != json(saved)?
        || e.events[0].project_id != request_domain(r.request_id)
        || e.events[0].kind != "artifactCheckRequested"
        || e.events[0].payload != e.projection
        || e.events[1].project_id != index_domain(r.request.selection.expected_project_id)
        || e.events[1].kind != "artifactCheckIndexChanged"
    {
        return Err(integrity());
    }
    Ok(())
}
fn read_index(store: &Store, project: Uuid) -> Result<RequestIndex> {
    let projection = projection(store, &index_key(project))?;
    let commands = store
        .command_ids_with_prefix(&intent_prefix(project), MAX_REQUESTS_PER_PROJECT + 1)
        .map_err(persist)?;
    let events = store
        .replay(&index_domain(project), 0, MAX_REQUESTS_PER_PROJECT + 1)
        .map_err(persist)?;
    let Some(p) = projection else {
        if !commands.is_empty() || !events.is_empty() {
            return Err(integrity());
        }
        return Ok(RequestIndex::default());
    };
    if json_bytes(&p.value)? > 8192 {
        return Err(integrity());
    }
    let index: RequestIndex = serde_json::from_value(p.value.clone()).map_err(|_| integrity())?;
    if index.requests.is_empty()
        || index.requests.len() > MAX_REQUESTS_PER_PROJECT
        || index.revision != index.requests.len() as u64
        || p.revision != index.revision
        || events.len() != index.requests.len()
        || index.requests.iter().any(Uuid::is_nil)
        || index.requests.iter().collect::<BTreeSet<_>>().len() != index.requests.len()
    {
        return Err(integrity());
    }
    let expected_commands = index
        .requests
        .iter()
        .map(|id| intent_command(project, *id))
        .collect::<BTreeSet<_>>();
    if commands.into_iter().collect::<BTreeSet<_>>() != expected_commands {
        return Err(integrity());
    }
    for (i, id) in index.requests.iter().enumerate() {
        let (saved, _) = read_intent(store, *id)?.ok_or_else(integrity)?;
        if saved.record.request.selection.expected_project_id != project {
            return Err(integrity());
        }
        let e = store
            .load_command_evidence(&request_key(*id), &intent_command(project, *id))
            .map_err(persist)?
            .ok_or_else(integrity)?;
        let expected = RequestIndex {
            revision: (i + 1) as u64,
            requests: index.requests[..=i].to_vec(),
        };
        if e.events[1] != events[i] || e.events[1].payload != json(&expected)? {
            return Err(integrity());
        }
    }
    Ok(index)
}
fn receipt(saved: SavedIntent, source: CheckSource, duplicate: bool) -> ArtifactCheckReceipt {
    ArtifactCheckReceipt {
        record: saved.record,
        source,
        duplicate,
        execution_available: false,
    }
}
fn request_key(id: Uuid) -> String {
    format!("artifact.check.request.v1.{id}")
}
fn request_domain(id: Uuid) -> String {
    format!("artifact-check-request:{id}")
}
fn index_key(id: Uuid) -> String {
    format!("artifact.check.index.v1.{id}")
}
fn index_domain(id: Uuid) -> String {
    format!("artifact-check-index:{id}")
}
fn intent_prefix(project: Uuid) -> String {
    format!("artifact-check:{project}:")
}
fn intent_command(project: Uuid, id: Uuid) -> String {
    format!("{}{id}", intent_prefix(project))
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json(v)?).map_err(persist)?)
    ))
}
fn json_bytes(v: &impl Serialize) -> Result<usize> {
    Ok(serde_json::to_vec(v).map_err(persist)?.len())
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn blocked(b: ArtifactCheckBlocker) -> Error {
    Error::InvalidState(b.message().into())
}
fn integrity() -> Error {
    Error::InvalidState("Artifact check request evidence or binding is inconsistent".into())
}
fn capacity() -> Error {
    Error::InvalidState("Project artifact check request limit reached".into())
}

#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    use std::cell::RefCell;
    thread_local! { pub static LOST_ACK: RefCell<bool> = const { RefCell::new(false) }; pub static DRIFT_KEY: RefCell<Option<String>> = const { RefCell::new(None) }; pub static PROJECTION: RefCell<Option<(String, Option<codeswitch_storage::Projection>)>> = const { RefCell::new(None) }; }
    pub(super) fn after_commit() -> Result<()> {
        if LOST_ACK.replace(false) {
            Err(Error::Persistence(
                "Synthetic artifact check intent lost acknowledgment".into(),
            ))
        } else {
            Ok(())
        }
    }
    pub(super) fn before_commit(
        store: &Store,
        gate: &DispatchGuard<'_>,
        guards: &[ProjectionGuard],
    ) -> Result<()> {
        if let Some(key) = DRIFT_KEY.take() {
            let guard = guards.iter().find(|g| g.key == key).ok_or_else(integrity)?;
            let p = store
                .load_projection(&key)
                .map_err(persist)?
                .ok_or_else(integrity)?;
            store
                .commit_guarded_with_dispatch(
                    gate,
                    &key,
                    guard.expected_revision,
                    &Uuid::new_v4().to_string(),
                    &p.value,
                    &[],
                    &[],
                )
                .map_err(persist)?;
        }
        Ok(())
    }
}
