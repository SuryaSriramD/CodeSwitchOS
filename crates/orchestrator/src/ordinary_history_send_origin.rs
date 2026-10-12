//! Original native send custody before any writer/run/publication effect.
//! This is a child of append, so a caller cannot substitute serialized input for
//! the exact prepared native append. No process, inference or release runs here.
use super::*;
use crate::{
    execution::direct_chat::DirectChatWriter,
    project_activity::{ProjectRunHandle, ProjectRunInput},
    working_copy::WorkingCopyBinding,
    Provider,
};
use codeswitch_storage::{
    ordinary_archive::ArchiveProvider, CommitInventory, CommitResult, FreshRequestClaim,
    InventoryOwnership, NewEvent,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[path = "ordinary_history_send_control.rs"]
mod control;
pub use control::NativeOrdinarySendControl;
#[path = "ordinary_history_send_observation.rs"]
mod observation;
pub use observation::{NativeOrdinarySendObservation, OrdinarySendBookkeeping};
#[path = "ordinary_history_send_startup.rs"]
mod startup;
pub use startup::{
    NativeOrdinaryOutputBatch, NativeOrdinaryOutputChildSource, NativeOrdinaryOutputCodec,
    NativeOrdinaryOutputEvidenceProgress, NativeOrdinaryOutputInspection, OrdinaryOutputCodecBody,
    OrdinaryOutputCodecInput, OrdinaryStartupCleanup, OrdinaryStartupOutput,
    OrdinaryStartupProgress, PreparedNativeOrdinaryOutputChild, PreparedOrdinaryStartup,
};

const PREFIX: &str = "ordinary.chat.send-start.v1.";
const COMMAND: &str = "ordinary-chat-send-start:v1:";
const MAX_ORIGIN_BYTES: usize = 32 * 1024;
#[path = "ordinary_history_send_census.rs"]
mod census;
pub use census::{NativeOrdinarySendStarts, OrdinarySendStartEntry, OrdinarySendStartStage};

/// Inert native observations. None of these variants is a dispatch permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinarySendDisposition {
    Prepared,
    OriginRetained,
    WriterHeld,
    RunHeld,
    FreshRetained,
    InferenceHeld,
    HistoricalOnly,
    RecoveryRequired,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Stage {
    OriginRetained,
    WriterReservationClaimed,
    RunRegistrationClaimed,
    ArchivePublicationClaimed,
    ProviderStartupClaimed,
}
impl Stage {
    fn revision(self) -> u64 {
        match self {
            Self::OriginRetained => 1,
            Self::WriterReservationClaimed => 2,
            Self::RunRegistrationClaimed => 3,
            Self::ArchivePublicationClaimed => 4,
            Self::ProviderStartupClaimed => 5,
        }
    }
    fn event(self) -> &'static str {
        match self {
            Self::OriginRetained => "ordinarySendOriginRetainedV1",
            Self::WriterReservationClaimed => "ordinarySendWriterReservationClaimedV1",
            Self::RunRegistrationClaimed => "ordinarySendRunRegistrationClaimedV1",
            Self::ArchivePublicationClaimed => "ordinarySendArchivePublicationClaimedV1",
            Self::ProviderStartupClaimed => "ordinarySendProviderStartupClaimedV1",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Original {
    format: u32,
    identity: RequestIdentity,
    core_instance: Uuid,
    core_generation: u64,
    epoch: Uuid,
    activation_id: Uuid,
    lifecycle_revision: u64,
    working_copy: WorkingCopyBinding,
    root: PathBuf,
    provider: ArchiveProvider,
    header_body: BlobRef,
    turn_body: BlobRef,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    revision: u64,
    original: Original,
    stage: Stage,
    // Omitted exactly on historical v1 stages1–4; old fingerprints stay intact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    startup: Option<StartupBindingV1>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartupBindingV1 {
    format: u32,
    startup_id: Uuid,
    profile: crate::admission::conversation::ConversationStartupBinding,
}

/// Sole live owner of the native append, original writer/run, and one Fresh
/// claim. No Clone/Serde/from-receipt constructor, and no exposed movable claim.
/// Dropping it never releases a durable writer or makes the request retryable.
pub struct NativeOrdinarySend {
    append: PreparedOrdinaryHistoryAppend,
    original: Original,
    run_input: ProjectRunInput,
    disposition: OrdinarySendDisposition,
    journal_revision: u64,
    writer: Option<DirectChatWriter>,
    run: Option<ProjectRunHandle>,
    fresh: Option<FreshRequestClaim>,
    receipt: Option<CommitResult>,
    retained_bytes: usize,
    control: NativeOrdinarySendControl,
    startup_binding: Option<StartupBindingV1>,
    startup: Option<Box<startup::NativeOrdinaryStartup>>,
}
impl NativeOrdinarySend {
    pub fn identity(&self) -> &RequestIdentity {
        &self.original.identity
    }
    pub fn disposition(&self) -> OrdinarySendDisposition {
        self.disposition
    }
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }
    pub fn cancellation_control(&self) -> NativeOrdinarySendControl {
        self.control.clone()
    }
    /// Historical observation only; a copied receipt cannot unwrap `fresh`.
    pub fn publication_receipt(&self) -> Option<&CommitResult> {
        self.receipt.as_ref()
    }
}
fn key(id: Uuid) -> String {
    format!("{PREFIX}{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("{COMMAND}{id}:{revision}")
}
fn ownership(project: Uuid) -> InventoryOwnership {
    // Exact project content plus retained application replay/census proof.
    // Physical deletion/redaction is a separate lifecycle obligation.
    InventoryOwnership {
        application: true,
        projects: vec![project.to_string()],
    }
}
fn record(original: &Original, stage: Stage) -> Record {
    Record {
        revision: stage.revision(),
        original: original.clone(),
        stage,
        startup: None,
    }
}
fn owner_record(owner: &NativeOrdinarySend, stage: Stage) -> Record {
    let mut value = record(&owner.original, stage);
    if stage == Stage::ProviderStartupClaimed {
        value.startup = owner.startup_binding.clone();
    }
    value
}
fn stage(revision: u64) -> Result<Stage> {
    match revision {
        1 => Ok(Stage::OriginRetained),
        2 => Ok(Stage::WriterReservationClaimed),
        3 => Ok(Stage::RunRegistrationClaimed),
        4 => Ok(Stage::ArchivePublicationClaimed),
        5 => Ok(Stage::ProviderStartupClaimed),
        _ => Err(invalid("The original native send stage is unavailable.")),
    }
}
impl CoordinatorService {
    /// Pure native owner construction after a bounded append was prepared and
    /// before any durable start/writer/run effect. Only resolved existing copies
    /// enter this slice; no peer materializer is called or silently substituted.
    pub fn prepare_ordinary_history_send(
        self: &Arc<Self>,
        session: &CoreSession,
        append: PreparedOrdinaryHistoryAppend,
        binding: &WorkingCopyBinding,
        root: &Path,
    ) -> Result<NativeOrdinarySend> {
        ensure(Arc::ptr_eq(self, &append.service))?;
        ensure(append.core == (session.instance(), session.generation()))?;
        ensure(append.intent.is_some() && append.submitted.is_none())?;
        let id = &append.original.identity;
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[id.project_id])?;
        let resolved =
            self.resolve_working_copy(session, id.project_id, &binding.working_copy_id)?;
        ensure(resolved.binding == *binding && resolved.root == root)?;
        let current = present(
            self.store
                .read_archive_append_baseline(
                    &_gate,
                    &append.blobs,
                    append.intent.as_ref().expect("live intent checked"),
                )
                .map_err(persist)?,
        )?;
        ensure(same_baseline(&append.baseline, &current))?;
        validate_content(&current, id, &append.content)?;
        let header: serde_json::Value =
            serde_json::from_slice(&append.content.conversation_body).map_err(persist)?;
        let turn_body = append
            .content
            .turn_body
            .as_ref()
            .ok_or_else(|| invalid("Exact new turn is missing."))?;
        let turn: serde_json::Value = serde_json::from_slice(turn_body).map_err(persist)?;
        ensure(
            header.get("workingCopy") == Some(&serde_json::to_value(binding).map_err(persist)?)
                && header.get("workingCopyRoot")
                    == Some(&serde_json::to_value(root).map_err(persist)?),
        )?;
        let objective = turn
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                !value.trim().is_empty() && value.len() <= 32768 && !value.contains('\0')
            })
            .ok_or_else(|| invalid("Exact original message is unavailable."))?
            .to_owned();
        let parallel_enabled = turn
            .get("parallelEnabled")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| invalid("Exact parallel input is unavailable."))?;
        let provider = append
            .content
            .changes
            .iter()
            .find_map(|change| match change {
                ArchiveRecordChange::Conversation { record, .. } => Some(record.catalog.provider),
                _ => None,
            })
            .ok_or_else(|| invalid("Exact provider is unavailable."))?;
        let activation = self
            .store
            .read_archive_activation_with_dispatch(&_gate)
            .map_err(persist)?
            .ok_or_else(|| invalid("Native archive activation is unavailable."))?;
        ensure(activation.epoch() == scope(&current).0)?;
        let original = Original {
            format: 1,
            identity: id.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            epoch: scope(&current).0,
            activation_id: activation.activation_id(),
            lifecycle_revision: scope(&current).1,
            working_copy: binding.clone(),
            root: root.to_owned(),
            provider,
            header_body: body_ref(&append.content.conversation_body),
            turn_body: body_ref(turn_body),
        };
        let origin_bytes = serde_json::to_vec(&original).map_err(persist)?.len();
        ensure(origin_bytes <= MAX_ORIGIN_BYTES)?;
        let retained_bytes = append
            .retained_body_bytes()
            .checked_add(origin_bytes)
            .and_then(|size| size.checked_add(objective.len()))
            .ok_or_else(|| invalid("Native send custody exceeds its byte budget."))?;
        let run_input = ProjectRunInput {
            conversation_id: id.conversation_id.to_string(),
            task_id: None,
            parent_run_id: None,
            provider: match provider {
                ArchiveProvider::Codex => Provider::Codex,
                ArchiveProvider::Claude => Provider::Claude,
            },
            objective,
            depends_on: vec![],
            parallel_enabled,
        };
        let control = NativeOrdinarySendControl::new(original.identity.clone(), original.provider);
        Ok(NativeOrdinarySend {
            append,
            original,
            run_input,
            disposition: OrdinarySendDisposition::Prepared,
            journal_revision: 0,
            writer: None,
            run: None,
            fresh: None,
            receipt: None,
            retained_bytes,
            control,
            startup_binding: None,
            startup: None,
        })
    }

    fn validate_send_owner(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<()> {
        ensure(std::ptr::eq(self, owner.append.service.as_ref()))?;
        ensure(owner.append.core == (session.instance(), session.generation()))?;
        self.ordinary_history_scope(session, &[owner.identity().project_id])?;
        let activation = self
            .store
            .read_archive_activation_with_dispatch(gate)
            .map_err(persist)?
            .ok_or_else(|| invalid("Original archive activation is unavailable."))?;
        ensure(
            activation.epoch() == owner.original.epoch
                && activation.activation_id() == owner.original.activation_id,
        )?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.store,
            owner.identity().project_id,
        )?;
        ensure(lifecycle.projection_guard.expected_revision == owner.original.lifecycle_revision)?;
        let root = self.verify_working_copy(session, &owner.original.working_copy)?;
        ensure(root == owner.original.root)?;
        if let Some(writer) = &owner.writer {
            ensure(
                writer.run_id == owner.identity().turn_id
                    && writer.working_copy == owner.original.working_copy
                    && writer.root_path == owner.original.root,
            )?;
            writer.verify()?;
        }
        if let Some(run) = &owner.run {
            let current = self.inspect_project_run(session, run)?;
            ensure(
                current.run_id == owner.identity().turn_id
                    && current.project_id == owner.identity().project_id
                    && current.conversation_id == owner.identity().conversation_id.to_string()
                    && current.working_copy == owner.original.working_copy
                    && current.objective
                        == codeswitch_storage::redact_text(&owner.run_input.objective)
                    && current.provider == owner.run_input.provider
                    && current.parallel_enabled == owner.run_input.parallel_enabled,
            )?;
        }
        Ok(())
    }

    fn authenticate_send_journal(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        owner: &NativeOrdinarySend,
    ) -> Result<()> {
        let id = owner.identity().request_id;
        let name = key(id);
        let expected_owner = ownership(owner.identity().project_id);
        if owner.journal_revision > 0 {
            let captured = self
                .store
                .observe_ordinary_send_start(gate, id)
                .map_err(persist)?;
            ensure(
                captured.retained_family_complete()
                    && captured.commands().len() as u64 == owner.journal_revision,
            )?;
            for (index, command) in captured.commands().iter().enumerate() {
                ensure(
                    command.proof().projection
                        == serde_json::to_value(owner_record(owner, stage(index as u64 + 1)?))
                            .map_err(persist)?
                        && command.events().len() == 1
                        && command.events()[0].schema_version() == 1
                        && command.events()[0].ownership() == Some(&expected_owner),
                )?;
            }
        }
        let events = self
            .store
            .replay(&format!("{COMMAND}{id}"), 0, 6)
            .map_err(persist)?;
        ensure(events.len() as u64 == owner.journal_revision)?;
        let latest = self
            .store
            .authenticated_latest_projection(&name)
            .map_err(persist)?;
        if owner.journal_revision == 0 {
            ensure(latest.is_none())?;
            for revision in 1..=5 {
                ensure(
                    self.store
                        .authenticated_command_projection(&name, &command(id, revision))
                        .map_err(persist)?
                        .is_none(),
                )?;
            }
            return Ok(());
        }
        let latest = latest.ok_or_else(|| invalid("Original native send receipt is missing."))?;
        let expected = serde_json::to_value(owner_record(owner, stage(owner.journal_revision)?))
            .map_err(persist)?;
        ensure(
            latest.command_id == command(id, owner.journal_revision)
                && latest.result.revision == owner.journal_revision
                && latest.ownership == expected_owner
                && latest.projection == expected,
        )?;
        for revision in 1..=5 {
            let proof = self
                .store
                .authenticated_command_projection(&name, &command(id, revision))
                .map_err(persist)?;
            if revision > owner.journal_revision {
                ensure(proof.is_none())?;
            } else {
                let proof =
                    proof.ok_or_else(|| invalid("Native send receipt family is incomplete."))?;
                let event = &events[revision as usize - 1];
                let expected_record =
                    serde_json::to_value(owner_record(owner, stage(revision)?)).map_err(persist)?;
                ensure(
                    proof.result.first_sequence == Some(event.sequence)
                        && proof.result.last_sequence == Some(event.sequence)
                        && event.project_id == format!("{COMMAND}{id}")
                        && event.kind == stage(revision)?.event()
                        && event.payload == expected_record
                        && self
                            .store
                            .event_ownership(event.sequence)
                            .map_err(persist)?
                            == Some(expected_owner.clone()),
                )?;
                ensure(
                    proof.result.revision == revision
                        && proof.ownership == expected_owner
                        && proof.projection
                            == serde_json::to_value(owner_record(owner, stage(revision)?))
                                .map_err(persist)?,
                )?;
            }
        }
        Ok(())
    }

    fn retain_send_stage(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
        stage: Stage,
    ) -> Result<()> {
        owner.control.require_not_cancelled()?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.retain_send_stage_with_dispatch(&gate, session, owner, stage, &[])
    }
    fn retain_send_stage_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
        stage: Stage,
        additional: &[codeswitch_storage::ProjectionGuard],
    ) -> Result<()> {
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)?;
        ensure(stage.revision() == owner.journal_revision + 1)?;
        let project = owner.identity().project_id;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        ensure(lifecycle.projection_guard.expected_revision == owner.original.lifecycle_revision)?;
        let value = serde_json::to_value(owner_record(owner, stage)).map_err(persist)?;
        let mut inventory = CommitInventory::project(&project.to_string(), 1);
        let attribution = ownership(project);
        inventory.primary.ownership = attribution.clone();
        inventory.command.ownership = attribution.clone();
        inventory.events[0].ownership = attribution;
        owner.control.require_not_cancelled()?;
        let mut guards = additional.to_vec();
        guards.push(lifecycle.projection_guard);
        self.store
            .commit_with_inventory_with_dispatch(
                gate,
                &key(owner.identity().request_id),
                owner.journal_revision,
                &command(owner.identity().request_id, stage.revision()),
                &value,
                &[NewEvent::new(
                    format!("{COMMAND}{}", owner.identity().request_id),
                    stage.event(),
                    value.clone(),
                )],
                &[],
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        owner.journal_revision = stage.revision();
        Ok(())
    }

    /// Invoke beneath the sole desktop pending ledger lock. Every effect has
    /// an original durable stage before it, and a pessimistic live state before
    /// the call. Error/panic/Drop never releases or retries writer/run creation.
    pub fn advance_ordinary_history_send(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinarySendDisposition> {
        let prior = owner.disposition;
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_send_owner(&gate, session, owner)?;
            self.authenticate_send_journal(&gate, owner)?;
        }
        // Outward reply loss does not discard an already retained Fresh token.
        if matches!(
            prior,
            OrdinarySendDisposition::FreshRetained
                | OrdinarySendDisposition::InferenceHeld
                | OrdinarySendDisposition::HistoricalOnly
        ) {
            return Ok(prior);
        }
        if prior == OrdinarySendDisposition::RecoveryRequired {
            return Err(invalid(
                "The original native send requires recovery; no effect will be retried.",
            ));
        }
        owner.control.require_not_cancelled()?;
        owner.disposition = OrdinarySendDisposition::RecoveryRequired;
        match prior {
            OrdinarySendDisposition::Prepared => {
                self.retain_send_stage(session, owner, Stage::OriginRetained)?;
                owner.disposition = OrdinarySendDisposition::OriginRetained;
            }
            OrdinarySendDisposition::OriginRetained => {
                self.retain_send_stage(session, owner, Stage::WriterReservationClaimed)?;
                owner.control.require_not_cancelled()?;
                let writer = self.reserve_working_copy_writer(
                    session,
                    &owner.original.working_copy,
                    owner.identity().turn_id,
                )?;
                owner.writer = Some(writer);
                owner.disposition = OrdinarySendDisposition::WriterHeld;
            }
            OrdinarySendDisposition::WriterHeld => {
                self.retain_send_stage(session, owner, Stage::RunRegistrationClaimed)?;
                owner.control.require_not_cancelled()?;
                let run = self.register_project_run(
                    session,
                    owner
                        .writer
                        .as_ref()
                        .ok_or_else(|| invalid("Original writer is missing."))?,
                    owner.run_input.clone(),
                )?;
                owner.run = Some(run);
                owner.disposition = OrdinarySendDisposition::RunHeld;
            }
            OrdinarySendDisposition::RunHeld => {
                self.retain_send_stage(session, owner, Stage::ArchivePublicationClaimed)?;
                owner.control.require_not_cancelled()?;
                let result = self.publish_ordinary_history_append(session, &mut owner.append)?;
                // Store custody before returning any inert caller disposition.
                match result {
                    RequestClaimCommit::Fresh { receipt, claim } => {
                        owner.fresh = Some(claim);
                        owner.receipt = Some(receipt);
                        owner.disposition = OrdinarySendDisposition::FreshRetained;
                    }
                    RequestClaimCommit::Existing { receipt } => {
                        owner.receipt = Some(receipt);
                        owner.disposition = OrdinarySendDisposition::HistoricalOnly;
                    }
                }
            }
            _ => return Err(invalid("Original native send state is unavailable.")),
        }
        Ok(owner.disposition)
    }

    /// Exact original receipt recovery only. An unconsumed intent is refused,
    /// so this method cannot cause a previously failed first publication.
    pub fn recover_ordinary_history_send_publication(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinarySendDisposition> {
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_send_owner(&gate, session, owner)?;
            self.authenticate_send_journal(&gate, owner)?;
        }
        if matches!(
            owner.disposition,
            OrdinarySendDisposition::FreshRetained
                | OrdinarySendDisposition::InferenceHeld
                | OrdinarySendDisposition::HistoricalOnly
        ) {
            return Ok(owner.disposition);
        }
        ensure(
            owner.disposition == OrdinarySendDisposition::RecoveryRequired
                && owner.journal_revision == 4
                && owner.append.intent.is_none()
                && owner.append.submitted.is_some()
                && owner.fresh.is_none(),
        )?;
        match self.publish_ordinary_history_append(session, &mut owner.append)? {
            RequestClaimCommit::Existing { receipt } => {
                owner.receipt = Some(receipt);
                owner.disposition = OrdinarySendDisposition::HistoricalOnly;
                Ok(owner.disposition)
            }
            RequestClaimCommit::Fresh { .. } => Err(invalid(
                "Historical recovery cannot recreate a Fresh owner.",
            )),
        }
    }
}

#[cfg(test)]
#[path = "ordinary_history_send_origin_tests.rs"]
mod tests;
