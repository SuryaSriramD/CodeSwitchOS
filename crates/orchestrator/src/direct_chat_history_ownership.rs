//! Conservative native observations for historical ActiveTurn reconciliation.
//!
//! Read observations remain distinct from the native-generated resolution
//! intent. The audit consumes Store-owned complete frozen-source coverage and
//! the retained native-writer union; a consuming resolution reruns classification
//! after their atomic recheck. Missing phase, body, activity or native owner is
//! never a settled/no-submission result. Resolution grants no execution lease.
#![allow(dead_code)] // Migration driver wiring and activation remain separate gates.
use super::*;
use crate::{
    project_activity::association::OriginalAssociation, working_copy::WorkingCopyBinding, Provider,
};
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveMigrationItem, ArchiveMigrationItemKind, ArchiveMigrationItemLocator,
        ArchiveSourceReceipt, RequestIdentity,
    },
    DispatchGuard, InventoryOwnership,
};

#[path = "direct_chat_history_audit.rs"]
mod audit;
#[path = "direct_chat_reservation_census.rs"]
pub(crate) mod reservation_census;
#[path = "direct_chat_history_sources.rs"]
mod sources;
pub use audit::{
    archive_activation_owner_queries, validate_archive_activation_owners, GlobalOwnershipUnknown,
    HistoricalOwnershipAudit, HistoricalOwnershipResolution, NativeArchiveWriterSettlement,
    NativeOwnerClassification, NativeOwnerObservation,
};

/// Interpretation of two exact sealed source items; not execution evidence.
/// Header copy is the conversation's copy at this revision, not necessarily
/// the original copy for an older turn after a later handoff.
pub struct HistoricalRequestObservation {
    manifest: String,
    source: ArchiveSourceReceipt,
    identity: RequestIdentity,
    header_provider: Provider,
    turn_copy_id: Option<String>,
    header_copy: Option<WorkingCopyBinding>,
    header_root: Option<PathBuf>,
}
impl HistoricalRequestObservation {
    pub fn identity(&self) -> &RequestIdentity {
        &self.identity
    }
    pub fn source(&self) -> &ArchiveSourceReceipt {
        &self.source
    }
    pub fn manifest_digest(&self) -> &str {
        &self.manifest
    }
    pub fn header_copy(&self) -> Option<&WorkingCopyBinding> {
        self.header_copy.as_ref()
    }
    pub fn turn_copy_id(&self) -> Option<&str> {
        self.turn_copy_id.as_deref()
    }
}

