//! Canonical, bounded framing. Integrity hashes deliberately confer no authority.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "snake_case",
    tag = "kind",
    content = "value",
    deny_unknown_fields
)]
enum Event {
    Intent(Box<FrozenInstallPublicationInput>),
    StoppedBeforeReplacement,
    RecoveryRequired,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    request_id: Uuid,
    journal_nonce: Uuid,
    sequence: u64,
    previous_digest: Option<String>,
    publication_digest: String,
    event: Event,
    record_digest: String,
}
pub(super) struct EncodedRecord {
    pub bytes: Vec<u8>,
    pub receipt: InstallJournalReceipt,
}
fn hash(domain: &[u8], value: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(persist)?;
    if bytes.len() > MAX_RECORD {
        return Err(refusal("journal record exceeds its fixed bound"));
    }
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
pub(super) fn publication_digest(input: &FrozenInstallPublicationInput) -> Result<String> {
    let mut unsigned = input.clone();
    unsigned.publication_digest.clear();
    hash(
        b"CodeSwitchOS/external-install-publication-input/v1\0",
        &unsigned,
    )
}
fn record_digest(record: &Record) -> Result<String> {
    let mut unsigned = record.clone();
    unsigned.record_digest.clear();
    hash(
        b"CodeSwitchOS/external-install-journal-record/v1\0",
        &unsigned,
    )
}
fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn validate_input(value: &FrozenInstallPublicationInput) -> Result<()> {
    let id = value.owner.request_id;
    let input = &value.inputs;
    let mut recomputed = input.clone();
    super::super::inputs::bind_digest(&mut recomputed)?;
    if value.format != 1
        || id.is_nil()
        || value.owner.core_instance.is_nil()
        || value.owner.core_generation == 0
        || value.owner.preparation_nonce.is_nil()
        || value.owner.preservation_nonce.is_nil()
        || value.journal.nonce.is_nil()
        || value.journal.exclusion.request_id != id
        || value.journal.exclusion.operation_id.is_nil()
        || value.journal.exclusion.revision != 1
        || !is_hash(&value.journal.exclusion.intent_digest)
        || value.journal.exclusion.replacement_available
        || value.journal.inode == 0
        || value.journal.directory.inode == 0
        || !value.journal.directory.path.is_absolute()
        || value.journal.directory.path.as_os_str().len() > 4096
        || [
            input.request_id,
            input.preparation.request_id,
            input.preservation.request_id,
            input.recovery_backup.request_id,
        ]
        .iter()
        .any(|request| *request != id)
        || !is_hash(&value.owner.artifact_sha256)
        || !is_hash(&input.digest)
        || recomputed != *input
        || !is_hash(&input.backup_package_digest)
        || !is_hash(&input.manifest.digest)
        || !is_hash(&input.recovery_backup.database_sha256)
        || !is_hash(&input.preservation.source.inventory_sha256)
        || !is_hash(&input.preservation.source.executable_sha256)
        || input.preparation.status != BundlePreparationStatus::Verified
        || input.preservation.status != PreviousBundleStatus::Preserved
        || input
            .preparation
            .tree
            .as_ref()
            .is_none_or(|t| !is_hash(&t.inventory_sha256))
        || input
            .preservation
            .tree
            .as_ref()
            .is_none_or(|t| !is_hash(&t.inventory_sha256))
        || input.acknowledgment_available
        || input.replacement_available
        || input.execution_available
        || input.preparation.execution_available
        || input.preservation.execution_available
        || input.recovery_backup.execution_available
        || value.approval_available
        || value.replacement_available
        || publication_digest(value)? != value.publication_digest
    {
        return Err(refusal("external publication input is invalid"));
    }
    Ok(())
}
fn state(event: &Event) -> InstallJournalObservedState {
    match event {
        Event::Intent(_) => InstallJournalObservedState::IntentRecorded,
        Event::StoppedBeforeReplacement => InstallJournalObservedState::StoppedBeforeReplacement,
        Event::RecoveryRequired => InstallJournalObservedState::RecoveryRequired,
    }
}
fn encode(mut value: Record) -> Result<EncodedRecord> {
    value.record_digest = record_digest(&value)?;
    let body = serde_json::to_vec(&value).map_err(persist)?;
    if body.len() > MAX_RECORD {
        return Err(refusal("journal frame is too large"));
    }
    let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
    bytes.extend(body);
    Ok(EncodedRecord {
        bytes,
        receipt: InstallJournalReceipt {
            request_id: value.request_id,
            sequence: value.sequence,
            record_digest: value.record_digest,
            publication_digest: value.publication_digest,
            state: state(&value.event),
            replacement_available: false,
        },
    })
}
pub(super) fn encode_first(input: &FrozenInstallPublicationInput) -> Result<EncodedRecord> {
    validate_input(input)?;
    encode(Record {
        format: 1,
        request_id: input.request_id(),
        journal_nonce: input.journal.nonce,
        sequence: 1,
        previous_digest: None,
        publication_digest: input.digest().into(),
        event: Event::Intent(Box::new(input.clone())),
        record_digest: String::new(),
    })
}
pub(super) fn encode_terminal(
    input: &FrozenInstallPublicationInput,
    previous: &InstallJournalReceipt,
    state: InstallJournalObservedState,
) -> Result<EncodedRecord> {
    validate_input(input)?;
    if previous.sequence != 1
        || previous.request_id != input.request_id()
        || previous.publication_digest != input.digest()
        || !is_hash(&previous.record_digest)
        || previous.state != InstallJournalObservedState::IntentRecorded
        || previous.replacement_available
    {
        return Err(refusal("journal original intent receipt differs"));
    }
    let event = match state {
        InstallJournalObservedState::StoppedBeforeReplacement => Event::StoppedBeforeReplacement,
        InstallJournalObservedState::RecoveryRequired => Event::RecoveryRequired,
        _ => return Err(refusal("journal terminal state is unsupported")),
    };
    encode(Record {
        format: 1,
        request_id: input.request_id(),
        journal_nonce: input.journal.nonce,
        sequence: 2,
        previous_digest: Some(previous.record_digest.clone()),
        publication_digest: input.digest().into(),
        event,
        record_digest: String::new(),
    })
}
fn parse(bytes: &[u8], id: Uuid) -> Result<Vec<Record>> {
    if bytes.is_empty() || bytes.len() > MAX_JOURNAL {
        return Err(refusal("journal is missing or oversized"));
    }
    let mut records: Vec<Record> = vec![];
    let mut remaining = bytes;
    while !remaining.is_empty() {
        if records.len() >= MAX_RECORDS || remaining.len() < 4 {
            return Err(refusal("journal framing is incomplete"));
        }
        let count =
            u32::from_be_bytes(remaining[..4].try_into().expect("checked frame length")) as usize;
        if count == 0 || count > MAX_RECORD || remaining.len() - 4 < count {
            return Err(refusal("journal frame is incomplete"));
        }
        let body = &remaining[4..4 + count];
        let record: Record =
            serde_json::from_slice(body).map_err(|_| refusal("journal encoding is invalid"))?;
        if serde_json::to_vec(&record).map_err(persist)? != body
            || record.format != 1
            || record.request_id != id
            || record.journal_nonce.is_nil()
            || record.sequence != records.len() as u64 + 1
            || !is_hash(&record.publication_digest)
            || record_digest(&record)? != record.record_digest
        {
            return Err(refusal("journal record integrity differs"));
        }
        match (&record.event, records.last()) {
            (Event::Intent(input), None) => {
                validate_input(input)?;
                if input.request_id() != id
                    || input.journal.nonce != record.journal_nonce
                    || input.digest() != record.publication_digest
                    || record.previous_digest.is_some()
                {
                    return Err(refusal("journal original binding differs"));
                }
            }
            (Event::StoppedBeforeReplacement | Event::RecoveryRequired, Some(first)) => {
                if first.sequence != 1
                    || record.previous_digest.as_ref() != Some(&first.record_digest)
                    || record.journal_nonce != first.journal_nonce
                    || record.publication_digest != first.publication_digest
                {
                    return Err(refusal("journal terminal binding differs"));
                }
            }
            _ => return Err(refusal("journal transition is unsupported")),
        }
        records.push(record);
        remaining = &remaining[4 + count..];
    }
    Ok(records)
}
pub(super) fn inspect(bytes: Option<&[u8]>, id: Uuid) -> InstallJournalInspection {
    let records = bytes.and_then(|bytes| parse(bytes, id).ok());
    InstallJournalInspection {
        request_id: id,
        state: records
            .as_ref()
            .and_then(|r| r.last())
            .map_or(InstallJournalObservedState::MissingOrUncertain, |r| {
                state(&r.event)
            }),
        valid_records: records.as_ref().map_or(0, Vec::len),
        publication_digest: records
            .as_ref()
            .and_then(|r| r.first())
            .map(|r| r.publication_digest.clone()),
        original_owner_required: true,
        history_authenticated: false,
        approval_available: false,
        replacement_available: false,
    }
}
