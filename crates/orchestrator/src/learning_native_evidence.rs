//! Original native evidence selected explicitly for a user-authored proposal.
//! The retained normalized observation is bounded data, never tool authority.
use super::*;
use crate::{
    file_operations::evidence::FileEvidenceRef, integration_check_evidence::NativeCheckEvidenceRef,
    native_process_evidence_query::NativeProcessEvidenceRef,
};

pub const MAX_BYTES: usize = 16 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LearningNativePin {
    OrdinaryChat {
        conversation_id: Uuid,
        command_id: Uuid,
        event_id: Uuid,
    },
    File {
        reference: FileEvidenceRef,
    },
    Check {
        reference: NativeCheckEvidenceRef,
    },
    Process {
        reference: NativeProcessEvidenceRef,
    },
    Checkpoint {
        reference: Box<super::LearningCheckpointReference>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningNativeObservation {
    pub format: u32,
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub pin: LearningNativePin,
    /// Complete normalized selected observation. Large sources are refused,
    /// rather than silently selecting an excerpt that changes the evidence.
    pub context: String,
    pub context_digest: String,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
fn checked(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(invalid())
    }
}
pub(super) fn validate_pin(pin: &LearningNativePin) -> Result<()> {
    match pin {
        LearningNativePin::Checkpoint { reference } => {
            super::checkpoint::validate_reference(reference)
        }
        LearningNativePin::OrdinaryChat {
            conversation_id,
            command_id,
            event_id,
        } => checked(!conversation_id.is_nil() && !command_id.is_nil() && !event_id.is_nil()),
        LearningNativePin::File { reference } => checked(
            reference.format == 1
                && !reference.project_id.is_nil()
                && !reference.request_id.is_nil()
                && !reference.event_id.is_nil()
                && reference.event_sequence > 0
                && reference.event_sequence <= MAX_REV
                && reference.revision > 0
                && reference.revision <= MAX_REV
                && reference.original_command_id.len() <= 200
                && digest(&reference.source_digest),
        ),
        LearningNativePin::Check { reference } => checked(
            reference.format == 1
                && !reference.project_id.is_nil()
                && !reference.batch_id.is_nil()
                && !reference.event_id.is_nil()
                && reference.event_sequence > 0
                && reference.event_sequence <= MAX_REV
                && reference.revision > 0
                && reference.revision <= MAX_REV
                && reference.command_id.len() <= 256
                && digest(&reference.source_digest),
        ),
        LearningNativePin::Process { reference } => checked(
            !reference.project_id.is_nil()
                && !reference.process_run_id.is_nil()
                && !reference.command_id.is_nil()
                && !reference.event_id.is_some_and(|id| id.is_nil())
                && reference.project_sequence > 0
                && reference.project_sequence <= MAX_REV
                && (1..=6).contains(&reference.revision)
                && (reference.revision == 1) == reference.event_id.is_none()
                && digest(&reference.request_digest),
        ),
    }
}
pub(super) fn validate(value: &LearningNativeObservation) -> Result<()> {
    validate_pin(&value.pin)?;
    checked(
        value.format == 1
            && !value.project_id.is_nil()
            && value.lifecycle_generation <= MAX_REV
            && !value.execution_available
            && !value.context.is_empty()
            && value.context.len() <= MAX_BYTES
            && digest(&value.context_digest)
            && value.context_digest == format!("{:x}", Sha256::digest(value.context.as_bytes()))
            && value.omissions.len() <= 8
            && value
                .omissions
                .iter()
                .all(|v| !v.is_empty() && v.len() <= 2048),
    )?;
    let decoded: serde_json::Value = serde_json::from_str(&value.context).map_err(|_| invalid())?;
    checked(
        decoded.is_object()
            && decoded.get("executionAvailable") == Some(&serde_json::Value::Bool(false)),
    )?;
    codeswitch_storage::screen_bytes(value.context.as_bytes()).map_err(persist)?;
    if let LearningNativePin::Checkpoint { reference } = &value.pin {
        super::checkpoint::validate_projection(reference, &decoded)?;
    }
    checked(match &value.pin {
        LearningNativePin::OrdinaryChat { .. } => true,
        LearningNativePin::File { reference } => reference.project_id == value.project_id,
        LearningNativePin::Check { reference } => reference.project_id == value.project_id,
        LearningNativePin::Process { reference } => reference.project_id == value.project_id,
        LearningNativePin::Checkpoint { reference } => reference.project_id == value.project_id,
    })
}
/// Resource references are derived only for an already authenticated observation
/// or manifest. This structural helper alone establishes no source ownership;
/// all fresh publishers re-resolve the exact source under their Store gate.
pub(crate) fn source_resources(pin: &LearningNativePin) -> Result<Vec<BlobRef>> {
    validate_pin(pin)?;
    let LearningNativePin::Checkpoint { reference } = pin else {
        return Ok(Vec::new());
    };
    let mut resources = BTreeMap::new();
    for source in std::iter::once(&reference.header_source).chain(reference.handoff_source.iter()) {
        let blob = BlobRef {
            hash: source.canonical_body_sha256.clone(),
            size: source.canonical_body_bytes.parse().map_err(|_| invalid())?,
        };
        valid_blob(&blob, 128 * 1024)?;
        if resources
            .insert(blob.hash.clone(), blob.clone())
            .is_some_and(|prior| prior != blob)
        {
            return Err(invalid());
        }
    }
    Ok(resources.into_values().collect())
}

/// Caller holds its native project/Core/lifecycle dispatch gate. Exact domain
/// readers authenticate original commands and inventory before exposing bytes.
pub(crate) fn resolve(
    service: &CoordinatorService,
    project: Uuid,
    pin: &LearningNativePin,
) -> Result<LearningNativeObservation> {
    validate_pin(pin)?;
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    let (value, omissions) = match pin {
        LearningNativePin::Checkpoint { .. } => return Err(invalid()),
        LearningNativePin::OrdinaryChat {
            conversation_id,
            command_id,
            event_id,
        } => {
            let (sequence, event) = crate::chat_evidence_query::exact_event(
                service,
                project,
                *conversation_id,
                *command_id,
                *event_id,
            )?;
            (serde_json::json!({"format":"codeswitchos.learning.chat-observation.v1","sourceSequence":sequence,"event":event,"executionAvailable":false}), vec!["Original app-retained conversation evidence. Assistant/provider statements, command reports and file reports are claims, not independent native check or filesystem observations. Raw provider frames and referenced checkpoint contents are not copied.".into()])
        }
        LearningNativePin::File { reference } => {
            checked(reference.project_id == project)?;
            let result = crate::file_operations::evidence::exact_observation_under_dispatch(
                service, reference,
            )?;
            (serde_json::to_value(result).map_err(persist)?, vec!["Original native Explorer observation only. File content, provider-reported edits, editor saves and current filesystem state are not inspected; historical completion is not present writer settlement.".into()])
        }
        LearningNativePin::Check { reference } => {
            checked(reference.project_id == project)?;
            let result = crate::integration_check_evidence::exact_observation_under_dispatch(
                service,
                reference,
                lifecycle.generation,
            )?;
            let omissions = result.omissions.clone();
            (serde_json::to_value(result).map_err(persist)?, omissions)
        }
        LearningNativePin::Process { reference } => {
            checked(reference.project_id == project)?;
            let result = crate::native_process_evidence_query::exact_observation_under_dispatch(
                service,
                reference,
                lifecycle.generation,
            )?;
            (serde_json::to_value(result).map_err(persist)?, vec!["Original native process intent/leader observation only. Intent does not establish launch. Shell transcripts and typed commands are unavailable, and descendant settlement is unverified.".into()])
        }
    };
    let context = serde_json::to_string(&value).map_err(persist)?;
    let result = LearningNativeObservation {
        format: 1,
        project_id: project,
        lifecycle_generation: lifecycle.generation,
        pin: pin.clone(),
        context_digest: format!("{:x}", Sha256::digest(context.as_bytes())),
        context,
        omissions,
        execution_available: false,
    };
    validate(&result)?;
    Ok(result)
}

/// Uses the caller's existing native scope and read budget, including the final
/// outbound revalidation. No nested dispatch guard is acquired.
pub(crate) fn resolve_scoped(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
    pin: &LearningNativePin,
) -> Result<LearningNativeObservation> {
    if let LearningNativePin::Checkpoint { reference } = pin {
        super::checkpoint::resolve(service, gate, session, blobs, project, reference)
    } else {
        resolve(service, project, pin)
    }
}
