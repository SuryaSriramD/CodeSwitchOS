//! Native construction-time DTO composition. The only input is a current
//! original Send and its retained bytes. Publication uses the same retained
//! child and original receipts; it has no cursor, output ACK, process-poll,
//! raw-data release, or writer-release operation.
use super::*;
use crate::chat_evidence::AppendChatEvidence;
use crate::ordinary_history::{
    OrdinaryHistoryUpdateContent, OrdinaryHistoryUpdateSource, PreparedOrdinaryHistoryUpdate,
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Fixed native application codec. Not serializable or installable through IPC.
/// A service consumes one instance before it is shared; replacement is refused.
pub struct NativeOrdinaryOutputCodec {
    identity: Uuid,
    encode: fn(&OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody>,
}
impl NativeOrdinaryOutputCodec {
    pub fn new(
        encode: fn(&OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody>,
    ) -> Self {
        Self {
            identity: Uuid::new_v4(),
            encode,
        }
    }
}
/// Borrowed original observations, supplied exclusively by the held native gate.
/// The bytes/frame and their deterministic child identity refer to the same
/// consumed output; the timestamp is frozen by native preparation, not a DTO.
pub struct OrdinaryOutputCodecInput<'a> {
    pub source: &'a OrdinaryHistoryUpdateSource,
    pub frame_bytes: &'a [u8],
    pub frame: &'a serde_json::Value,
    pub frame_ordinal: u64,
    pub effect_ordinal: u64,
    pub source_id: Uuid,
    pub event_id: Uuid,
    pub run: Uuid,
    pub native_session: &'a str,
    pub working_copy_root: &'a Path,
    pub observed_at: u64,
}
pub struct OrdinaryOutputCodecBody {
    pub content: OrdinaryHistoryUpdateContent,
    pub evidence: AppendChatEvidence,
    pub bookkeeping: OrdinarySendBookkeeping,
}
/// One indivisible native allocation. No caller-supplied archive mutation,
/// evidence, or bookkeeping can be substituted for a different parsed child.
/// Publication of this same child creates no settlement/release capability.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PublicationStep {
    StageEvidence,
    FlushEvidence,
    Archive,
    Bookkeeping,
    Receipts,
}
pub struct PreparedNativeOrdinaryOutputChild {
    service: Arc<CoordinatorService>,
    codec: Uuid,
    core: (Uuid, u64),
    source: NativeOrdinaryOutputChildSource,
    update: PreparedOrdinaryHistoryUpdate,
    evidence: AppendChatEvidence,
    observation: NativeOrdinarySendObservation,
    publication: PublicationStep,
    bytes: usize,
}
impl PreparedNativeOrdinaryOutputChild {
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub fn correlation(&self) -> (u64, u64, Uuid) {
        self.source.correlation()
    }
    pub fn update(&self) -> &PreparedOrdinaryHistoryUpdate {
        &self.update
    }
    pub fn evidence(&self) -> &AppendChatEvidence {
        &self.evidence
    }
    pub fn observation(&self) -> &NativeOrdinarySendObservation {
        &self.observation
    }
}
fn event_id(source: Uuid) -> Uuid {
    let hash = Sha256::digest(format!(
        "codeswitch-chat-evidence-v1:retained-native-output-child:{source}"
    ));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
impl CoordinatorService {
    pub fn with_ordinary_output_codec(mut self, codec: NativeOrdinaryOutputCodec) -> Result<Self> {
        ensure(self.ordinary_output_codec.is_none())?;
        self.ordinary_output_codec = Some(codec);
        Ok(self)
    }
    /// Fixed installed DTO function runs under the same gate as original Send,
    /// native input/session, immutable batch and archive source authentication.
    /// No content is persisted or discarded during this preparation.
    pub fn prepare_native_ordinary_output_child(
        self: &Arc<Self>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        frame_ordinal: u64,
        effect_ordinal: u64,
    ) -> Result<PreparedNativeOrdinaryOutputChild> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let codec = self
            .ordinary_output_codec
            .as_ref()
            .ok_or_else(|| invalid("The native output codec is unavailable."))?;
        let (run, native_session, root) = self
            .ordinary_output_source_with_dispatch(&gate, session, owner, batch)?
            .ok_or_else(|| invalid("Original input is incomplete."))?;
        let (source_id, frame, frame_bytes) =
            child_source::frame(batch, &native_session, frame_ordinal, effect_ordinal)?;
        let observed_at = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(persist)?
                .as_millis(),
        )
        .map_err(persist)?;
        ensure(observed_at <= 9_007_199_254_740_991)?;
        let mut held = None;
        let update = self.prepare_ordinary_history_update_with_dispatch(
            &gate,
            session,
            &owner.append.blobs,
            owner.identity().project_id,
            owner.identity().request_id,
            |source| {
                let result = (codec.encode)(&OrdinaryOutputCodecInput {
                    source,
                    frame_bytes: &frame_bytes,
                    frame: &frame,
                    frame_ordinal,
                    effect_ordinal,
                    source_id,
                    event_id: event_id(source_id),
                    run,
                    native_session: &native_session,
                    working_copy_root: &root,
                    observed_at,
                })?;
                let OrdinaryOutputCodecBody {
                    content,
                    evidence,
                    bookkeeping,
                } = result;
                crate::chat_evidence::validate_request(&evidence)?;
                let id = &evidence.identity;
                let original = owner.identity();
                ensure(
                    id.project_id == original.project_id
                        && id.conversation_id == original.conversation_id
                        && id.turn_id == original.turn_id
                        && id.originating_request_id == original.request_id
                        && id.run_id == Some(run)
                        && id.provider == Provider::Codex
                        && id.native_session_id.as_deref() == Some(native_session.as_str()),
                )?;
                child_source::matching_input(
                    &evidence,
                    &frame,
                    (frame_ordinal, effect_ordinal, source_id),
                )?;
                held = Some((evidence, bookkeeping));
                Ok(content)
            },
        )?;
        // Drop decoded scratch before serializing the retained evidence digest.
        let assistant = if effect_ordinal == 0 {
            None
        } else {
            frame["params"]["item"]["text"].as_str().map(str::to_owned)
        };
        drop(frame);
        drop(frame_bytes);
        let (evidence, bookkeeping) =
            held.ok_or_else(|| invalid("The fixed output codec returned no child."))?;
        let mut observation =
            self.prepare_send_observation_with_dispatch(&gate, session, owner, bookkeeping)?;
        observation.retain_output_wrapper_bytes(std::mem::size_of::<NativeOrdinaryOutputBatch>())?;
        observation.output_batch = Some(NativeOrdinaryOutputBatch {
            retained: Arc::clone(&batch.retained),
        });
        let allocation =
            observation.prepared_output_allocation(owner, batch, assistant.as_deref())?;
        let source = child_source::from_native_codec(
            batch,
            (frame_ordinal, effect_ordinal, source_id),
            &update,
            &evidence,
            allocation,
        )?;
        let bytes = update
            .retained_body_bytes()
            .checked_add(serde_json::to_vec(&evidence).map_err(persist)?.len())
            .and_then(|n| n.checked_add(observation.retained_bytes()))
            .and_then(|n| n.checked_add(std::mem::size_of::<PreparedNativeOrdinaryOutputChild>()))
            .and_then(|n| n.checked_add(source.retained_bytes()))
            .filter(|n| *n <= 24 * 1024 * 1024)
            .ok_or_else(|| invalid("Original output child exceeds its retained byte limit."))?;
        Ok(PreparedNativeOrdinaryOutputChild {
            service: Arc::clone(self),
            codec: codec.identity,
            core: (session.instance(), session.generation()),
            source,
            update,
            evidence,
            observation,
            publication: PublicationStep::StageEvidence,
            bytes,
        })
    }
    /// Perform one bounded publication step for the exact retained child.
    /// Every failure preserves the original allocations and step. Existing
    /// publishers recover their original receipts if a write's reply was lost.
    /// Returning true proves only these child receipts, not complete framing,
    /// batch coverage, process settlement, or permission to release anything.
    pub fn advance_native_ordinary_output_child_publication(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        child: &mut PreparedNativeOrdinaryOutputChild,
    ) -> Result<bool> {
        self.validate_output_child_allocation(session, child)?;
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_send_owner(&gate, session, owner)?;
            self.authenticate_send_journal(&gate, owner)?;
            self.validate_ordinary_output_batch(
                owner,
                child.observation.output_batch.as_ref().ok_or_else(|| {
                    invalid("Original output bookkeeping binding is unavailable.")
                })?,
            )?;
        }
        match child.publication {
            PublicationStep::StageEvidence => {
                self.stage_chat_evidence(session, &child.evidence)?;
                child.publication = PublicationStep::FlushEvidence;
            }
            PublicationStep::FlushEvidence => {
                self.flush_chat_evidence(session, &owner.append.blobs, child.evidence.command_id)?;
                child.publication = PublicationStep::Archive;
            }
            PublicationStep::Archive => {
                let receipt = self.publish_ordinary_history_update(
                    session,
                    &owner.append.blobs,
                    &child.update,
                )?;
                ensure(receipt.publication_id == child.update.publication_id())?;
                child.publication = PublicationStep::Bookkeeping;
            }
            PublicationStep::Bookkeeping => {
                self.publish_ordinary_history_send_observation(
                    session,
                    owner,
                    &mut child.observation,
                )?;
                child.publication = PublicationStep::Receipts;
            }
            PublicationStep::Receipts => {
                self.observe_native_ordinary_output_child(session, owner, child)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn validate_output_child_allocation(
        &self,
        session: &CoreSession,
        child: &PreparedNativeOrdinaryOutputChild,
    ) -> Result<()> {
        ensure(
            std::ptr::eq(self, child.service.as_ref())
                && child.core == (session.instance(), session.generation())
                && self
                    .ordinary_output_codec
                    .as_ref()
                    .is_some_and(|codec| codec.identity == child.codec),
        )
    }
    /// Inspect actual held bytes and at most sixteen original sealed children.
    /// Missing children, unsupported actions and transport facts are reported
    /// explicitly. This report cannot advance parsing or release any owner.
    pub fn inspect_native_ordinary_output_batch(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        children: &[&PreparedNativeOrdinaryOutputChild],
    ) -> Result<child_source::NativeOrdinaryOutputInspection> {
        ensure(children.len() <= 16 && batch.retained_bytes() <= 2 * 1024 * 1024)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let (_, native_session, _) = self
            .ordinary_output_source_with_dispatch(&gate, session, owner, batch)?
            .ok_or_else(|| invalid("Original input is incomplete."))?;
        self.authenticate_output_inspection_transport(owner, batch)?;
        let mut selected = Vec::with_capacity(children.len());
        for child in children {
            self.validate_output_child_allocation(session, child)?;
            let original =
                child.observation.output_batch.as_ref().ok_or_else(|| {
                    invalid("Original output bookkeeping binding is unavailable.")
                })?;
            ensure(batch.is_same_batch(original))?;
            self.observe_output_child_source_with_dispatch(
                &gate,
                session,
                owner,
                &child.source,
                &child.update,
                &child.evidence,
                &child.observation,
            )?;
            selected.push(child.correlation());
        }
        let report = child_source::inspect_batch(batch, &native_session, &selected)?;
        budget.check().map_err(persist)?;
        Ok(report)
    }
    /// Read the exact retained format-2 original; cached receipt identifiers or
    /// an append/recovery call cannot stand in for this authentication.
    fn authenticate_output_inspection_transport(
        &self,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
    ) -> Result<()> {
        use crate::chat_evidence::{command_key, decode_batch, head_key, ChatEvidenceData};
        let evidence = owner
            .startup
            .as_ref()
            .and_then(|s| s.output_evidence.as_ref())
            .ok_or_else(|| invalid("Original native transport evidence is unavailable."))?;
        ensure(batch.is_same_batch(&evidence.batch))?;
        let request = evidence
            .request
            .as_ref()
            .ok_or_else(|| invalid("Original native transport request is unavailable."))?;
        let saved = evidence
            .receipt
            .as_ref()
            .ok_or_else(|| invalid("Original native transport receipt is unavailable."))?;
        let native = crate::chat_evidence::NativeTransportObservation::capture(batch)?;
        ensure(
            request.observations.len() == 1
                && matches!(
                    &request.observations[0].data,
                    ChatEvidenceData::NativeTransportBatch { observation } if observation == &native
                ),
        )?;
        let original = self
            .store
            .load_command_evidence(
                &head_key(request.identity.conversation_id),
                &command_key(request.command_id),
            )
            .map_err(persist)?
            .ok_or_else(|| invalid("Original native transport record is unavailable."))?;
        let observed = decode_batch(
            &self.store,
            original,
            request.identity.project_id,
            request.identity.conversation_id,
        )?;
        let actual = &observed.receipt;
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(request).map_err(persist)?)
        );
        ensure(
            actual.project_id == saved.project_id
                && actual.conversation_id == saved.conversation_id
                && actual.command_id == saved.command_id
                && actual.command_id == request.command_id
                && actual.request_digest == saved.request_digest
                && actual.request_digest == digest
                && actual.revision == saved.revision
                && actual.first_conversation_sequence == saved.first_conversation_sequence
                && actual.last_conversation_sequence == saved.last_conversation_sequence
                && observed.events.len() == 1
                && matches!(&observed.events[0].data, ChatEvidenceData::NativeTransportBatch { observation } if observation == &native),
        )
    }
    /// Exact allocation inspection only. There is no caller tuple or mutable
    /// replacement; observation does not advance the parser or release raw data.
    pub fn observe_native_ordinary_output_child(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        child: &PreparedNativeOrdinaryOutputChild,
    ) -> Result<()> {
        self.validate_output_child_allocation(session, child)?;
        self.observe_ordinary_history_output_child_source(
            session,
            owner,
            &child.source,
            &child.update,
            &child.evidence,
            &child.observation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inert(_: &OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody> {
        Err(invalid("No fixture output"))
    }
    #[test]
    fn installed_codec_is_construction_only_and_replacement_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            codeswitch_storage::Store::open(dir.path().join("codec.db"), &[173; 32]).unwrap(),
        );
        assert!(service.ordinary_output_codec.is_none());
        let codec = NativeOrdinaryOutputCodec::new(inert);
        let original = codec.identity;
        let service = service.with_ordinary_output_codec(codec).unwrap();
        assert_eq!(
            service.ordinary_output_codec.as_ref().unwrap().identity,
            original
        );
        assert!(service
            .with_ordinary_output_codec(NativeOrdinaryOutputCodec::new(inert))
            .is_err());
    }
}