/// Validate only the ownership-relevant fields here. The desktop's actual DTO
/// codec still owns complete historical Conversation/Turn schema validation.
/// Never serialize these interpreted defaults as original historical bodies.
pub fn observe_archive_request(
    store: &Store,
    gate: &DispatchGuard<'_>,
    header: &ArchiveMigrationItem,
    turn: &ArchiveMigrationItem,
) -> Result<HistoricalRequestObservation> {
    store
        .validate_archive_migration_item(gate, header)
        .map_err(persistence)?;
    store
        .validate_archive_migration_item(gate, turn)
        .map_err(persistence)?;
    if header.manifest_digest() != turn.manifest_digest() || header.source() != turn.source() {
        return Err(invalid());
    }
    let (project, conversation) = match header.kind() {
        ArchiveMigrationItemKind::ConversationHeader {
            project_id,
            conversation_id,
            ..
        } => (*project_id, *conversation_id),
        _ => return Err(invalid()),
    };
    let identity = match turn.kind() {
        ArchiveMigrationItemKind::Turn {
            identity, ordinal, ..
        } if *ordinal > 0 => identity,
        _ => return Err(invalid()),
    };
    match (header.locator(), turn.locator()) {
        (
            ArchiveMigrationItemLocator::ConversationHeader {
                conversation_index: a,
            },
            ArchiveMigrationItemLocator::Turn {
                conversation_index: b,
                ..
            },
        ) if a == b => {}
        _ => return Err(invalid()),
    }
    let header_body: Value = serde_json::from_slice(header.canonical_body().ok_or_else(invalid)?)
        .map_err(persistence)?;
    let turn_body: Value =
        serde_json::from_slice(turn.canonical_body().ok_or_else(invalid)?).map_err(persistence)?;
    let fields = source_fields(project, conversation, identity, &header_body, &turn_body)?;
    Ok(HistoricalRequestObservation {
        manifest: header.manifest_digest().into(),
        source: header.source().clone(),
        identity: identity.clone(),
        header_provider: fields.header_provider,
        turn_copy_id: fields.turn_copy_id,
        header_copy: fields.header_copy,
        header_root: fields.header_root,
    })
}
struct SourceFields {
    header_provider: Provider,
    turn_copy_id: Option<String>,
    header_copy: Option<WorkingCopyBinding>,
    header_root: Option<PathBuf>,
}
fn canonical_id(value: &Value, key: &str) -> Result<Uuid> {
    let text = value.get(key).and_then(Value::as_str).ok_or_else(invalid)?;
    let id = Uuid::parse_str(text).map_err(persistence)?;
    if id.is_nil() || id.to_string() != text {
        return Err(invalid());
    }
    Ok(id)
}
fn optional_text(value: &Value, key: &str) -> Result<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() && !text.contains('\0') => {
            Ok(Some(text.clone()))
        }
        _ => Err(invalid()),
    }
}
fn source_fields(
    project: Uuid,
    conversation: Uuid,
    identity: &RequestIdentity,
    header: &Value,
    turn: &Value,
) -> Result<SourceFields> {
    identity.validate().map_err(persistence)?;
    if project != identity.project_id
        || conversation != identity.conversation_id
        || canonical_id(header, "projectId")? != project
        || canonical_id(header, "id")? != conversation
        || canonical_id(turn, "id")? != identity.turn_id
        || canonical_id(turn, "commandId")? != identity.request_id
        || header.get("turns").is_some()
    {
        return Err(invalid());
    }
    // Legacy Turn has no provider field. Conversation's absent provider defaults
    // to Codex in the actual desktop DTO. Interpret the earliest frozen header
    // only; a later handoff can change the header without changing older turns.
    if turn.get("provider").is_some() {
        return Err(invalid());
    }
    let header_provider: Provider = match header.get("provider") {
        None => Provider::Codex,
        Some(value) => serde_json::from_value(value.clone()).map_err(persistence)?,
    };
    let header_copy: Option<WorkingCopyBinding> = match header.get("workingCopy") {
        None | Some(Value::Null) => None,
        Some(value) => Some(serde_json::from_value(value.clone()).map_err(persistence)?),
    };
    if header_copy.as_ref().is_some_and(|copy| {
        copy.project_id != project
            || copy.working_copy_id.is_empty()
            || copy.root_generation.is_empty()
    }) {
        return Err(invalid());
    }
    Ok(SourceFields {
        header_provider,
        turn_copy_id: optional_text(turn, "workingCopyId")?,
        header_copy,
        header_root: optional_text(header, "workingCopyRoot")?.map(PathBuf::from),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OwnershipUnknownReason {
    MissingNativeOwner,
    UnprovenNativeOrigin,
    MissingOriginalAssociation,
    ConflictingHistoricalBinding,
    AmbiguousRequestAssociation,
    InvalidNativeOwnership,
    WriterUnresolved,
    UnknownAssociation,
}
#[derive(Debug, PartialEq, Eq)]
pub enum HistoricalOwnerState {
    Settled,
    Unresolved(BTreeSet<OwnershipUnknownReason>),
}
/// No public constructor, Clone, or Deserialize. A per-run observation alone is
/// not complete native-domain coverage and cannot create an active pointer.
struct NativeWriterObservation {
    original: Record,
    current: Record,
    original_command: codeswitch_storage::CommandEvidence,
    current_projection: codeswitch_storage::AuthenticatedLatestProjection,
}

// Only exact values captured inside the Store-owned native snapshot enter this
// decoder. Unproven originals/latest heads remain errors, never raw fallback.
fn writer_from_capture(
    entry: &codeswitch_storage::DirectChatWriterEvidence,
) -> Result<NativeWriterObservation> {
    use codeswitch_storage::{NativeCommandEvidence, NativeLatestEvidence};
    if !entry.retained_family_complete() {
        return Err(invalid());
    }
    let run = entry
        .key()
        .strip_prefix("direct.chat.writer.v1.")
        .and_then(|text| Uuid::parse_str(text).ok())
        .ok_or_else(invalid)?;
    if run.is_nil() || key(run) != entry.key() {
        return Err(invalid());
    }
    let NativeCommandEvidence::Authenticated(captured) = entry.original() else {
        return Err(invalid());
    };
    let NativeLatestEvidence::Authenticated(current_projection) = entry.latest() else {
        return Err(invalid());
    };
    let proof = captured.proof();
    let original: Record = serde_json::from_value(proof.projection.clone()).map_err(persistence)?;
    let current: Record =
        serde_json::from_value(current_projection.projection.clone()).map_err(persistence)?;
    let owner = InventoryOwnership::project(original.run.project_id.to_string());
    if captured.command_id() != format!("direct-chat-writer:{run}:1")
        || proof.ownership != owner
        || captured.projection_ownership() != &owner
        || current_projection.ownership != owner
        || current_projection.command_id != format!("direct-chat-writer:{run}:{}", current.revision)
        || original.revision != 1
        || proof.result.revision != 1
        || current.revision != current_projection.result.revision
        || original.run.id != run
        || captured.events().len() != 1
    {
        return Err(invalid());
    }
    let event = &captured.events()[0];
    if event.event().project_id != RESERVATIONS
        || event.event().kind != "directChatWriterReserved"
        || event.event().payload != serde_json::to_value(&original.run).map_err(persistence)?
        || event.schema_version() != 1
        || event.ownership() != Some(&owner)
        || !valid_native_transition(&original, &current)
    {
        return Err(invalid());
    }
    let original_command = codeswitch_storage::CommandEvidence {
        projection: proof.projection.clone(),
        result: proof.result.clone(),
        events: captured
            .events()
            .iter()
            .map(|event| event.event().clone())
            .collect(),
    };
    Ok(NativeWriterObservation {
        original,
        current,
        original_command,
        current_projection: current_projection.clone(),
    })
}
fn valid_native_transition(original: &Record, current: &Record) -> bool {
    let a = &original.run;
    let b = &current.run;
    original.revision == 1
        && current.revision >= original.revision
        && !a.id.is_nil()
        && !a.project_id.is_nil()
        && a.id == b.id
        && a.project_id == b.project_id
        && !a.finished
        && !a.unknown
        && a.human_workspace == b.human_workspace
        && a.native_file_operation == b.native_file_operation
        // Native file writes are an explicitly typed subset of the shared
        // human-workspace exclusion domain, not an agent owner.
        && (!a.native_file_operation || a.human_workspace)
        && !a.leases.is_empty()
        && a.leases.len() == b.leases.len()
        && a.leases.iter().zip(&b.leases).all(|(first, last)| {
            first.state == LeaseState::Held
                && first.generation > 0
                && first.admitted_core_generation > 0
                && first.scope == last.scope
                && first.generation == last.generation
                && first.admitted_core_generation == last.admitted_core_generation
        })
        && (!b.finished
            || (!b.unknown
                && b.leases
                    .iter()
                    .all(|lease| lease.state == LeaseState::Released)))
        && (b.finished
            || b.leases
                .iter()
                .all(|lease| lease.state != LeaseState::Released))
        && (!b.unknown
            || b.leases
                .iter()
                .all(|lease| lease.state == LeaseState::ReconciliationRequired))
}

// `first` is the earliest observed frozen source occurrence for this exact
// request. The complete Store coverage scanner, not a caller-selected slice,
// must establish that selection before this result can inform publication.
fn classify_request(
    first: &HistoricalRequestObservation,
    later: &[HistoricalRequestObservation],
    native: Option<&NativeWriterObservation>,
    association: Option<&OriginalAssociation>,
) -> HistoricalOwnerState {
    use OwnershipUnknownReason::*;
    let mut reasons = BTreeSet::new();
    for item in later {
        if item.manifest != first.manifest
            || item.identity != first.identity
            || item.turn_copy_id != first.turn_copy_id
            || item.source.revision < first.source.revision
        {
            reasons.insert(ConflictingHistoricalBinding);
        }
    }
    let Some(native) = native else {
        reasons.insert(MissingNativeOwner);
        return HistoricalOwnerState::Unresolved(reasons);
    };
    if !valid_native_transition(&native.original, &native.current)
        || native.current.run.human_workspace
        || native.current.run.native_file_operation
        || native.current.run.id != first.identity.turn_id
        || native.current.run.project_id != first.identity.project_id
    {
        reasons.insert(InvalidNativeOwnership);
    }
    if let Some(association) = association {
        if association.run_id != first.identity.turn_id
            || association.project_id != first.identity.project_id
            || association.conversation_id != first.identity.conversation_id.to_string()
            || association.provider != first.header_provider
            || association.working_copy.project_id != first.identity.project_id
            || association.core_instance.is_nil()
            || association.core_generation == 0
            || native
                .original
                .run
                .leases
                .iter()
                .any(|lease| lease.admitted_core_generation != association.core_generation)
            || first
                .turn_copy_id
                .as_ref()
                .is_some_and(|copy| copy != &association.working_copy.working_copy_id)
            || first
                .header_copy
                .as_ref()
                .is_some_and(|copy| copy != &association.working_copy)
            || first.header_root.as_ref().is_some_and(|root| {
                !native
                    .original
                    .run
                    .leases
                    .iter()
                    .any(|lease| &lease.scope.canonical_path == root)
            })
        {
            reasons.insert(ConflictingHistoricalBinding);
        }
    } else {
        reasons.insert(MissingOriginalAssociation);
    }
    if !native.current.run.finished
        || native.current.run.unknown
        || native
            .current
            .run
            .leases
            .iter()
            .any(|lease| lease.state != LeaseState::Released)
    {
        reasons.insert(WriterUnresolved);
    }
    if reasons.is_empty() {
        HistoricalOwnerState::Settled
    } else {
        HistoricalOwnerState::Unresolved(reasons)
    }
}

/// Complete audit reporting must retain every unresolved request and every
/// unmapped native owner. An unmapped run has no invented request UUID.
#[derive(Debug)]
pub struct HistoricalRequestOwner {
    pub identity: RequestIdentity,
    pub state: HistoricalOwnerState,
    // True only when original native association and accepted source identity
    // are proven and WriterUnresolved is the sole remaining reason.
    active_identity_proven: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub enum HistoricalActiveObservation {
    Settled,
    OneOriginalOwner(RequestIdentity),
    ReconciliationRequired,
}
fn active_observation(
    requests: &[HistoricalRequestOwner],
    unknown_native: &BTreeSet<Uuid>,
) -> HistoricalActiveObservation {
    if !unknown_native.is_empty() {
        return HistoricalActiveObservation::ReconciliationRequired;
    }
    let mut unresolved = requests
        .iter()
        .filter(|entry| matches!(entry.state, HistoricalOwnerState::Unresolved(_)));
    match (unresolved.next(), unresolved.next()) {
        (None, None) => HistoricalActiveObservation::Settled,
        (Some(entry), None)
            if entry.active_identity_proven
                && matches!(&entry.state, HistoricalOwnerState::Unresolved(reasons)
                    if reasons.len() == 1 && reasons.contains(&OwnershipUnknownReason::WriterUnresolved)) =>
        {
            HistoricalActiveObservation::OneOriginalOwner(entry.identity.clone())
        }
        _ => HistoricalActiveObservation::ReconciliationRequired,
    }
}

#[cfg(test)]
#[path = "direct_chat_history_ownership_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "direct_chat_history_integration_tests.rs"]
mod integration_tests;

pub(crate) use audit::domain_origin_native_run;
pub use audit::DomainOriginNativeRun;
