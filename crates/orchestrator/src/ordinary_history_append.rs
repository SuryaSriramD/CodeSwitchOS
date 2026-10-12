//! Native first publication of one prepared ordinary request. This is separate
//! from spending admission: only the single Fresh result can proceed to that
//! independent boundary. A lost result cannot recreate its native intent.
use super::*;

#[path = "ordinary_history_append_blob_intent.rs"]
pub(super) mod blob_intent;
#[path = "ordinary_history_send_origin.rs"]
mod send_origin;
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveAppendBaseline, ArchiveNewRequestIntent, ArchiveRecordChange,
        ProtectedRequestRecord, RequestIdentity, RequestProvenance,
    },
    BlobRef, ProjectionGuard, RequestClaimCommit, RequestClaimSpec,
};
pub use send_origin::{
    NativeOrdinaryOutputBatch, NativeOrdinaryOutputChildSource, NativeOrdinaryOutputCodec,
    NativeOrdinaryOutputEvidenceProgress, NativeOrdinaryOutputInspection, NativeOrdinarySend,
    NativeOrdinarySendControl, NativeOrdinarySendObservation, NativeOrdinarySendStarts,
    OrdinaryOutputCodecBody, OrdinaryOutputCodecInput, OrdinarySendBookkeeping,
    OrdinarySendDisposition, OrdinarySendStartEntry, OrdinarySendStartStage,
    OrdinaryStartupCleanup, OrdinaryStartupOutput, OrdinaryStartupProgress,
    PreparedNativeOrdinaryOutputChild, PreparedOrdinaryStartup,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Owned by native message preparation, never cloned/deserialized from IPC.
pub struct NativeOrdinaryRequest {
    intent: ArchiveNewRequestIntent,
    core: (Uuid, u64),
}
impl NativeOrdinaryRequest {
    pub fn request_id(&self) -> Uuid {
        self.intent.request_id()
    }
    pub fn project_id(&self) -> Uuid {
        self.intent.project_id()
    }
    pub fn conversation_id(&self) -> Uuid {
        self.intent.conversation_id()
    }
    pub fn turn_id(&self) -> Uuid {
        self.intent.turn_id()
    }
}
/// Retain through uncertain persistence, with the exact service and content
/// store. Once attempted, only original historical recovery remains available.
pub struct PreparedOrdinaryHistoryAppend {
    service: Arc<CoordinatorService>,
    blobs: Arc<BlobStore>,
    intent: Option<ArchiveNewRequestIntent>,
    core: (Uuid, u64),
    baseline: ArchiveAppendBaseline,
    original: ProtectedRequestRecord,
    content: OrdinaryHistoryUpdateContent,
    guards: Vec<ProjectionGuard>,
    submitted: Option<RequestClaimSpec>,
}
impl PreparedOrdinaryHistoryAppend {
    pub fn identity(&self) -> &RequestIdentity {
        &self.original.identity
    }
    pub fn retained_body_bytes(&self) -> usize {
        let source = match &self.baseline {
            ArchiveAppendBaseline::New { .. } => 0,
            ArchiveAppendBaseline::Existing { header, latest, .. } => header
                .body
                .len()
                .saturating_add(latest.turn.as_ref().map_or(0, |turn| turn.body.len())),
        };
        source
            .saturating_add(self.content.conversation_body.len())
            .saturating_add(self.content.turn_body.as_ref().map_or(0, Vec::len))
    }
}
fn ensure(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(invalid(
            "The prepared message no longer matches its original archive scope.",
        ))
    }
}
fn body_ref(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn present<T>(value: ArchiveRecordRead<T>) -> Result<T> {
    match value {
        ArchiveRecordRead::Present(value) => Ok(value),
        ArchiveRecordRead::RecoveryRequired { .. } => Err(invalid("The selected conversation needs original-record recovery before a new message can be saved.")),
    }
}
fn scope(baseline: &ArchiveAppendBaseline) -> (Uuid, u64, u64) {
    match baseline {
        ArchiveAppendBaseline::New {
            epoch,
            lifecycle_revision,
            claim_root_revision,
        } => (*epoch, *lifecycle_revision, *claim_root_revision),
        ArchiveAppendBaseline::Existing {
            header,
            claim_root_revision,
            ..
        } => (
            header.epoch,
            header.lifecycle_revision,
            *claim_root_revision,
        ),
    }
}
fn guards(baseline: &ArchiveAppendBaseline, id: &RequestIdentity) -> Vec<ProjectionGuard> {
    use codeswitch_storage::ordinary_archive::{
        conversation_key, ActiveTurnRecord, INDEXED_RECORD_FORMAT,
    };
    // RequestClaimSpec carries the lifecycle guard, which Store adds exactly
    // once. Keep only content guards here; same_baseline also fences lifecycle.
    let mut guards = Vec::new();
    match baseline {
        ArchiveAppendBaseline::New { .. } => {
            guards.push(ProjectionGuard {
                key: conversation_key(id.project_id, id.conversation_id),
                expected_revision: 0,
            });
            guards.push(ProjectionGuard {
                key: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: id.project_id,
                    conversation_id: id.conversation_id,
                    identity: None,
                }
                .key(),
                expected_revision: 0,
            });
        }
        ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            ..
        } => {
            guards.push(ProjectionGuard {
                key: header.record.key(),
                expected_revision: header.revision,
            });
            guards.push(ProjectionGuard {
                key: active.record.key(),
                expected_revision: active.revision,
            });
            if let Some(turn) = &latest.turn {
                guards.push(ProjectionGuard {
                    key: turn.record.key(),
                    expected_revision: turn.revision,
                });
            }
        }
    }
    guards.push(ProjectionGuard {
        key: id.turn_key(),
        expected_revision: 0,
    });
    guards
}
fn same_baseline(a: &ArchiveAppendBaseline, b: &ArchiveAppendBaseline) -> bool {
    if (scope(a).0, scope(a).1) != (scope(b).0, scope(b).1) {
        return false;
    }
    match (a, b) {
        (ArchiveAppendBaseline::New { .. }, ArchiveAppendBaseline::New { .. }) => true,
        (
            ArchiveAppendBaseline::Existing {
                header: a,
                latest: al,
                active: aa,
                ..
            },
            ArchiveAppendBaseline::Existing {
                header: b,
                latest: bl,
                active: ba,
                ..
            },
        ) => {
            a.revision == b.revision
                && a.record == b.record
                && a.body == b.body
                && al.conversation_revision == bl.conversation_revision
                && aa.revision == ba.revision
                && aa.record == ba.record
                && match (&al.turn, &bl.turn) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        a.revision == b.revision && a.record == b.record && a.body == b.body
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}
fn validate_content(
    baseline: &ArchiveAppendBaseline,
    id: &RequestIdentity,
    content: &OrdinaryHistoryUpdateContent,
) -> Result<()> {
    use codeswitch_storage::ordinary_archive::ArchivePhase;
    id.validate().map_err(persist)?;
    ensure(content.changes.len() == 3 && !content.conversation_body.is_empty())?;
    let turn_bytes = content
        .turn_body
        .as_ref()
        .ok_or_else(|| invalid("A prepared message needs its exact original turn body."))?;
    ensure(
        !turn_bytes.is_empty()
            && content
                .conversation_body
                .len()
                .checked_add(turn_bytes.len())
                .is_some_and(|n| n <= 8 * 1024 * 1024),
    )?;
    let (expected_header, expected_active, ordinal, first, redaction) = match baseline {
        ArchiveAppendBaseline::New { .. } => (0, 0, 1, id.clone(), 1),
        ArchiveAppendBaseline::Existing {
            header,
            latest,
            active,
            ..
        } => {
            header.record.validate().map_err(persist)?;
            active.record.validate().map_err(persist)?;
            ensure(
                !header.epoch.is_nil()
                    && (1..i64::MAX as u64).contains(&header.revision)
                    && (1..i64::MAX as u64).contains(&active.revision)
                    && header.lifecycle_revision <= i64::MAX as u64
                    && latest.epoch == header.epoch
                    && active.epoch == header.epoch
                    && latest.lifecycle_revision == header.lifecycle_revision
                    && active.lifecycle_revision == header.lifecycle_revision
                    && latest.conversation_revision == header.revision
                    && header.record.body == body_ref(&header.body)
                    && header.record.project_id == id.project_id
                    && header.record.conversation_id == id.conversation_id
                    && active.record.project_id == id.project_id
                    && active.record.conversation_id == id.conversation_id
                    && active.record.identity.is_none()
                    && header.record.closed_through_ordinal == header.record.last_turn_ordinal
                    && latest.turn.is_none() == (header.record.last_turn_ordinal == 0)
                    && header.record.first_turn.as_ref().is_none_or(|first| {
                        first.request_id != id.request_id && first.turn_id != id.turn_id
                    })
                    && latest.turn.as_ref().is_none_or(|turn| {
                        turn.record.validate().is_ok()
                            && (1..i64::MAX as u64).contains(&turn.revision)
                            && turn.record.body == body_ref(&turn.body)
                            && turn.record.identity.project_id == id.project_id
                            && turn.record.identity.conversation_id == id.conversation_id
                            && turn.record.closed
                            && turn.record.ordinal == header.record.last_turn_ordinal
                            && turn.record.identity.request_id != id.request_id
                            && turn.record.identity.turn_id != id.turn_id
                    }),
            )?;
            let ordinal = header
                .record
                .last_turn_ordinal
                .checked_add(1)
                .filter(|n| *n <= i64::MAX as u64)
                .ok_or_else(|| invalid("Conversation ordinal is exhausted."))?;
            (
                header.revision,
                active.revision,
                ordinal,
                header
                    .record
                    .first_turn
                    .clone()
                    .unwrap_or_else(|| id.clone()),
                header.record.redaction_generation,
            )
        }
    };
    let (epoch, lifecycle, root) = scope(baseline);
    ensure(!epoch.is_nil() && lifecycle <= i64::MAX as u64 && root < i64::MAX as u64)?;
    let (mut header_seen, mut turn_seen, mut active_seen) = (false, false, false);
    for change in &content.changes {
        change.validate().map_err(persist)?;
        match change {
            ArchiveRecordChange::Conversation {
                expected_revision,
                record,
            } => {
                ensure(
                    !header_seen
                        && *expected_revision == expected_header
                        && record.project_id == id.project_id
                        && record.conversation_id == id.conversation_id
                        && record.first_turn.as_ref() == Some(&first)
                        && record.last_turn_ordinal == ordinal
                        && record.closed_through_ordinal == ordinal - 1
                        && record.redaction_generation == redaction
                        && matches!(
                            record.catalog.phase,
                            Some(ArchivePhase::Queued | ArchivePhase::Preparing)
                        )
                        && record.body == body_ref(&content.conversation_body),
                )?;
                if let ArchiveAppendBaseline::Existing { header, .. } = baseline {
                    ensure(
                        record.catalog.provider == header.record.catalog.provider
                            && record.catalog.updated_at >= header.record.catalog.updated_at,
                    )?;
                }
                header_seen = true;
            }
            ArchiveRecordChange::Turn {
                expected_revision,
                record,
            } => {
                ensure(
                    !turn_seen
                        && *expected_revision == 0
                        && record.identity == *id
                        && record.ordinal == ordinal
                        && !record.closed
                        && record.body == body_ref(turn_bytes),
                )?;
                turn_seen = true;
            }
            ArchiveRecordChange::ActiveTurn {
                expected_revision,
                record,
            } => {
                ensure(
                    !active_seen
                        && *expected_revision == expected_active
                        && record.project_id == id.project_id
                        && record.conversation_id == id.conversation_id
                        && record.identity.as_ref() == Some(id),
                )?;
                active_seen = true;
            }
            ArchiveRecordChange::Domain { .. } => {
                return Err(invalid(
                    "A first message cannot update another history domain.",
                ))
            }
        }
    }
    ensure(header_seen && turn_seen && active_seen)
}

#[cfg(test)]
#[path = "ordinary_history_append_tests.rs"]
mod tests;
impl CoordinatorService {
    /// Native ordinary turn IDs are generated here. Helper/evaluation adapters
    /// must bind their original sealed run ownership before sharing this path.
    pub fn mint_ordinary_history_request(
        &self,
        session: &CoreSession,
        project: Uuid,
        existing_conversation: Option<Uuid>,
    ) -> Result<NativeOrdinaryRequest> {
        self.mint_ordinary_history_request_for_run(
            session,
            project,
            existing_conversation,
            Uuid::new_v4(),
        )
    }
    fn mint_ordinary_history_request_for_run(
        &self,
        session: &CoreSession,
        project: Uuid,
        existing_conversation: Option<Uuid>,
        native_run: Uuid,
    ) -> Result<NativeOrdinaryRequest> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let native = self
            .store
            // The current native core and project lifecycle were checked above
            // under this same dispatch guard. The storage callback must not
            // recursively acquire its transaction lock; no admission is granted
            // by opening this UUID-minting session.
            .open_archive_native_session(&gate, || Ok(()))
            .map_err(persist)?;
        let intent = match existing_conversation {
            Some(conversation) => self.store.mint_native_archive_request(
                &gate,
                &native,
                project,
                conversation,
                native_run,
            ),
            None => self
                .store
                .mint_native_archive_conversation_request(&gate, &native, project, native_run),
        }
        .map_err(persist)?;
        Ok(NativeOrdinaryRequest {
            intent,
            core: (session.instance(), session.generation()),
        })
    }
    pub fn prepare_ordinary_history_append(
        self: &Arc<Self>,
        session: &CoreSession,
        blobs: &Arc<BlobStore>,
        native: NativeOrdinaryRequest,
        frozen_descriptor: &[u8],
        build: impl FnOnce(
            &ArchiveAppendBaseline,
            &RequestIdentity,
        ) -> Result<OrdinaryHistoryUpdateContent>,
    ) -> Result<PreparedOrdinaryHistoryAppend> {
        ensure(!frozen_descriptor.is_empty() && frozen_descriptor.len() <= 256 * 1024)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[native.project_id()])?;
        ensure(native.core == (session.instance(), session.generation()))?;
        let baseline = present(
            self.store
                .read_archive_append_baseline(&gate, blobs, &native.intent)
                .map_err(persist)?,
        )?;
        let identity = RequestIdentity {
            request_id: native.request_id(),
            project_id: native.project_id(),
            conversation_id: native.conversation_id(),
            turn_id: native.turn_id(),
            descriptor_digest: format!("{:x}", Sha256::digest(frozen_descriptor)),
        };
        let content = build(&baseline, &identity)?;
        validate_content(&baseline, &identity, &content)?;
        Ok(PreparedOrdinaryHistoryAppend {
            service: Arc::clone(self),
            blobs: Arc::clone(blobs),
            core: native.core,
            intent: Some(native.intent),
            guards: guards(&baseline, &identity),
            baseline,
            original: ProtectedRequestRecord {
                format: 1,
                identity,
                provenance: RequestProvenance::Live,
                publication_digest: None,
            },
            content,
            submitted: None,
        })
    }
    /// Consume native intent before the first transaction. Every subsequent
    /// call can recover only Existing, even if the original call lost its reply.
    /// The caller must still perform shared spending/provider admission for Fresh.
    pub fn publish_ordinary_history_append(
        &self,
        session: &CoreSession,
        prepared: &mut PreparedOrdinaryHistoryAppend,
    ) -> Result<RequestClaimCommit> {
        ensure(std::ptr::eq(self, prepared.service.as_ref()))?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let id = &prepared.original.identity;
        self.ordinary_history_scope(session, &[id.project_id])?;
        ensure(prepared.core == (session.instance(), session.generation()))?;
        let Some(intent) = prepared.intent.as_ref() else {
            let spec = prepared.submitted.as_ref().ok_or_else(|| {
                invalid("The original message has no recoverable publication attempt.")
            })?;
            return match self
                .store
                .publish_fresh_archive_request(
                    &gate,
                    &prepared.blobs,
                    spec,
                    &prepared.original,
                    &prepared.content.changes,
                    &prepared.guards,
                )
                .map_err(persist)?
            {
                existing @ RequestClaimCommit::Existing { .. } => Ok(existing),
                RequestClaimCommit::Fresh { .. } => Err(invalid(
                    "Historical recovery cannot authorize a fresh message.",
                )),
            };
        };
        let current = present(
            self.store
                .read_archive_append_baseline(&gate, &prepared.blobs, intent)
                .map_err(persist)?,
        )?;
        ensure(same_baseline(&prepared.baseline, &current))?;
        validate_content(&current, id, &prepared.content)?;
        let (epoch, lifecycle, root) = scope(&current);
        blob_intent::retain(self, session, &gate, prepared, intent, lifecycle)?;
        ensure(
            prepared
                .blobs
                .put(&prepared.content.conversation_body)
                .map_err(persist)?
                == body_ref(&prepared.content.conversation_body),
        )?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::HeaderStored)?;
        let turn_body = prepared
            .content
            .turn_body
            .as_ref()
            .ok_or_else(|| invalid("Original turn body is unavailable."))?;
        ensure(prepared.blobs.put(turn_body).map_err(persist)? == body_ref(turn_body))?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::BodiesStored)?;
        prepared.submitted = Some(RequestClaimSpec {
            epoch,
            expected_root_revision: root,
            request_id: id.request_id,
            project_id: id.project_id,
            conversation_id: id.conversation_id,
            turn_id: id.turn_id,
            descriptor_digest: id.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: crate::project_lifecycle::project_lifecycle_key(id.project_id),
                expected_revision: lifecycle,
            },
        });
        let intent = prepared
            .intent
            .take()
            .ok_or_else(|| invalid("The original native message intent was already consumed."))?;
        let result = self
            .store
            .publish_prepared_archive_request(
                &gate,
                &prepared.blobs,
                intent,
                prepared
                    .submitted
                    .as_ref()
                    .expect("original spec retained before consumption"),
                &prepared.original,
                &prepared.content.changes,
                &prepared.guards,
            )
            .map_err(persist)?;
        #[cfg(test)]
        blob_intent::at(blob_intent::Point::ClaimCommitted)?;
        Ok(result)
    }
}
