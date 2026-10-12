//! Actual consumed native bytes remain owned by the original Send. A lost
//! caller acknowledgment returns the same sealed batch and never polls past it.
//! There is deliberately no batch-release API until authenticated child receipt
//! publication is joined; this value cannot acknowledge itself or settle a run.
use super::*;
#[path = "ordinary_history_output_child_source.rs"]
mod child_source;
pub use child_source::{NativeOrdinaryOutputChildSource, NativeOrdinaryOutputInspection};
#[path = "ordinary_history_output_codec.rs"]
mod codec;
pub use codec::{
    NativeOrdinaryOutputCodec, OrdinaryOutputCodecBody, OrdinaryOutputCodecInput,
    PreparedNativeOrdinaryOutputChild,
};

pub struct NativeOrdinaryOutputBatch {
    retained: Arc<RetainedOutput>,
}
pub(super) struct RetainedOutput {
    original: RequestIdentity,
    control: NativeOrdinarySendControl,
    core: (Uuid, u64),
    sequence: u64,
    output: OrdinaryStartupOutput,
    bytes: usize,
}
impl NativeOrdinaryOutputBatch {
    pub(crate) fn is_same_batch(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.retained, &other.retained)
    }

    pub fn original(&self) -> &RequestIdentity {
        &self.retained.original
    }
    pub fn sequence(&self) -> u64 {
        self.retained.sequence
    }
    pub fn output(&self) -> &OrdinaryStartupOutput {
        &self.retained.output
    }
    pub fn retained_bytes(&self) -> usize {
        self.retained.bytes
    }
}
impl CoordinatorService {
    /// Read-only observations of three original receipts. This does not prove
    /// they represent one parsed child. It proves persistence and bookkeeping only; it does not cover framing,
    /// acknowledge this raw batch, authorize another poll, or release a writer.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_ordinary_history_output_receipts(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
        evidence: &crate::chat_evidence::AppendChatEvidence,
        observation: &NativeOrdinarySendObservation,
    ) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.observe_output_receipts_with_dispatch(
            &gate,
            session,
            owner,
            batch,
            prepared,
            evidence,
            observation,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn observe_output_receipts_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
        evidence: &crate::chat_evidence::AppendChatEvidence,
        observation: &NativeOrdinarySendObservation,
    ) -> Result<()> {
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)?;
        self.validate_ordinary_output_batch(owner, batch)?;
        let original = owner.identity();
        ensure(
            evidence.identity.project_id == original.project_id
                && evidence.identity.conversation_id == original.conversation_id
                && evidence.identity.turn_id == original.turn_id
                && evidence.identity.originating_request_id == original.request_id
                && evidence.identity.run_id == owner.run.as_ref().map(|run| run.run_id),
        )?;
        self.authenticate_ordinary_history_update_with_dispatch(gate, session, original, prepared)?;
        observation.authenticate_output_completion(owner, batch)?;
        self.authenticate_chat_evidence_delivery_with_dispatch(gate, session, evidence)
    }

    /// First capture consumes only the existing original runtime's output.
    /// Repeated capture authenticates the original Send and returns the same
    /// retained allocation. No pending body is reconstructed from saved IDs.
    pub fn capture_ordinary_history_startup_output(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<Option<NativeOrdinaryOutputBatch>> {
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_send_owner(&gate, session, owner)?;
            self.authenticate_send_journal(&gate, owner)?;
            let startup = owner
                .startup
                .as_ref()
                .ok_or_else(|| invalid("Original runtime is unavailable."))?;
            if let Some(retained) = &startup.output_batch {
                ensure(
                    retained.original == *owner.identity()
                        && retained.core == owner.append.core
                        && retained.control.is_same_original(&owner.control),
                )?;
                return Ok(Some(NativeOrdinaryOutputBatch {
                    retained: Arc::clone(retained),
                }));
            }
        }
        let next = owner
            .startup
            .as_ref()
            .ok_or_else(|| invalid("Original runtime is unavailable."))?
            .output_sequence
            .checked_add(1)
            .ok_or_else(|| invalid("Original output sequence exhausted."))?;
        let metadata_bytes = serde_json::to_vec(owner.identity())
            .map_err(persist)?
            .len()
            .checked_add(std::mem::size_of::<RetainedOutput>())
            .ok_or_else(|| invalid("Original output metadata exceeds its bound."))?;
        let output = self.ordinary_history_startup_output(session, owner)?;
        if output.chunks.is_empty()
            && output.exit_status.is_none()
            && matches!(output.cleanup, OrdinaryStartupCleanup::Pending)
        {
            return Ok(None);
        }
        // Retain even an unexpectedly oversized read; its consumed evidence may
        // not be discarded or converted into a retry. The outer budget refuses
        // further work while this owner remains held for recovery.
        let bytes = output
            .chunks
            .capacity()
            .checked_mul(std::mem::size_of::<OutputChunk>())
            .and_then(|n| n.checked_add(metadata_bytes))
            .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
            .and_then(|n| {
                output
                    .chunks
                    .iter()
                    .try_fold(n, |n, chunk| n.checked_add(chunk.bytes.capacity()))
            })
            .unwrap_or(usize::MAX);
        let retained = Arc::new(RetainedOutput {
            original: owner.identity().clone(),
            control: owner.control.clone(),
            core: owner.append.core,
            sequence: next,
            output,
            bytes,
        });
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original runtime is unavailable."))?;
        startup.output_sequence = next;
        startup.output_batch = Some(Arc::clone(&retained));
        Ok(Some(NativeOrdinaryOutputBatch { retained }))
    }
    /// Original process-reported session and native run, for a retained parser.
    /// This read-only binding requires the first exact frame to have actually
    /// been fully written by the same process. It grants no further input.
    pub fn ordinary_history_output_source(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
    ) -> Result<Option<(Uuid, String, PathBuf)>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_output_source_with_dispatch(&gate, session, owner, batch)
    }
    fn ordinary_output_source_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
    ) -> Result<Option<(Uuid, String, PathBuf)>> {
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)?;
        self.validate_ordinary_output_batch(owner, batch)?;
        let startup = owner
            .startup
            .as_ref()
            .ok_or_else(|| invalid("Original startup is unavailable."))?;
        ensure(owner.original.provider == ArchiveProvider::Codex)?;
        let process = startup
            .process
            .as_ref()
            .ok_or_else(|| invalid("Original process is unavailable."))?;
        let process_identity = startup
            .process_identity
            .as_ref()
            .ok_or_else(|| invalid("Original process identity is unavailable."))?;
        process.verify_original(process_identity).map_err(persist)?;
        if !process.first_input_complete() {
            return Ok(None);
        }
        let evidence = startup
            .output_evidence
            .as_ref()
            .ok_or_else(|| invalid("Original native output receipt is unavailable."))?;
        ensure(Arc::ptr_eq(&evidence.batch.retained, &batch.retained))?;
        let request = evidence
            .request
            .as_ref()
            .ok_or_else(|| invalid("Original native output receipt request is unavailable."))?;
        let receipt = evidence
            .receipt
            .as_ref()
            .ok_or_else(|| invalid("Original native output is not durably observed."))?;
        ensure(
            receipt.command_id == request.command_id
                && receipt.project_id == owner.identity().project_id
                && receipt.conversation_id == owner.identity().conversation_id,
        )?;
        let native = startup
            .initial_frame
            .as_ref()
            .ok_or_else(|| invalid("Original input frame is unavailable."))?
            .native_session();
        ensure(!native.is_empty() && native.len() <= 1024)?;
        let run = owner
            .run
            .as_ref()
            .ok_or_else(|| invalid("Original run is unavailable."))?;
        Ok(Some((
            run.run_id,
            native.into(),
            owner.original.root.clone(),
        )))
    }
    /// Fixed output consumers can derive bookkeeping only from this very batch
    /// held by the same Send. No run handle or generic callback is exposed.
    pub fn prepare_ordinary_history_output_observation(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        action: OrdinarySendBookkeeping,
    ) -> Result<NativeOrdinarySendObservation> {
        self.validate_ordinary_output_batch(owner, batch)?;
        let run = owner
            .run
            .as_ref()
            .ok_or_else(|| invalid("Original native run is unavailable."))?;
        let mut observation =
            self.prepare_ordinary_history_send_observation(session, owner, run, action)?;
        observation.retain_output_wrapper_bytes(std::mem::size_of::<NativeOrdinaryOutputBatch>())?;
        observation.output_batch = Some(NativeOrdinaryOutputBatch {
            retained: Arc::clone(&batch.retained),
        });
        Ok(observation)
    }
    pub(crate) fn validate_ordinary_output_batch(
        &self,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
    ) -> Result<()> {
        ensure(std::ptr::eq(self, owner.append.service.as_ref()))?;
        let retained = owner
            .startup
            .as_ref()
            .and_then(|v| v.output_batch.as_ref())
            .ok_or_else(|| invalid("Original output batch is unavailable."))?;
        ensure(
            Arc::ptr_eq(retained, &batch.retained)
                && retained.original == *owner.identity()
                && retained.core == owner.append.core
                && retained.control.is_same_original(&owner.control),
        )?;
        Ok(())
    }
}

