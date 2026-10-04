//! Native evidence-only delivery. Staging is durable before a UI/source ACK;
//! recovery never constructs a provider request, dispatch grant or native owner.
use crate::{
    chat_evidence::*,
    execution::CoreSession,
    project_lifecycle::{
        project_lifecycle_snapshot, ProjectLifecycleSnapshot, ProjectLifecycleState,
    },
    service::CoordinatorService,
    working_copy, Error, Result,
};
use codeswitch_storage::{
    redact_value, BlobStore, CommitInventory, DispatchGuard, InventoryAttribution,
    InventoryOwnership, NewEvent, ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const INDEX: &str = "ordinary-chat.outbox-stage.v1";
const MAINTENANCE: &str = "ordinary-chat.outbox-maintenance.v1";
const RECOVERY: &str = "ordinary-chat.outbox-recovery.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stage {
    format: u32,
    command_id: Uuid,
    input_digest: String,
    descriptor_digest: String,
    identity: ChatEvidenceIdentity,
    event_ids: Vec<Uuid>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatEvidenceDeliveryState {
    Pending,
    Delivered,
    Omitted,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceOmission {
    pub reason: String,
    pub lifecycle_generation: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatEvidenceDelivery {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub turn_id: Uuid,
    pub originating_request_id: Uuid,
    pub input_digest: String,
    pub descriptor_digest: String,
    pub state: ChatEvidenceDeliveryState,
    pub canonical_receipt: Option<ChatEvidenceReceipt>,
    pub omission: Option<ChatEvidenceOmission>,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    stage: Stage,
    attempt_revision: u64,
    attempt_digest: String,
    descriptor: Option<AppendChatEvidence>,
    delivery: ChatEvidenceDelivery,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecoveryCursor {
    format: u32,
    after_stage_revision: u64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvidenceRecoveryProgress {
    pub after_stage_revision: u64,
    pub through_stage_revision: u64,
    pub has_more: bool,
    pub deliveries: Vec<ChatEvidenceDelivery>,
    pub execution_available: bool,
}
enum Prepared {
    Ready(AppendChatEvidence),
    Closed(ChatEvidenceDelivery),
}

impl CoordinatorService {
    /// Trusted adapter input only. Stage before saving/acknowledging a legacy
    /// journal turn or showing a callback as durably retained. Exact original
    /// input and sanitized descriptor hashes both survive descriptor retirement.
    pub fn stage_chat_evidence(
        &self,
        session: &CoreSession,
        request: &AppendChatEvidence,
    ) -> Result<ChatEvidenceDelivery> {
        validate_request(request)?;
        if request
            .observations
            .iter()
            .any(|item| matches!(item.data, ChatEvidenceData::HistoricalSnapshot { .. }))
        {
            return Err(invalid(
                "Historical backfill does not use live evidence staging.",
            ));
        }
        let input_digest = digest(request)?;
        let descriptor = sanitize(request)?;
        let stage = Stage {
            format: 1,
            command_id: request.command_id,
            input_digest,
            descriptor_digest: digest(&descriptor)?,
            identity: descriptor.identity.clone(),
            event_ids: descriptor
                .observations
                .iter()
                .map(|item| item.event_id)
                .collect(),
        };
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        let lifecycle = project_lifecycle_snapshot(&self.store, stage.identity.project_id)?;
        require_active(&lifecycle)?;
        if let Some(original) = load_stage(self, stage.command_id)? {
            if digest(&original)? != digest(&stage)? {
                return Err(invalid(
                    "This evidence delivery ID already names different input.",
                ));
            }
            let (_, record) = read_record(self, &original)?.ok_or_else(|| {
                invalid("The original pending evidence descriptor is unavailable.")
            })?;
            verify_delivered(self, &original, &record)?;
            return Ok(record.delivery);
        }
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|project| project.id == stage.identity.project_id.to_string())
        {
            return Err(invalid("The evidence project is not registered."));
        }
        let delivery = delivery(&stage, ChatEvidenceDeliveryState::Pending);
        let record = Record {
            format: 1,
            stage: stage.clone(),
            attempt_revision: descriptor.expected_revision,
            attempt_digest: stage.descriptor_digest.clone(),
            descriptor: Some(descriptor),
            delivery: delivery.clone(),
        };
        let key = record_key(stage.command_id);
        let index_revision = self
            .store
            .projection_revision(INDEX)
            .map_err(persist)?
            .unwrap_or(0);
        let mut inventory = application_inventory();
        inventory.companions.insert(
            key.clone(),
            InventoryAttribution::project(stage.identity.project_id.to_string()),
        );
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                INDEX,
                index_revision,
                &stage_key(stage.command_id),
                &json!(stage),
                &[],
                &[ProjectionUpdate {
                    key,
                    expected_revision: 0,
                    value: json!(record),
                }],
                &[
                    ProjectionGuard {
                        key: crate::execution::KEY.into(),
                        expected_revision: core,
                    },
                    lifecycle.projection_guard,
                ],
                &inventory,
            )
            .map_err(persist)?;
        Ok(delivery)
    }

    /// Reconcile the original append first. If a newer head requires rebasing,
    /// persist that exact attempt before append; uncertain replies leave it
    /// pending. Retrying this method only delivers local evidence.
    pub fn flush_chat_evidence(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        command_id: Uuid,
    ) -> Result<ChatEvidenceDelivery> {
        for _ in 0..3 {
            match prepare(self, session, command_id)? {
                Prepared::Closed(delivery) => return Ok(delivery),
                Prepared::Ready(request) => {
                    match self.append_chat_evidence(session, blobs, &request) {
                        Ok(_) | Err(Error::StaleRevision { .. }) => continue,
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        // The final preparation reconciles a committed third append, without
        // ever issuing an unbounded retry or acknowledging an unconfirmed clear.
        match prepare(self, session, command_id)? {
            Prepared::Closed(delivery) => Ok(delivery),
            Prepared::Ready(_) => Err(invalid("Evidence is durably pending; another append changed its head. Resume local recovery.")),
        }
    }

    /// Read an exact native staging receipt. A pending response proves only
    /// recoverable local persistence; it grants no execution or replay rights.
    pub fn chat_evidence_delivery(
        &self,
        session: &CoreSession,
        command_id: Uuid,
    ) -> Result<Option<ChatEvidenceDelivery>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        let Some(stage) = load_stage(self, command_id)? else {
            return Ok(None);
        };
        require_active(&project_lifecycle_snapshot(
            &self.store,
            stage.identity.project_id,
        )?)?;
        let (_, record) = read_record(self, &stage)?
            .ok_or_else(|| invalid("The original pending evidence descriptor is unavailable."))?;
        verify_delivered(self, &stage, &record)?;
        Ok(Some(record.delivery))
    }

    /// Continue a durable global metadata cursor, visiting at most 16 original
    /// stage receipts. Completed entries need not be rescanned on every restart.
    /// Each delivery is reconciled before the cursor passes it.
    pub fn recover_chat_evidence_step(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        limit: usize,
    ) -> Result<ChatEvidenceRecoveryProgress> {
        if !(1..=16).contains(&limit) {
            return Err(invalid("Choose between one and 16 evidence deliveries."));
        }
        working_copy::check_session(self, session)?;
        let saved = self.store.load_projection(RECOVERY).map_err(persist)?;
        let revision = saved.as_ref().map_or(0, |head| head.revision);
        let after = match saved {
            None => 0,
            Some(head) => {
                let cursor: RecoveryCursor = serde_json::from_value(head.value).map_err(persist)?;
                if cursor.format != 1 {
                    return Err(invalid("Evidence recovery cursor is unsupported."));
                }
                cursor.after_stage_revision
            }
        };
        let through = self
            .store
            .projection_revision(INDEX)
            .map_err(persist)?
            .unwrap_or(0);
        if after > through {
            return Err(invalid(
                "Evidence recovery cursor exceeds its original stage receipts.",
            ));
        }
        if through == after {
            return Ok(ChatEvidenceRecoveryProgress {
                after_stage_revision: after,
                through_stage_revision: through,
                has_more: false,
                deliveries: vec![],
                execution_available: false,
            });
        }
        let page = self
            .store
            .command_ids_page(INDEX, (after > 0).then_some(after), Some(through), limit)
            .map_err(persist)?;
        let mut deliveries = Vec::new();
        let mut next = after;
        for entry in page.entries {
            let original = self
                .store
                .load_command_evidence(INDEX, &entry.command_id)
                .map_err(persist)?
                .ok_or_else(|| invalid("Original stage receipt is unavailable."))?;
            let stage: Stage = serde_json::from_value(original.projection).map_err(persist)?;
            validate_stage(&stage)?;
            if entry.command_id != stage_key(stage.command_id)
                || original.result.revision != entry.revision
                || !original.events.is_empty()
            {
                return Err(invalid("Evidence stage locator is inconsistent."));
            }
            deliveries.push(self.flush_chat_evidence(session, blobs, stage.command_id)?);
            next = entry.revision;
        }
        if next == after {
            return Err(invalid(
                "Evidence recovery is missing an original stage receipt.",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                RECOVERY,
                revision,
                &format!("chat-evidence-recovery:{}:{next}", revision + 1),
                &json!(RecoveryCursor {
                    format: 1,
                    after_stage_revision: next
                }),
                &[],
                &[],
                &[ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: core,
                }],
                &application_inventory(),
            )
            .map_err(persist)?;
        Ok(ChatEvidenceRecoveryProgress {
            after_stage_revision: next,
            through_stage_revision: through,
            has_more: page.has_more,
            deliveries,
            execution_available: false,
        })
    }
}

fn prepare(
    service: &CoordinatorService,
    session: &CoreSession,
    command_id: Uuid,
) -> Result<Prepared> {
    let gate = service.store.dispatch_guard().map_err(persist)?;
    let core = working_copy::check_session(service, session)?;
    let stage = load_stage(service, command_id)?
        .ok_or_else(|| invalid("Original evidence delivery was not staged."))?;
    let lifecycle = project_lifecycle_snapshot(&service.store, stage.identity.project_id)?;
    if lifecycle.state == ProjectLifecycleState::Deleting {
        require_active(&lifecycle)?;
    }
    if lifecycle.state == ProjectLifecycleState::Deleted {
        let settled_key = settled_key(command_id);
        if let Some((revision, ownership)) = service
            .store
            .projection_revision_with_ownership(&settled_key)
            .map_err(persist)?
        {
            if ownership != application_attribution().ownership {
                return Err(invalid(
                    "Evidence retirement metadata has foreign ownership.",
                ));
            }
            let saved = service
                .store
                .load_projection(&settled_key)
                .map_err(persist)?
                .ok_or_else(|| invalid("Evidence retirement metadata disappeared."))?;
            if saved.revision != revision {
                return Err(invalid("Evidence retirement metadata changed."));
            }
            let closed: ChatEvidenceDelivery =
                serde_json::from_value(saved.value).map_err(persist)?;
            validate_delivery(&stage, &closed)?;
            if closed.state == ChatEvidenceDeliveryState::Omitted
                && closed
                    .omission
                    .as_ref()
                    .is_some_and(|reason| reason.lifecycle_generation == lifecycle.generation)
            {
                return Ok(Prepared::Closed(closed));
            }
        }
        // Authenticate revision/ownership by hashing stored bytes in place.
        // Never decode retired content into a reusable input descriptor.
        let previous = match service
            .store
            .projection_revision_with_ownership(&record_key(command_id))
            .map_err(persist)?
        {
            None => 0,
            Some((revision, ownership))
                if ownership
                    == InventoryOwnership::project(stage.identity.project_id.to_string())
                    || ownership == application_attribution().ownership =>
            {
                revision
            }
            Some(_) => {
                return Err(invalid(
                    "Pending evidence ownership is unknown or belongs to another project.",
                ))
            }
        };
        let mut closed = delivery(&stage, ChatEvidenceDeliveryState::Omitted);
        closed.omission = Some(ChatEvidenceOmission {
            reason: "projectDeleted".into(),
            lifecycle_generation: lifecycle.generation,
        });
        let record = Record {
            format: 1,
            stage,
            attempt_revision: 0,
            attempt_digest: String::new(),
            descriptor: None,
            delivery: closed.clone(),
        };
        save_record(service, &gate, core, lifecycle, previous, &record)?;
        return Ok(Prepared::Closed(closed));
    }
    let (previous, mut record) = read_record(service, &stage)?
        .ok_or_else(|| invalid("Original pending evidence descriptor is unavailable."))?;
    if record.delivery.state == ChatEvidenceDeliveryState::Omitted {
        return Err(invalid(
            "An omitted historical delivery cannot become active.",
        ));
    }
    // Always inspect the immutable original before changing expected_revision.
    if let Some(receipt) = canonical_receipt(service, &stage, &record)? {
        if record.delivery.state == ChatEvidenceDeliveryState::Delivered {
            return Ok(Prepared::Closed(record.delivery));
        }
        record.descriptor = None;
        record.delivery.state = ChatEvidenceDeliveryState::Delivered;
        record.delivery.canonical_receipt = Some(receipt);
        save_record(service, &gate, core, lifecycle, previous, &record)?;
        return Ok(Prepared::Closed(record.delivery));
    }
    if record.delivery.state != ChatEvidenceDeliveryState::Pending {
        return Err(invalid(
            "Confirmed evidence has no original canonical receipt.",
        ));
    }
    let mut request = record
        .descriptor
        .clone()
        .ok_or_else(|| invalid("Pending evidence has no recoverable descriptor."))?;
    let current = service
        .store
        .projection_revision(&head_key(stage.identity.conversation_id))
        .map_err(persist)?
        .unwrap_or(0);
    request.expected_revision = current;
    if record.attempt_revision != current {
        record.attempt_revision = current;
        record.attempt_digest = digest(&request)?;
        save_record(service, &gate, core, lifecycle, previous, &record)?;
    }
    Ok(Prepared::Ready(request))
}

fn save_record(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: u64,
    lifecycle: ProjectLifecycleSnapshot,
    previous: u64,
    record: &Record,
) -> Result<()> {
    let maintenance = service
        .store
        .projection_revision(MAINTENANCE)
        .map_err(persist)?
        .unwrap_or(0);
    let record_hash = digest(record)?;
    let key = record_key(record.stage.command_id);
    let mut inventory = application_inventory();
    inventory.companions.insert(
        key.clone(),
        if record.descriptor.is_some() {
            InventoryAttribution::project(record.stage.identity.project_id.to_string())
        } else {
            application_attribution()
        },
    );
    let mut updates = vec![ProjectionUpdate {
        key,
        expected_revision: previous,
        value: json!(record),
    }];
    if record.delivery.state != ChatEvidenceDeliveryState::Pending {
        let settled_key = settled_key(record.stage.command_id);
        let settled_revision = service
            .store
            .projection_revision(&settled_key)
            .map_err(persist)?
            .unwrap_or(0);
        inventory
            .companions
            .insert(settled_key.clone(), application_attribution());
        updates.push(ProjectionUpdate {
            key: settled_key,
            expected_revision: settled_revision,
            value: json!(record.delivery),
        });
    }
    let events = if record.delivery.state == ChatEvidenceDeliveryState::Omitted {
        vec![NewEvent::new(
            record.stage.identity.project_id.to_string(),
            "projectHistoryOmitted",
            json!({"format":1,"source":"ordinaryChatOutbox","commandId":record.stage.command_id,"reason":"projectDeleted","lifecycleGeneration":lifecycle.generation}),
        )]
    } else {
        vec![]
    };
    inventory.events = vec![application_attribution(); events.len()];
    service.store.commit_with_inventory_with_dispatch(gate, MAINTENANCE, maintenance,
        &format!("chat-evidence-state:{}:{}:{record_hash}", record.stage.command_id, previous + 1),
        &json!({"format":1,"recordRevision":previous+1,"recordSha256":record_hash,"delivery":record.delivery}), &events,
        &updates,
        &[ProjectionGuard { key: crate::execution::KEY.into(), expected_revision: core }, lifecycle.projection_guard], &inventory,
    ).map_err(persist)?;
    Ok(())
}
fn load_stage(service: &CoordinatorService, command: Uuid) -> Result<Option<Stage>> {
    if command.is_nil() {
        return Err(invalid("Evidence delivery identity is missing."));
    }
    service
        .store
        .load_command_evidence(INDEX, &stage_key(command))
        .map_err(persist)?
        .map(|original| {
            if !original.events.is_empty() {
                return Err(invalid("Unexpected evidence staging event range."));
            }
            let stage: Stage = serde_json::from_value(original.projection).map_err(persist)?;
            validate_stage(&stage)?;
            if stage.command_id != command {
                return Err(invalid("Evidence staging identity changed."));
            }
            Ok(stage)
        })
        .transpose()
}
fn validate_stage(stage: &Stage) -> Result<()> {
    if stage.format != 1
        || stage.command_id.is_nil()
        || stage.identity.project_id.is_nil()
        || stage.identity.conversation_id.is_nil()
        || stage.identity.turn_id.is_nil()
        || stage.identity.originating_request_id.is_nil()
        || stage.event_ids.is_empty()
        || stage.event_ids.len() > 32
        || stage.event_ids.iter().any(Uuid::is_nil)
        || stage
            .event_ids
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != stage.event_ids.len()
        || !valid_digest(&stage.input_digest)
        || !valid_digest(&stage.descriptor_digest)
    {
        return Err(invalid("Evidence staging metadata is invalid."));
    }
    Ok(())
}
fn read_record(service: &CoordinatorService, stage: &Stage) -> Result<Option<(u64, Record)>> {
    let key = record_key(stage.command_id);
    let Some((expected_revision, ownership)) = service
        .store
        .projection_revision_with_ownership(&key)
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let project_owner = InventoryOwnership::project(stage.identity.project_id.to_string());
    let application_owner = application_attribution().ownership;
    if ownership != project_owner && ownership != application_owner {
        return Err(invalid(
            "Evidence descriptor has foreign or shared ownership.",
        ));
    }
    let head = service
        .store
        .load_projection(&key)
        .map_err(persist)?
        .ok_or_else(|| invalid("Evidence descriptor disappeared."))?;
    if head.revision != expected_revision {
        return Err(invalid(
            "Evidence descriptor changed while its owner was checked.",
        ));
    }
    let record: Record = serde_json::from_value(head.value).map_err(persist)?;
    if ownership
        != if record.descriptor.is_some() {
            project_owner
        } else {
            application_owner
        }
    {
        return Err(invalid("Evidence descriptor attribution is inconsistent."));
    }
    validate_delivery(stage, &record.delivery)?;
    if record.format != 1 || digest(&record.stage)? != digest(stage)? {
        return Err(invalid("Evidence delivery metadata is inconsistent."));
    }
    match record.delivery.state {
        ChatEvidenceDeliveryState::Pending => {
            let request = record
                .descriptor
                .as_ref()
                .ok_or_else(|| invalid("Pending evidence descriptor is missing."))?;
            validate_request(request)?;
            if digest(request)? != stage.descriptor_digest
                || record.delivery.canonical_receipt.is_some()
                || record.delivery.omission.is_some()
            {
                return Err(invalid("Pending evidence descriptor changed."));
            }
            let mut attempt = request.clone();
            attempt.expected_revision = record.attempt_revision;
            if digest(&attempt)? != record.attempt_digest {
                return Err(invalid("Pending evidence attempt changed."));
            }
        }
        ChatEvidenceDeliveryState::Delivered => {
            if record.descriptor.is_some()
                || record.delivery.omission.is_some()
                || record
                    .delivery
                    .canonical_receipt
                    .as_ref()
                    .is_none_or(|receipt| {
                        receipt.request_digest != record.attempt_digest
                            || receipt.command_id != stage.command_id
                    })
            {
                return Err(invalid("Confirmed evidence delivery is inconsistent."));
            }
        }
        ChatEvidenceDeliveryState::Omitted => {
            if record.descriptor.is_some()
                || record.delivery.canonical_receipt.is_some()
                || record
                    .delivery
                    .omission
                    .as_ref()
                    .is_none_or(|omission| omission.reason != "projectDeleted")
            {
                return Err(invalid("Omitted evidence delivery is inconsistent."));
            }
        }
    }
    Ok(Some((head.revision, record)))
}
fn validate_delivery(stage: &Stage, value: &ChatEvidenceDelivery) -> Result<()> {
    if value.execution_available
        || digest(&delivery(stage, value.state.clone()))?
            != digest(&ChatEvidenceDelivery {
                canonical_receipt: None,
                omission: None,
                ..value.clone()
            })?
    {
        return Err(invalid("Evidence delivery identity is inconsistent."));
    }
    if value.state == ChatEvidenceDeliveryState::Omitted
        && (value.canonical_receipt.is_some()
            || value
                .omission
                .as_ref()
                .is_none_or(|reason| reason.reason != "projectDeleted"))
    {
        return Err(invalid("Evidence omission metadata is inconsistent."));
    }
    Ok(())
}
fn canonical_receipt(
    service: &CoordinatorService,
    stage: &Stage,
    record: &Record,
) -> Result<Option<ChatEvidenceReceipt>> {
    let Some(original) = service
        .store
        .load_command_evidence(
            &head_key(stage.identity.conversation_id),
            &command_key(stage.command_id),
        )
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let batch = decode_batch(
        &service.store,
        original,
        stage.identity.project_id,
        stage.identity.conversation_id,
    )?;
    let identity_digest = digest(&stage.identity)?;
    if batch.receipt.command_id != stage.command_id
        || batch.receipt.request_digest != record.attempt_digest
        || batch.events.len() != stage.event_ids.len()
    {
        return Err(invalid(
            "The original canonical receipt belongs to different staged evidence.",
        ));
    }
    for (event, expected_id) in batch.events.iter().zip(&stage.event_ids) {
        if event.event_id != *expected_id || digest(&event.identity)? != identity_digest {
            return Err(invalid("The original canonical event identity changed."));
        }
    }
    Ok(Some(batch.receipt))
}
fn verify_delivered(service: &CoordinatorService, stage: &Stage, record: &Record) -> Result<()> {
    if record.delivery.state == ChatEvidenceDeliveryState::Delivered {
        let receipt = canonical_receipt(service, stage, record)?
            .ok_or_else(|| invalid("Confirmed evidence has no original canonical receipt."))?;
        if digest(&Some(receipt))? != digest(&record.delivery.canonical_receipt)? {
            return Err(invalid("Confirmed evidence receipt changed."));
        }
    }
    Ok(())
}
fn delivery(stage: &Stage, state: ChatEvidenceDeliveryState) -> ChatEvidenceDelivery {
    ChatEvidenceDelivery {
        command_id: stage.command_id,
        project_id: stage.identity.project_id,
        conversation_id: stage.identity.conversation_id,
        turn_id: stage.identity.turn_id,
        originating_request_id: stage.identity.originating_request_id,
        input_digest: stage.input_digest.clone(),
        descriptor_digest: stage.descriptor_digest.clone(),
        state,
        canonical_receipt: None,
        omission: None,
        execution_available: false,
    }
}
fn sanitize(request: &AppendChatEvidence) -> Result<AppendChatEvidence> {
    let mut sanitized = request.clone();
    for item in &mut sanitized.observations {
        let original = serde_json::to_value(&item.data).map_err(persist)?;
        let sanitized_data = redact_value(&original);
        item.normalized_pre_redacted |= original != sanitized_data;
        item.data = serde_json::from_value(sanitized_data).map_err(persist)?;
        match &mut item.raw {
            RawChatEvidenceInput::Captured {
                value,
                pre_redacted,
            } => {
                let sanitized_raw = redact_value(value);
                *pre_redacted |= sanitized_raw != *value;
                *value = sanitized_raw;
            }
            RawChatEvidenceInput::Omitted { reason }
            | RawChatEvidenceInput::Unavailable { reason } => {
                *reason = codeswitch_storage::redact_text(reason)
            }
        }
    }
    validate_request(&sanitized)?;
    Ok(sanitized)
}
fn require_active(lifecycle: &ProjectLifecycleSnapshot) -> Result<()> {
    if lifecycle.state != ProjectLifecycleState::Active {
        return Err(Error::Permission(
            "Evidence delivery is unavailable while project deletion is pending or complete."
                .into(),
        ));
    }
    Ok(())
}
fn application_attribution() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn application_inventory() -> CommitInventory {
    CommitInventory {
        primary: application_attribution(),
        command: application_attribution(),
        companions: Default::default(),
        events: vec![],
    }
}
fn settled_key(command: Uuid) -> String {
    format!("ordinary-chat.outbox-settled.v1:{command}")
}
fn record_key(command: Uuid) -> String {
    format!("ordinary-chat.outbox-pending.v1:{command}")
}
fn stage_key(command: Uuid) -> String {
    format!("ordinary-chat.outbox-stage:{command}")
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "chat_evidence_outbox_tests.rs"]
mod tests;
