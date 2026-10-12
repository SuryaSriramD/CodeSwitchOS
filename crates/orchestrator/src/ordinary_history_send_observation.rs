//! Bounded bookkeeping from the exact retained native callback handle. This is
//! not inference authority and has no constructor from IDs, DTOs or receipts.
use super::*;
use crate::project_activity::ActivityUpdate;

pub enum OrdinarySendBookkeeping {
    None,
    Delivery { manifest: Uuid, acknowledged: bool },
    Activity(ActivityUpdate),
}
#[derive(PartialEq, Eq)]
enum Attempt {
    Ready,
    Attempted,
    Complete,
}
/// A single original callback observation, retained by the existing Send child.
/// Unknown activity/delivery ACKs cannot mint another native mutation command.
pub struct NativeOrdinarySendObservation {
    allocation: Uuid,
    original: RequestIdentity,
    control: NativeOrdinarySendControl,
    core: (Uuid, u64),
    action: OrdinarySendBookkeeping,
    attempt: Attempt,
    bytes: usize,
    pub(super) output_batch: Option<NativeOrdinaryOutputBatch>,
}
impl NativeOrdinarySendObservation {
    pub(crate) fn prepared_output_allocation(
        &self,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        assistant_text: Option<&str>,
    ) -> Result<Uuid> {
        ensure(
            self.attempt == Attempt::Ready
                && self.original == *owner.identity()
                && self.core == owner.append.core
                && self.control.is_same_original(&owner.control)
                && self
                    .output_batch
                    .as_ref()
                    .is_some_and(|b| b.is_same_batch(batch))
                && !matches!(self.action, OrdinarySendBookkeeping::Delivery { .. }),
        )?;
        match (assistant_text, &self.action) {
            (None, OrdinarySendBookkeeping::None) => {}
            (Some(text), OrdinarySendBookkeeping::Activity(actual)) => {
                let bytes = text.as_bytes();
                let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(3500)]);
                let expected: String = codeswitch_storage::redact_text(&prefix)
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .take(3500)
                    .collect();
                ensure(
                    actual.kind == crate::project_activity::ActivityKind::Intention
                        && actual.text == expected
                        && actual.affected_paths.is_empty()
                        && actual.evidence_refs.is_empty(),
                )?;
            }
            _ => {
                return Err(invalid(
                    "Original bookkeeping differs from its parsed effect.",
                ))
            }
        }
        Ok(self.allocation)
    }
    pub(crate) fn completed_output_allocation(
        &self,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        expected: Uuid,
    ) -> Result<()> {
        ensure(self.allocation == expected)?;
        self.authenticate_output_completion(owner, batch)
    }

    pub(crate) fn authenticate_output_completion(
        &self,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
    ) -> Result<()> {
        ensure(
            self.attempt == Attempt::Complete
                && self.original == *owner.identity()
                && self.core == owner.append.core
                && self.control.is_same_original(&owner.control),
        )?;
        let observed = self
            .output_batch
            .as_ref()
            .ok_or_else(|| invalid("Original child has no native output binding."))?;
        ensure(
            observed.is_same_batch(batch)
                && !matches!(self.action, OrdinarySendBookkeeping::Delivery { .. }),
        )
    }

    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub(super) fn retain_output_wrapper_bytes(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|n| *n <= 1024 * 1024)
            .ok_or_else(|| invalid("Original observation exceeds its byte budget."))?;
        Ok(())
    }
}
impl CoordinatorService {
    pub fn prepare_ordinary_history_send_observation(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        run: &ProjectRunHandle,
        action: OrdinarySendBookkeeping,
    ) -> Result<NativeOrdinarySendObservation> {
        // run_id is publicly mutable: matching IDs cannot substitute an actual
        // callback's original live native handle. No accessor is exposed here.
        ensure(
            owner
                .run
                .as_ref()
                .is_some_and(|original| std::ptr::eq(original, run)),
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.prepare_send_observation_with_dispatch(&gate, session, owner, action)
    }
    pub(super) fn prepare_send_observation_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        action: OrdinarySendBookkeeping,
    ) -> Result<NativeOrdinarySendObservation> {
        self.validate_observation_owner(gate, session, owner)?;
        let value = match &action {
            OrdinarySendBookkeeping::None => serde_json::Value::Null,
            OrdinarySendBookkeeping::Delivery {
                manifest,
                acknowledged,
            } => {
                ensure(!manifest.is_nil())?;
                serde_json::json!({"manifest":manifest,"acknowledged":acknowledged})
            }
            OrdinarySendBookkeeping::Activity(value) => {
                serde_json::json!({"kind":value.kind,"text":value.text,"paths":value.affected_paths,"evidence":value.evidence_refs})
            }
        };
        let bytes = serde_json::to_vec(&value)
            .map_err(persist)?
            .len()
            .checked_add(serde_json::to_vec(owner.identity()).map_err(persist)?.len())
            .and_then(|n| n.checked_add(std::mem::size_of::<Uuid>()))
            .ok_or_else(|| invalid("Original observation exceeds its byte budget."))?;
        ensure(bytes <= 1024 * 1024)?;
        Ok(NativeOrdinarySendObservation {
            allocation: Uuid::new_v4(),
            original: owner.identity().clone(),
            control: owner.control.clone(),
            core: (session.instance(), session.generation()),
            action,
            attempt: Attempt::Ready,
            bytes,
            output_batch: None,
        })
    }
    fn validate_observation_owner(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<()> {
        ensure(matches!(
            owner.disposition,
            OrdinarySendDisposition::FreshRetained
                | OrdinarySendDisposition::InferenceHeld
                | OrdinarySendDisposition::HistoricalOnly
        ))?;
        ensure(owner.writer.is_some() && owner.run.is_some())?;
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)
    }
    pub fn publish_ordinary_history_send_observation(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        observation: &mut NativeOrdinarySendObservation,
    ) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        ensure(matches!(
            owner.disposition,
            OrdinarySendDisposition::FreshRetained
                | OrdinarySendDisposition::InferenceHeld
                | OrdinarySendDisposition::HistoricalOnly
        ))?;
        ensure(owner.writer.is_some() && owner.run.is_some())?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        ensure(
            observation.original == *owner.identity()
                && observation.core == (session.instance(), session.generation())
                && observation.control.is_same_original(&owner.control),
        )?;
        if observation.attempt == Attempt::Complete {
            return Ok(());
        }
        if let Some(batch) = &observation.output_batch {
            self.validate_ordinary_output_batch(owner, batch)?;
        }
        if observation.attempt != Attempt::Ready {
            return Err(invalid(
                "Original bookkeeping ACK is uncertain; no native mutation was repeated.",
            ));
        }
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.store,
            owner.identity().project_id,
        )?;
        ensure(lifecycle.projection_guard.expected_revision == owner.original.lifecycle_revision)?;
        // Keep the original gate through current Core, project lifecycle and
        // native activity publication. No check/call gap or recursive guard.
        observation.attempt = Attempt::Attempted;
        let run = owner
            .run
            .as_ref()
            .ok_or_else(|| invalid("Original native run is unavailable."))?;
        crate::project_activity::ordinary_observation::apply(
            self,
            session,
            &gate,
            run,
            &observation.action,
            lifecycle.projection_guard,
        )?;
        observation.attempt = Attempt::Complete;
        Ok(())
    }
}
