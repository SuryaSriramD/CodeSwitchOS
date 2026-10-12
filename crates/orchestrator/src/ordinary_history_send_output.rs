//! Actual consumed native bytes remain owned by the original Send. A lost
//! caller acknowledgment returns the same sealed batch and never polls past it.
//! There is deliberately no batch-release API until authenticated child receipt
//! publication is joined; this value cannot acknowledge itself or settle a run.
use super::*;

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
