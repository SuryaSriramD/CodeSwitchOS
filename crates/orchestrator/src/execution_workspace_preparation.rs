//! Original preparation metadata and exact companion values. Prepared display
//! states remain recovery obligations: no filesystem identity is checked here.
use super::*;
const JOB: &str = "workspace.preparation.v1.";
const INDEX: &str = "workspace.preparation.index.v1";
const VALIDATION: &str = "validation.workspace.v1.";
const INTEGRATION: &str = "integration.workspace.v1.";
const CONSUMPTION: &str = "artifact.consumption.v1.";
pub(super) fn step(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<bool> {
    let key = o.primary_key();
    if key.starts_with(JOB) {
        job(h, o, core)?;
    } else if key.starts_with(VALIDATION) {
        preparation(h, o, false)?;
    } else if key.starts_with(INTEGRATION) {
        preparation(h, o, true)?;
    } else if key.starts_with(CONSUMPTION) {
        consumption(h, o, core)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}
fn job(h: &mut History, o: &ExecutionContinuityOriginal, core: &ExecutionSnapshot) -> Result<()> {
    let id = key_id(o.primary_key(), JOB)?;
    let v = o.projection();
    let view = field(v, "view")?;
    let typed: crate::workspace_jobs::WorkspacePreparationView = canonical(view)?;
    require(
        typed.job_id == id
            && typed.revision == o.result().revision
            && !typed.execution_eligible
            && valid_hash(string(v, "request_digest")?),
    )?;
    require(
        id == derived_id(&format!(
            "CodeSwitchOS/workspace-job/v1/{}/{}",
            typed.project_id, typed.request.command_id
        )),
    )?;
    let root = std::path::Path::new(string(v, "app_root")?);
    let request_digest = if let Some(input) = v.get("dependency") {
        let input: crate::artifact_dependencies::DependencyJobInput = canonical(input)?;
        hash(&("dependency-input-v1", &typed.request, root, &input))?
    } else {
        hash(&(&typed.request, root))?
    };
    require(request_digest == string(v, "request_digest")?)?;
    if let Some(prior) = h.prior(o.primary_key()) {
        equal_except(
            &prior.value,
            v,
            &[
                "view",
                "mount",
                "prepare",
                "allocation",
                "lifecycle_operations",
                "stage_evidence",
            ],
        )?;
        equal_except(
            field(&prior.value, "view")?,
            view,
            &["revision", "stage", "status"],
        )?;
        require(o.command_id().starts_with(&format!("workspace-job-{id}-")))?;
    } else {
        require(
            o.command_id() == typed.request.command_id
                && typed.revision == 1
                && string(view, "stage")? == "journaled"
                && string(view, "status")? == "pending",
        )?;
        same_core(view, "originatingCore", "originatingGeneration", core)?;
        let mut index = h
            .prior(INDEX)
            .map(|p| p.value.clone())
            .unwrap_or_else(|| json!({"revision":0,"jobs":[]}));
        let revision = index["revision"]
            .as_u64()
            .ok_or_else(invalid)?
            .checked_add(1)
            .ok_or_else(invalid)?;
        let jobs = index["jobs"].as_array_mut().ok_or_else(invalid)?;
        require(jobs.len() < 64 && !jobs.contains(&json!(id)))?;
        jobs.push(json!(id));
        index["revision"] = json!(revision);
        h.insert(INDEX.into(), revision, index)?;
        let baseline_key = format!(
            "workspace.team-baseline.v1.{}.{}",
            typed.team_id, typed.request.approved_plan_hash
        );
        let baseline = json!({"revision":1,"project_id":typed.project_id,"team_id":typed.team_id,"plan_hash":typed.request.approved_plan_hash,"capture_id":typed.capture_id,"snapshot_id":typed.snapshot_id,"capture_digest":typed.capture_digest});
        if h.prior(&baseline_key).is_some() {
            h.require_value(&baseline_key, &baseline)?;
        } else {
            h.insert(baseline_key, 1, baseline)?;
        }
        if let Some(input) = v.get("dependency") {
            require(!input.is_null())?;
            h.insert(format!("workspace.dependency-input.v1.{}",typed.workspace_id),1,json!({"revision":1,"jobId":id,"commandId":typed.request.command_id,"workspaceId":typed.workspace_id,"input":input}))?;
        }
    }
    one_event(
        o,
        &typed.project_id.to_string(),
        if typed.revision == 1 {
            "workspacePreparationCreated"
        } else {
            "workspacePreparationAdvanced"
        },
        &json!({"jobId":id,"revision":typed.revision,"stage":typed.stage,"status":typed.status,"executionEligible":false}),
    )?;
    h.primary(o, Some(WorkspaceReservationKind::AssignmentPreparation))
}
fn phases(record: &Value, revision: u64) -> Result<()> {
    let phases = [
        "intent",
        "sourceAuthenticated",
        "preparationEntering",
        "preparedEvidence",
        "prepared",
    ];
    require((1..=5).contains(&revision) && number(record, "revision")? == revision)?;
    require(
        string(record, "phase")? == phases[(revision - 1) as usize]
            && field(record, "executionAvailable")? == &json!(false),
    )
}
fn preparation(h: &mut History, o: &ExecutionContinuityOriginal, integration: bool) -> Result<()> {
    let prefix = if integration { INTEGRATION } else { VALIDATION };
    let id = key_id(o.primary_key(), prefix)?;
    let v = o.projection();
    only_fields(v, &["ownerNonce", "immutableDigest", "record"])?;
    value_id(field(v, "ownerNonce")?)?;
    let r = field(v, "record")?;
    let revision = o.result().revision;
    phases(r, revision)?;
    require(value_id(field(r, "workspaceId")?)? == id)?;
    let (stem, event_kind, immutable, binding_key, binding, bind_stream, bind_event) =
        if integration {
            let t: crate::managed_workspace::integration::IntegrationWorkspaceRecord =
                canonical(r)?;
            let digest = hash(&(
                &t.workspace_id,
                &t.command,
                &t.requested_by,
                &t.source_candidate,
                &t.source_receipt,
                &t.source_scopes,
                &t.destination_volume,
                &t.volume_size_mib,
                &t.policy,
                &t.lifecycle_operation_id,
            ))?;
            let project = t.command.selection.expected_project_id;
            let candidate = t.command.candidate_id;
            (
                "integration-workspace",
                "integrationWorkspaceProgress",
                digest,
                format!("integration.workspace.candidate.v1.{project}.{candidate}"),
                json!({"revision":1,"projectId":project,"candidateId":candidate,"commandId":t.command.command_id,"workspaceId":id}),
                format!("integration-workspace-candidate:{project}:{candidate}"),
                "integrationWorkspaceBound",
            )
        } else {
            let t: crate::managed_workspace::validation::ValidationWorkspaceRecord = canonical(r)?;
            let digest = hash(&(
                &t.workspace_id,
                &t.command,
                &t.source_request,
                &t.source_receipt,
                &t.source_volume_id,
                &t.destination_volume,
                &t.volume_size_mib,
                &t.policy,
                &t.lifecycle_operation_id,
            ))?;
            let request = t.command.check_request_id;
            (
                "validation-workspace",
                "validationWorkspaceProgress",
                digest,
                format!("validation.workspace.request.v1.{request}"),
                json!({"revision":1,"requestId":request,"commandId":t.command.command_id,"workspaceId":id}),
                format!("validation-workspace-request:{request}"),
                "validationWorkspaceBound",
            )
        };
    require(
        string(v, "immutableDigest")? == immutable
            && o.command_id() == format!("{stem}:{id}:{revision}"),
    )?;
    if let Some(prior) = h.prior(o.primary_key()) {
        equal_except(&prior.value, v, &["record"])?;
        equal_except(
            field(&prior.value, "record")?,
            r,
            &["revision", "phase", "observation", "lifecycleSettlement"],
        )?;
        h.require_value(&binding_key, &binding)?;
        require(o.events().len() == 1)?;
    } else {
        require(revision == 1 && o.events().len() == 2)?;
        h.insert(binding_key, 1, binding.clone())?;
        event(o, 1, &bind_stream, bind_event, &binding)?;
    }
    event(o, 0, &format!("{stem}:{id}"), event_kind, v)?;
    h.primary(
        o,
        Some(if integration {
            WorkspaceReservationKind::IntegrationPreparation
        } else {
            WorkspaceReservationKind::ValidationPreparation
        }),
    )
}
fn consumption(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<()> {
    let id = key_id(o.primary_key(), CONSUMPTION)?;
    let v = o.projection();
    only_fields(v, &["nonce", "record"])?;
    value_id(field(v, "nonce")?)?;
    let r = field(v, "record")?;
    let typed: crate::managed_workspace::consumption::ArtifactConsumptionRecord = canonical(r)?;
    let revision = o.result().revision;
    phases(r, revision)?;
    require(
        typed.workspace_id == id
            && o.command_id() == format!("artifact-consumption:{id}:{revision}"),
    )?;
    same_core(r, "coreInstance", "coreGeneration", core)?;
    if let Some(prior) = h.prior(o.primary_key()) {
        equal_except(&prior.value, v, &["record"])?;
        equal_except(
            field(&prior.value, "record")?,
            r,
            &[
                "revision",
                "phase",
                "observation",
                "repository",
                "settlement",
            ],
        )?;
    } else {
        require(revision == 1)?;
    }
    let input_key = format!("workspace.dependency-input.v1.{id}");
    let input = h.prior(&input_key).ok_or_else(invalid)?;
    require(
        field(&input.value, "jobId")? == &json!(typed.job_id)
            && field(&input.value, "input")? == field(r, "input")?,
    )?;
    if revision == 5 {
        let repository = typed.repository.as_ref().ok_or_else(invalid)?;
        require(
            repository.revision == 1
                && repository.binding.workspace_id == id
                && !repository.execution_eligible,
        )?;
        h.insert(
            format!("{}{id}", resources::REPOSITORY),
            1,
            json!({"snapshot":repository,"digest":hash(&typed)?,"active_command":Value::Null}),
        )?;
    }
    one_event(
        o,
        &format!("artifact-consumption:{id}"),
        "artifactConsumed",
        v,
    )?;
    h.primary(o, Some(WorkspaceReservationKind::DependencyConsumption))
}