// This metadata reservation is included in the outer worker's fixed output
// allowance. The raw batch stays held until every parsed child is separately
// accounted for; a durable transport observation alone cannot release it.
const EVIDENCE_RESERVE: usize = 64 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeOrdinaryOutputEvidenceProgress {
    Inspecting,
    Prepared,
    Published,
}
pub(super) struct OutputEvidence {
    batch: NativeOrdinaryOutputBatch,
    current: codeswitch_storage::NativeNamespaceCurrent,
    pub(super) request: Option<crate::chat_evidence::AppendChatEvidence>,
    pub(super) receipt: Option<crate::chat_evidence::ChatEvidenceReceipt>,
}
impl CoordinatorService {
    /// One bounded native inspection step. A changed source interrupts this
    /// retained owner; neither the source proof nor its evidence UUID is reset.
    pub fn advance_ordinary_history_output_evidence(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<NativeOrdinaryOutputEvidenceProgress> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        let startup = owner
            .startup
            .as_ref()
            .ok_or_else(|| invalid("Original runtime is unavailable."))?;
        let retained = startup
            .output_batch
            .as_ref()
            .ok_or_else(|| invalid("Original native output is unavailable."))?;
        if startup.output_evidence.is_none() {
            ensure(
                retained
                    .bytes
                    .checked_add(EVIDENCE_RESERVE)
                    .is_some_and(|v| v <= 2 * 1024 * 1024),
            )?;
            let identity = owner.identity();
            let current = self
                .store
                .prepare_native_namespace_current_with_dispatch(
                    &gate,
                    codeswitch_storage::NativeNamespaceSelection::CanonicalChatEvidence {
                        project: identity.project_id,
                        conversation: identity.conversation_id,
                    },
                )
                .map_err(persist)?
                .ok_or_else(|| invalid("The original evidence head is unavailable."))?;
            let batch = NativeOrdinaryOutputBatch {
                retained: Arc::clone(retained),
            };
            owner
                .startup
                .as_mut()
                .ok_or_else(|| invalid("Original runtime is unavailable."))?
                .output_evidence = Some(OutputEvidence {
                batch,
                current,
                request: None,
                receipt: None,
            });
        }
        let mut evidence = owner
            .startup
            .as_mut()
            .and_then(|v| v.output_evidence.take())
            .ok_or_else(|| invalid("Original native evidence is unavailable."))?;
        let result = (|| {
            self.validate_ordinary_output_batch(owner, &evidence.batch)?;
            if evidence.receipt.is_some() {
                return Ok(NativeOrdinaryOutputEvidenceProgress::Published);
            }
            if evidence.request.is_some() {
                return Ok(NativeOrdinaryOutputEvidenceProgress::Prepared);
            }
            if !evidence.current.progress().complete {
                self.store
                    .advance_native_namespace_current_with_dispatch(&gate, &mut evidence.current)
                    .map_err(persist)?;
                if !evidence.current.progress().complete {
                    return Ok(NativeOrdinaryOutputEvidenceProgress::Inspecting);
                }
            }
            let original = owner.identity();
            let source = self
                .store
                .read_native_namespace_current_with_dispatch(
                    &gate,
                    codeswitch_storage::NativeNamespaceSelection::CanonicalChatEvidence {
                        project: original.project_id,
                        conversation: original.conversation_id,
                    },
                )
                .map_err(persist)?
                .ok_or_else(|| invalid("The original evidence head is unavailable."))?;
            let observation =
                crate::chat_evidence::NativeTransportObservation::capture(&evidence.batch)?;
            let request=crate::chat_evidence::AppendChatEvidence {
                command_id:Uuid::new_v4(),expected_revision:source.revision,
                identity:crate::chat_evidence::ChatEvidenceIdentity {
                    project_id:original.project_id,conversation_id:original.conversation_id,turn_id:original.turn_id,originating_request_id:original.request_id,
                    run_id:owner.run.as_ref().map(|v|v.run_id),provider:match owner.original.provider {ArchiveProvider::Codex=>Provider::Codex,ArchiveProvider::Claude=>Provider::Claude},
                    native_session_id:None,account_binding:None,runtime_version:None,runtime_fingerprint:None,requested_model:None,effective_model:None,requested_effort:None,effective_effort:None,admission_id:None,
                },
                observations:vec![crate::chat_evidence::ChatObservationInput {
                    event_id:Uuid::new_v4(),source_event_id:Some(format!("native-transport-batch:{}",evidence.batch.sequence())),
                    data:crate::chat_evidence::ChatEvidenceData::NativeTransportBatch{observation},normalized_pre_redacted:false,
                    raw:crate::chat_evidence::RawChatEvidenceInput::Omitted{reason:"Raw native transport bytes are omitted; this receipt retains counts, ordered digests and native cleanup observations only. Parsed provider evidence is recorded separately.".into()},
                }],
            };
            ensure(serde_json::to_vec(&request).map_err(persist)?.len() <= 16 * 1024)?;
            // One original is retained before any blob/database publication.
            evidence.request = Some(request);
            Ok(NativeOrdinaryOutputEvidenceProgress::Prepared)
        })();
        owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original runtime is unavailable."))?
            .output_evidence = Some(evidence);
        result
    }
    /// Original-only durable native observation. Losing this reply retains the
    /// same request and raw batch; no second receipt UUID or input is created.
    pub fn publish_ordinary_history_output_evidence(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        owner: &mut NativeOrdinarySend,
    ) -> Result<crate::chat_evidence::ChatEvidenceReceipt> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        // Keep the same original Send scope fenced through the actual native
        // evidence transaction. A newly acquired gate cannot rebind old bytes.
        let evidence = owner
            .startup
            .as_ref()
            .and_then(|v| v.output_evidence.as_ref())
            .ok_or_else(|| invalid("Original native evidence is unavailable."))?;
        self.validate_ordinary_output_batch(owner, &evidence.batch)?;
        let request = evidence
            .request
            .as_ref()
            .ok_or_else(|| invalid("Original native evidence is not prepared."))?;
        // The codec revalidates current source on first publication, and checks
        // the exact protected original before any source read on recovery.
        let receipt =
            self.append_native_transport_evidence(&gate, session, blobs, &evidence.batch, request)?;
        let evidence = owner
            .startup
            .as_mut()
            .and_then(|v| v.output_evidence.as_mut())
            .ok_or_else(|| invalid("Original native evidence is unavailable."))?;
        if let Some(old) = &evidence.receipt {
            ensure(
                old.command_id == receipt.command_id
                    && old.request_digest == receipt.request_digest
                    && old.revision == receipt.revision
                    && old.first_conversation_sequence == receipt.first_conversation_sequence
                    && old.last_conversation_sequence == receipt.last_conversation_sequence,
            )?;
        }
        evidence.receipt = Some(receipt.clone());
        Ok(receipt)
    }
}
