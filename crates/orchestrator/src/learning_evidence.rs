use super::*;
use crate::{project_history, skills};
#[derive(Clone)]
pub(super) enum Retained {
    History(Box<project_history::learning::Source>),
    Skill(Box<skills::learning::Source>),
    Native(Box<native::LearningNativeObservation>),
}
impl Retained {
    pub fn view(&self) -> LearningEvidence {
        match self {
            Self::Native(s) => LearningEvidence::NativeObservation {
                observation: (**s).clone(),
            },
            Self::History(s) => LearningEvidence::ImportedHistorySection {
                pin: s.pin.clone(),
                blob: s.blob.clone(),
                import_source: s.import_source.clone(),
                section_event_id: s.section_event_id.clone(),
                section_event_sequence: s.section_event_sequence,
                byte_start: s.start,
                byte_end: s.end,
            },
            Self::Skill(s) => LearningEvidence::SkillVersion {
                reference: s.reference.clone(),
                blob: s.blob.clone(),
                import_source: s.import_source.clone(),
            },
        }
    }
    pub fn authenticate_bytes(&self, blobs: &BlobStore) -> Result<()> {
        match self {
            Self::Native(s) => native::validate(s),
            Self::History(s) => project_history::learning::authenticate_bytes(s, blobs),
            Self::Skill(s) => skills::learning::authenticate_bytes(s, blobs),
        }
    }
    pub fn still_current(&self, current: &Self) -> bool {
        self.view() == current.view()
            && match (self, current) {
                (Self::History(a), Self::History(b)) => a.head_source == b.head_source,
                (Self::Skill(a), Self::Skill(b)) => a.head_source == b.head_source,
                (Self::Native(a), Self::Native(b)) => a == b,
                _ => false,
            }
    }
}
pub(super) fn resolve(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
    request: &LearningEvidenceRequest,
) -> Result<Retained> {
    match request {
        LearningEvidenceRequest::NativeObservation { pin } => Ok(Retained::Native(Box::new(
            native::resolve_scoped(service, gate, session, blobs, project, pin)?,
        ))),
        LearningEvidenceRequest::ImportedHistorySection { pin } => Ok(Retained::History(Box::new(
            project_history::learning::source(service, project, pin)?,
        ))),
        LearningEvidenceRequest::SkillVersion { reference } => Ok(Retained::Skill(Box::new(
            skills::learning::source(service, project, reference)?,
        ))),
    }
}
pub(super) fn request(e: &LearningEvidence) -> LearningEvidenceRequest {
    match e {
        LearningEvidence::NativeObservation { observation } => {
            LearningEvidenceRequest::NativeObservation {
                pin: observation.pin.clone(),
            }
        }
        LearningEvidence::ImportedHistorySection { pin, .. } => {
            LearningEvidenceRequest::ImportedHistorySection { pin: pin.clone() }
        }
        LearningEvidence::SkillVersion { reference, .. } => LearningEvidenceRequest::SkillVersion {
            reference: reference.clone(),
        },
    }
}
pub(super) fn blob(e: &LearningEvidence) -> Option<&BlobRef> {
    match e {
        LearningEvidence::ImportedHistorySection { blob, .. }
        | LearningEvidence::SkillVersion { blob, .. } => Some(blob),
        // Native observations may retain multiple source bodies. Use
        // source_resources for complete reachability, not this legacy single blob.
        LearningEvidence::NativeObservation { .. } => None,
    }
}
/// Full authenticated source reachability; old single-blob evidence keeps the
/// exact existing inventory bytes. Fresh publication still rechecks the source.
pub(super) fn source_resources(e: &LearningEvidence) -> Result<Vec<BlobRef>> {
    match e {
        LearningEvidence::NativeObservation { observation } => {
            native::validate(observation)?;
            native::source_resources(&observation.pin)
        }
        _ => Ok(blob(e).cloned().into_iter().collect()),
    }
}
pub(super) fn validate_request(r: &LearningEvidenceRequest) -> Result<()> {
    match r {
        LearningEvidenceRequest::NativeObservation { pin } => native::validate_pin(pin),
        LearningEvidenceRequest::ImportedHistorySection { pin } => {
            if pin.conversation_id.is_nil()
                || !digest(&pin.raw_hash)
                || !digest(&pin.section_hash)
                || pin.section_index > project_history::learning::MAX_SECTION_INDEX
            {
                return Err(invalid());
            }
            Ok(())
        }
        LearningEvidenceRequest::SkillVersion { reference } => {
            skills::learning::validate_reference(reference)
        }
    }
}
pub(super) fn validate(e: &LearningEvidence) -> Result<()> {
    validate_request(&request(e))?;
    if let Some(blob) = blob(e) {
        valid_blob(blob, skills::learning::MAX_BYTES)?;
    }
    match e {
        LearningEvidence::NativeObservation { observation } => native::validate(observation)?,
        LearningEvidence::ImportedHistorySection {
            pin,
            blob,
            import_source,
            section_event_id,
            section_event_sequence,
            byte_start,
            byte_end,
        } => {
            if pin.raw_hash != blob.hash
                || blob.size > project_history::learning::MAX_RAW_BYTES as u64
                || byte_start >= byte_end
                || byte_end - byte_start > 16 * 1024
                || *byte_end as u64 > blob.size
                || Uuid::parse_str(section_event_id).is_err()
                || *section_event_sequence == 0
                || *section_event_sequence > MAX_REV
            {
                return Err(invalid());
            }
            source_fields(
                &import_source.command_id,
                &import_source.event_id,
                import_source.event_sequence,
                import_source.revision,
            )?;
        }
        LearningEvidence::SkillVersion { import_source, .. } => source_fields(
            &import_source.command_id,
            &import_source.event_id,
            import_source.event_sequence,
            import_source.revision,
        )?,
    }
    Ok(())
}
fn source_fields(command: &str, event: &str, sequence: u64, revision: u64) -> Result<()> {
    if command.is_empty()
        || command.len() > 256
        || Uuid::parse_str(event).is_err()
        || sequence == 0
        || sequence > MAX_REV
        || revision == 0
        || revision > MAX_REV
    {
        return Err(invalid());
    }
    Ok(())
}
