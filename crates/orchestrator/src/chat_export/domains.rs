use super::{state::*, ArchiveExportRow};
use crate::{
    chat_evidence::{ChatEvidenceEvent, RawChatEvidence},
    native_process_evidence::{authenticated_query_batch, NativeProcessBatch},
    service::CoordinatorService,
    Result,
};
use codeswitch_storage::{BlobStore, EventRecord};
use serde_json::{json, Value};
use uuid::Uuid;

/// Read-only portable provenance. It cannot carry a process, writer, grant,
/// native dispatch permit or callback.
pub enum ArchiveExportSource {
    Ordinary(Box<ChatEvidenceEvent>),
    Native {
        domain: &'static str,
        project_id: Uuid,
        event_id: Uuid,
        original_request_id: Uuid,
        source_digest: String,
        affected_objects: Value,
        omissions: Vec<String>,
    },
}
pub(super) fn read(
    service: &CoordinatorService,
    project: Uuid,
    lifecycle: u64,
    row: EventRecord,
    blobs: &BlobStore,
) -> Result<ArchiveExportRow> {
    if row.kind == crate::chat_evidence::EVENT_KIND {
        let candidate: ChatEvidenceEvent =
            serde_json::from_value(row.payload.clone()).map_err(persist)?;
        let (sequence, event) = crate::chat_evidence_query::exact_event(
            service,
            project,
            candidate.identity.conversation_id,
            candidate.command_id,
            candidate.event_id,
        )?;
        if sequence != row.sequence || serde_json::to_value(&event).map_err(persist)? != row.payload
        {
            return Err(invalid("The original export event changed."));
        }
        let raw = match &event.raw {
            RawChatEvidence::Captured { blob, .. } => {
                if blob.size > 2 * 1024 * 1024 {
                    return Err(invalid(
                        "The retained blob exceeds the canonical event contract.",
                    ));
                }
                let bytes = blobs.get(blob).map_err(persist)?;
                codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
                Some(bytes)
            }
            _ => None,
        };
        // Preserve exact v1 canonical entry bytes for existing previews/saves.
        let normalized=serde_json::to_vec(&json!({"format":"codeswitchos.ordinary-history.event.v1","sourceSequence":sequence,"event":event,"executionAvailable":false})).map_err(persist)?;
        return Ok(ArchiveExportRow {
            sequence,
            source: ArchiveExportSource::Ordinary(Box::new(event)),
            normalized,
            raw,
        });
    }
    let (domain, original_request_id, payload, affected_objects, omissions) = match row
        .kind
        .as_str()
    {
        "learningProposalStaged" => {
            let value = crate::learning::export::export_observation(service, project, &row, blobs)?;
            let reference = &value.receipt.request.reference;
            let affected = json!({"proposalId":reference.proposal_id,"version":reference.version,"candidateDigest":reference.candidate_digest});
            let request = value.receipt.request.command_id;
            let omissions = value.omissions.clone();
            (
                "stagedLearningProposal",
                request,
                serde_json::to_value(value).map_err(persist)?,
                affected,
                omissions,
            )
        }
        "fileEntryOperation" => {
            let value =
                crate::file_operations::evidence::export_observation(service, project, &row)?;
            let affected = json!({"workingCopyId":value.working_copy_id,"sourcePath":value.path,"destinationPath":value.destination});
            ("nativeFileOperation",value.reference.request_id,serde_json::to_value(value).map_err(persist)?,affected,
             vec!["Original native Explorer observation only. File contents, editor saves, provider edits and present filesystem state are not exported.".into()])
        }
        "integrationCheckProgress" => {
            let value = crate::integration_check_evidence::export_observation(
                service,
                project,
                lifecycle,
                row.clone(),
            )?;
            let affected = json!({"checkId":value.check_id,"definitionRevision":value.definition_revision,"relativeCwd":value.relative_cwd});
            let omissions = value.omissions.clone();
            (
                "nativeCheckObservation",
                value.reference.batch_id,
                serde_json::to_value(value).map_err(persist)?,
                affected,
                omissions,
            )
        }
        "nativeProcessEvidence" => {
            let candidate: NativeProcessBatch =
                serde_json::from_value(row.payload.clone()).map_err(persist)?;
            let (batch, original) =
                authenticated_query_batch(&service.store, project, candidate.receipt.command_id)?
                    .ok_or_else(|| invalid("Original process export evidence is unavailable."))?;
            if original != row || serde_json::to_value(&batch).map_err(persist)? != row.payload {
                return Err(invalid("Original process export evidence changed."));
            }
            ("nativeProcessObservation",batch.receipt.command_id,
             serde_json::to_value(&batch).map_err(persist)?,json!({"processRunId":batch.receipt.process_run_id}),
             vec!["Only recorded native launch/leader observations are exported. Shell transcripts and typed shell commands were not retained. Descendant settlement remains unverified.".into()])
        }
        _ => return Err(invalid("Unsupported native export source.")),
    };
    let event_id = Uuid::parse_str(&row.id).map_err(persist)?;
    let source_digest = digest(&row)?;
    let normalized=serde_json::to_vec(&json!({"format":"codeswitchos.project-evidence.entry.v1",
        "domain":domain,"sourceSequence":row.sequence,"projectId":project,"sourceEventId":event_id,
        "originalRequestId":original_request_id,"recordedAt":row.recorded_at,"sourceDigest":source_digest,
        "observation":payload,"affectedObjects":affected_objects,"omissions":omissions,"executionAvailable":false})).map_err(persist)?;
    Ok(ArchiveExportRow {
        sequence: row.sequence,
        source: ArchiveExportSource::Native {
            domain,
            project_id: project,
            event_id,
            original_request_id,
            source_digest,
            affected_objects,
            omissions,
        },
        normalized,
        raw: None,
    })
}
