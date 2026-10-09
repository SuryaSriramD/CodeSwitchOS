//! Read-only original staged learning evidence. Saved proposals are declarations,
//! not proof of evaluation, promotion, current selection, or execution authority.
use super::*;
use codeswitch_storage::{EventRecord, InventoryOwnership};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningExportObservation {
    pub format: u32,
    pub receipt: LearningReceipt,
    pub candidate: Option<LearningCandidate>,
    pub candidate_bytes: LearningAvailability,
    pub omissions: Vec<String>,
    pub historical_data_only: bool,
    pub execution_available: bool,
}

/// The export worker holds the Core/lifecycle and bounded-read gates. The exact
/// original command, immutable event and project inventory must all agree before
/// any metadata blob is opened. Later proposal revisions never replace this one.
pub(crate) fn export_observation(
    service: &CoordinatorService,
    project: Uuid,
    row: &EventRecord,
    blobs: &BlobStore,
) -> Result<LearningExportObservation> {
    if project.is_nil() || row.kind != "learningProposalStaged" || row.sequence == 0 {
        return Err(invalid());
    }
    let head: ledger::Head = serde_json::from_value(row.payload.clone()).map_err(|_| invalid())?;
    ledger::valid(&head)?;
    let reference = &head.request.reference;
    if reference.project_id != project
        || row.project_id != ledger::key(project, reference.proposal_id)
    {
        return Err(invalid());
    }
    let saved = ledger::read_receipt(
        &service.store,
        project,
        reference.proposal_id,
        head.request.command_id,
    )?
    .ok_or_else(invalid)?;
    let proof = service
        .store
        .authenticated_command_projection(&row.project_id, &saved.source.command_id)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if proof.ownership != InventoryOwnership::project(project.to_string())
        || service
            .store
            .event_ownership(row.sequence)
            .map_err(persist)?
            != Some(InventoryOwnership::project(project.to_string()))
        || proof.projection != row.payload
        || proof.result.revision != reference.version
        || proof.result.first_sequence != Some(row.sequence)
        || proof.result.last_sequence != Some(row.sequence)
        || saved.head != head
        || saved.source.event_id != row.id
        || saved.source.event_sequence != row.sequence
    {
        return Err(invalid());
    }
    let original = service
        .store
        .load_command_evidence(&row.project_id, &saved.source.command_id)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if original.events.len() != 1 || original.events.first() != Some(row) {
        return Err(invalid());
    }
    let candidate = load_candidate(&head, blobs).ok();
    let mut omissions = vec![
        "Original user-staged proposal only. Risk and confidence are the author's declarations; evaluation, promotion, active selection and later memory controls are not established by this record.".into(),
        "Evidence and Skill bundle references are retained, but their content is not copied by this adapter. Referenced content may have been deleted, redacted, superseded or made unavailable.".into(),
    ];
    let candidate_bytes = if let Some(value) = &candidate {
        codeswitch_storage::screen_bytes(&bounded_json(value, METADATA_BYTES)?).map_err(persist)?;
        LearningAvailability::Intact
    } else {
        omissions.push("The original candidate body is missing or cannot be authenticated. Its receipt and references remain historical evidence; no text was reconstructed.".into());
        LearningAvailability::Unavailable
    };
    Ok(LearningExportObservation {
        format: 1,
        receipt: ledger::receipt(&saved, true),
        candidate,
        candidate_bytes,
        omissions,
        historical_data_only: true,
        execution_available: false,
    })
}
