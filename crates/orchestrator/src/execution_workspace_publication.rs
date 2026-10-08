//! Fixed publication dependency journals. Exact SQL references are accounted;
//! physical blob publication, capture workers and observation owners are not
//! inferred to have ended, even after their final metadata becomes visible.
use super::*;
use crate::capture_archive::{BaselineSelection, CaptureRecord, CaptureRequest};
use crate::workspace_observation::{ObservationBinding, WorkspaceObservationRecord};
use serde::Deserialize;
const INTENT: &str = "workspace.capture-intent.v1.";
const CAPTURE: &str = "workspace.capture.v1.";
const PENDING: &str = "workspace.capture-pending.v1";
const OBSERVE_INTENT: &str = "workspace.observation-intent.v1.";
const OBSERVE_EVIDENCE: &str = "workspace.observation-evidence.v1.";
const OBSERVE: &str = "workspace.observation.v1.";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredCapture {
    capture: CaptureRecord,
    selection: BaselineSelection,
    request_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ObservationIntent {
    version: u32,
    binding: ObservationBinding,
    request_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredObservation {
    record: WorkspaceObservationRecord,
    request_digest: String,
}

pub(super) fn step(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<bool> {
    let key = o.primary_key();
    if key.starts_with(INTENT) {
        capture_intent(h, o)?;
    } else if key.starts_with(CAPTURE) {
        capture(h, o)?;
    } else if key.starts_with(OBSERVE_INTENT)
        || key.starts_with(OBSERVE_EVIDENCE)
        || key.starts_with(OBSERVE)
    {
        observation(h, o, core)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}
fn pending(h: &mut History, id: Uuid, insert: bool) -> Result<()> {
    let mut value = h
        .prior(PENDING)
        .map(|p| p.value.clone())
        .unwrap_or_else(|| json!({"revision":0,"captures":[]}));
    let revision = value["revision"]
        .as_u64()
        .ok_or_else(invalid)?
        .checked_add(1)
        .ok_or_else(invalid)?;
    let list = value["captures"].as_array_mut().ok_or_else(invalid)?;
    if insert {
        require(list.len() < 16 && !list.contains(&json!(id)))?;
        list.push(json!(id));
    } else {
        require(list.contains(&json!(id)))?;
        list.retain(|v| v != &json!(id));
    }
    value["revision"] = json!(revision);
    h.insert(PENDING.into(), revision, value)
}
fn validate_stored(v: &Value) -> Result<StoredCapture> {
    let s: StoredCapture = canonical(v)?;
    require(
        s.capture.revision == 1
            && s.capture.capture_id == s.selection.capture_id
            && s.capture.project_id == s.selection.project_id
            && s.capture.snapshot_id == s.selection.snapshot_id
            && s.capture.capture_digest == s.selection.capture_digest
            && valid_hash(&s.request_digest)
            && valid_hash(&s.capture.capture_digest)
            && valid_hash(&s.capture.archive_digest)
            && s.selection.revision > 0,
    )?;
    Ok(s)
}
fn capture_intent(h: &mut History, o: &ExecutionContinuityOriginal) -> Result<()> {
    let id = key_id(o.primary_key(), INTENT)?;
    let v = o.projection();
    only_fields(
        v,
        &[
            "revision",
            "captureId",
            "request",
            "requestDigest",
            "project",
            "projectGuard",
            "phase",
        ],
    )?;
    let request: CaptureRequest = canonical(field(v, "request")?)?;
    let project: crate::Project = canonical(field(v, "project")?)?;
    let guard: codeswitch_storage::ProjectionGuard = canonical(field(v, "projectGuard")?)?;
    require(
        project.id == request.expected_project_id.to_string()
            && std::path::Path::new(&project.root_path).is_absolute()
            && guard.key == crate::service::PROJECTION_KEY
            && guard.expected_revision > 0,
    )?;
    require(
        id == value_id(field(v, "captureId")?)?
            && id
                == derived_id(&format!(
                    "CodeSwitchOS/capture/v1/{}/{}",
                    request.expected_project_id, request.command_id
                ))
            && hash(&request)? == string(v, "requestDigest")?
            && number(v, "revision")? == o.result().revision
            && o.events().is_empty(),
    )?;
    require(string(field(v, "project")?, "id")? == request.expected_project_id.to_string())?;
    let phase = field(v, "phase")?;
    let state = string(phase, "state")?;
    let previous = h.prior(o.primary_key()).map(|p| p.value.clone());
    let suffix = match state {
        "preparing" => {
            only_fields(phase, &["state"])?;
            require(previous.is_none() && o.result().revision == 1)?;
            pending(h, id, true)?;
            "intent"
        }
        "publishing" => {
            only_fields(phase, &["state", "publication"])?;
            let old = previous.as_ref().ok_or_else(invalid)?;
            equal_except(old, v, &["revision", "phase"])?;
            require(
                string(field(old, "phase")?, "state")? == "preparing" && o.result().revision == 2,
            )?;
            let s = validate_stored(field(phase, "publication")?)?;
            require(
                s.capture.capture_id == id
                    && s.capture.project_id == request.expected_project_id
                    && s.request_digest == string(v, "requestDigest")?
                    && s.capture.limits == request.limits
                    && s.selection.revision
                        == request
                            .expected_selection_revision
                            .checked_add(1)
                            .ok_or_else(invalid)?,
            )?;
            "stage"
        }
        "interrupted" => {
            only_fields(phase, &["state", "publication"])?;
            let old = previous.as_ref().ok_or_else(invalid)?;
            equal_except(old, v, &["revision", "phase"])?;
            let old_phase = field(old, "phase")?;
            match string(old_phase, "state")? {
                "preparing" => {
                    require(o.result().revision == 2 && field(phase, "publication")?.is_null())?
                }
                "publishing" => require(
                    o.result().revision == 3
                        && field(old_phase, "publication")? == field(phase, "publication")?,
                )?,
                _ => return Err(invalid()),
            }
            pending(h, id, false)?;
            "interrupt"
        }
        _ => return Err(invalid()),
    };
    require(o.command_id() == format!("capture-journal:{id}:{suffix}"))?;
    h.primary(o, Some(WorkspaceReservationKind::CapturePublication))
}
fn capture(h: &mut History, o: &ExecutionContinuityOriginal) -> Result<()> {
    let id = key_id(o.primary_key(), CAPTURE)?;
    let s = validate_stored(o.projection())?;
    require(s.capture.capture_id == id && o.result().revision == 1)?;
    let key = format!("{INTENT}{id}");
    let mut journal = h.prior(&key).ok_or_else(invalid)?.value.clone();
    let request: CaptureRequest = canonical(field(&journal, "request")?)?;
    require(
        o.command_id() == request.command_id
            && number(&journal, "revision")? == 2
            && string(field(&journal, "phase")?, "state")? == "publishing"
            && field(field(&journal, "phase")?, "publication")? == o.projection(),
    )?;
    one_event(
        o,
        &s.capture.project_id.to_string(),
        "baselineCaptured",
        &json!({"captureId":id,"snapshotId":s.capture.snapshot_id,"captureDigest":s.capture.capture_digest,"selectionRevision":s.selection.revision,"fileCount":s.capture.file_count,"rawBytes":s.capture.raw_bytes}),
    )?;
    journal["revision"] = json!(3);
    journal["phase"] = json!({"state":"committed"});
    h.insert(key, 3, journal)?;
    pending(h, id, false)?;
    h.insert(
        format!("workspace.baseline-selection.v1.{}", s.selection.project_id),
        s.selection.revision,
        encoded(&s.selection)?,
    )?;
    h.primary(o, Some(WorkspaceReservationKind::CapturePublication))
}
fn observation(
    h: &mut History,
    o: &ExecutionContinuityOriginal,
    core: &ExecutionSnapshot,
) -> Result<()> {
    let v = o.projection();
    if o.primary_key().starts_with(OBSERVE_INTENT) {
        let id = key_id(o.primary_key(), OBSERVE_INTENT)?;
        let intent: ObservationIntent = canonical(v)?;
        let b = &intent.binding;
        require(
            intent.version == 1
                && b.observation_id == id
                && o.result().revision == 1
                && valid_hash(&intent.request_digest)
                && o.command_id() == format!("observe-intent-{id}")
                && b.execution_revision == core.revision
                && b.last_writer_generation == core.last_writer_generation,
        )?;
        same_core(field(v, "binding")?, "coreInstance", "coreGeneration", core)?;
        one_event(
            o,
            &b.allocation.binding.project_id,
            "workspaceObservationIntent",
            v,
        )?;
    } else if o.primary_key().starts_with(OBSERVE_EVIDENCE) {
        let id = key_id(o.primary_key(), OBSERVE_EVIDENCE)?;
        only_fields(v, &["version", "intentDigest", "observation"])?;
        let stored: StoredObservation = canonical(field(v, "observation")?)?;
        require(
            o.result().revision == 1
                && field(v, "version")? == &json!(1)
                && o.command_id() == format!("observe-evidence-{id}"),
        )?;
        authenticate_observation(h, &stored, id)?;
        let intent: ObservationIntent = canonical(
            &h.prior(&format!("{OBSERVE_INTENT}{id}"))
                .ok_or_else(invalid)?
                .value,
        )?;
        require(hash(&intent)? == string(v, "intentDigest")?)?;
        one_event(
            o,
            &stored.record.binding.allocation.binding.project_id,
            "workspaceObservationEvidenceExpected",
            v,
        )?;
    } else {
        let workspace = key_id(o.primary_key(), OBSERVE)?;
        let stored: StoredObservation = canonical(v)?;
        let b = &stored.record.binding;
        require(
            b.allocation.binding.workspace_id == workspace
                && b.revision == o.result().revision
                && o.command_id() == format!("observe-commit-{}", b.observation_id),
        )?;
        authenticate_observation(h, &stored, b.observation_id)?;
        let expected = h
            .prior(&format!("{OBSERVE_EVIDENCE}{}", b.observation_id))
            .ok_or_else(invalid)?;
        require(field(&expected.value, "observation")? == v)?;
        one_event(
            o,
            &b.allocation.binding.project_id,
            "workspaceEditedObserved",
            &encoded(&stored.record)?,
        )?;
    }
    h.primary(o, Some(WorkspaceReservationKind::WorkspaceObservation))
}
fn authenticate_observation(h: &History, stored: &StoredObservation, id: Uuid) -> Result<()> {
    require(
        stored.record.version == 1
            && !stored.record.execution_available
            && stored.record.binding.observation_id == id
            && valid_hash(&stored.request_digest)
            && valid_hash(&stored.record.tree_digest),
    )?;
    let intent = h
        .prior(&format!("{OBSERVE_INTENT}{id}"))
        .ok_or_else(invalid)?;
    h.require_value(
        &format!("{OBSERVE_INTENT}{id}"),
        &encoded(&ObservationIntent {
            version: 1,
            binding: stored.record.binding.clone(),
            request_digest: stored.request_digest.clone(),
        })?,
    )?;
    require(intent.revision == 1)
}
