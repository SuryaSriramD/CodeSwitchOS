//! Explicit confirmation/Stop for an original supervisor owner. Registry data is
//! display and User intent only; it cannot reconstruct a transport or result.
use crate::{
    admission::{AdmissionService, AdmissionSetting, DirectedTurnAcknowledgment},
    execution::CoreSession,
    native_supervisor::PreparedNativeSupervisorTurn,
    qualification::QualifiedSupervisorRegistration,
    service::CoordinatorService,
    supervisor_request::{self, child, denied, digest, persist, value, PreparedSupervisorRequest},
    Actor, Result,
};
use codeswitch_providers::ChargeExposure;
use codeswitch_storage::{CommitInventory, NewEvent};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorConfirmationInput {
    pub request_id: Uuid,
    pub command_id: String,
    pub review_digest: String,
    pub acknowledge_charge_exposure: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisorTurnPhase {
    WaitingConfirmation,
    Confirming,
    Running,
    ResultPending,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorTurnView {
    pub request: supervisor_request::SupervisorRequestView,
    pub phase: SupervisorTurnPhase,
    pub review_digest: String,
    pub frame_digest: String,
    pub input_preview: String,
    pub input_bytes: usize,
    pub input_redacted: bool,
    pub charge_exposure: ChargeExposure,
    pub expires_at_ms: u64,
    pub live: bool,
    pub stop_requested: bool,
    pub confirm_available: bool,
    pub confirmation: Option<SupervisorConfirmationInput>,
    pub confirmation_acknowledged: bool,
    pub error: Option<String>,
    pub persistence_pending: bool,
    pub quiescence_verified: bool,
}
struct Entry {
    view: SupervisorTurnView,
    stop: Arc<AtomicBool>,
    queued: Option<SupervisorConfirmationInput>,
}
#[derive(Default)]
pub struct SupervisorTurnRegistry {
    entries: Mutex<BTreeMap<Uuid, Entry>>,
}
impl SupervisorTurnRegistry {
    pub fn views(&self) -> Result<Vec<SupervisorTurnView>> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| denied("Supervisor registry unavailable"))?
            .values()
            .map(|e| e.view.clone())
            .collect())
    }
    pub fn confirm(&self, input: SupervisorConfirmationInput) -> Result<SupervisorTurnView> {
        if input.command_id.is_empty()
            || input.command_id.len() > 128
            || !input
                .command_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        {
            return Err(denied("Invalid confirmation identity"));
        }
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| denied("Supervisor registry unavailable"))?;
        if entries
            .values()
            .filter_map(|e| e.view.confirmation.as_ref())
            .any(|p| p.command_id == input.command_id && p != &input)
        {
            return Err(denied("Confirmation identity is already bound"));
        }
        let entry = entries
            .get_mut(&input.request_id)
            .ok_or_else(|| denied("Original supervisor owner unavailable"))?;
        if let Some(prior) = &entry.view.confirmation {
            return if prior == &input {
                Ok(entry.view.clone())
            } else {
                Err(denied("Another exact confirmation is retained"))
            };
        }
        if !entry.view.confirm_available
            || entry.stop.load(Ordering::Acquire)
            || now() >= entry.view.expires_at_ms
            || input.review_digest != entry.view.review_digest
            || (entry.view.charge_exposure == ChargeExposure::Unknown
                && !input.acknowledge_charge_exposure)
        {
            return Err(denied(
                "Explicit exact-input and charge confirmation is required",
            ));
        }
        entry.queued = Some(input.clone());
        entry.view.confirmation = Some(input);
        entry.view.phase = SupervisorTurnPhase::Confirming;
        entry.view.confirm_available = false;
        Ok(entry.view.clone())
    }
    pub fn stop(&self, request_id: Uuid) -> Result<SupervisorTurnView> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| denied("Supervisor registry unavailable"))?;
        let entry = entries
            .get_mut(&request_id)
            .ok_or_else(|| denied("Original supervisor owner unavailable"))?;
        entry.stop.store(true, Ordering::Release);
        entry.view.stop_requested = true;
        entry.view.confirm_available = false;
        entry.view.phase = SupervisorTurnPhase::ReconciliationRequired;
        Ok(entry.view.clone())
    }
    pub fn shutdown(&self) {
        if let Ok(entries) = self.entries.lock() {
            for e in entries.values() {
                e.stop.store(true, Ordering::Release);
            }
        }
    }
    fn publish(&self, view: SupervisorTurnView, stop: Arc<AtomicBool>) -> Result<()> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| denied("Supervisor registry unavailable"))?;
        if entries.len() >= 64 || entries.contains_key(&view.request.request_id) {
            return Err(denied(
                "Supervisor owner is already retained or registry is full",
            ));
        }
        entries.insert(
            view.request.request_id,
            Entry {
                view,
                stop,
                queued: None,
            },
        );
        Ok(())
    }
    fn retain_failure(
        &self,
        record: &supervisor_request::Record,
        stop: Arc<AtomicBool>,
        error: Option<String>,
        pending: bool,
    ) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(entry) = entries.get_mut(&record.view.request_id) {
                entry.view.phase = SupervisorTurnPhase::ReconciliationRequired;
                entry.view.error = error;
                entry.view.persistence_pending = pending;
                entry.view.confirm_available = false;
                entry.view.stop_requested = stop.load(Ordering::Acquire);
            } else if entries.len() < 64 {
                let view = SupervisorTurnView {
                    request: record.view.clone(),
                    phase: SupervisorTurnPhase::ReconciliationRequired,
                    review_digest: String::new(),
                    frame_digest: String::new(),
                    input_preview: String::new(),
                    input_bytes: 0,
                    input_redacted: false,
                    charge_exposure: ChargeExposure::Unknown,
                    expires_at_ms: 0,
                    live: true,
                    stop_requested: stop.load(Ordering::Acquire),
                    confirm_available: false,
                    confirmation: None,
                    confirmation_acknowledged: false,
                    error,
                    persistence_pending: pending,
                    quiescence_verified: false,
                };
                entries.insert(
                    record.view.request_id,
                    Entry {
                        view,
                        stop,
                        queued: None,
                    },
                );
            }
        }
    }
    fn take(&self, id: Uuid) -> Result<Option<SupervisorConfirmationInput>> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| denied("Supervisor registry unavailable"))?
            .get_mut(&id)
            .ok_or_else(|| denied("Supervisor owner disappeared"))?
            .queued
            .take())
    }
    fn update(
        &self,
        id: Uuid,
        phase: SupervisorTurnPhase,
        error: Option<String>,
        acknowledged: bool,
    ) {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(e) = entries.get_mut(&id) {
                e.view.phase = phase;
                e.view.error = error;
                e.view.confirm_available = false;
                e.view.confirmation_acknowledged |= acknowledged;
                e.view.stop_requested = e.stop.load(Ordering::Acquire);
            }
        }
    }
}
impl CoordinatorService {
    /// Real production caller. The entire original owner stays on this stack
    /// through errors/pending ACKs until application shutdown. User Stop never
    /// reenables inference or turns process observations into reconciliation.
    pub fn drive_supervisor_request(
        &self,
        session: &CoreSession,
        prepared: PreparedSupervisorRequest,
        registration: QualifiedSupervisorRegistration,
        stop: Arc<AtomicBool>,
        shutdown: &AtomicBool,
        registry: &SupervisorTurnRegistry,
    ) -> Result<()> {
        let mut owner = match PreparedNativeSupervisorTurn::prepare(
            AdmissionService::with_runtime_policy_trust(&self.store, self.runtime_policy_trust),
            session,
            &prepared,
            registration,
            stop,
        ) {
            Ok(owner) => owner,
            Err(error) => {
                let _ =
                    supervisor_request::fence_preparation(&self.store, session, &prepared.record);
                return Err(error);
            }
        };
        let id = owner.record().view.request_id;
        let mut pending_confirmation: Option<PendingConfirmation> = None;
        let mut pending_review: Option<serde_json::Value> = None;
        let execution = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            if !owner.ready() {
                return Err(denied(
                    owner
                        .error()
                        .unwrap_or("Supervisor setup did not become ready"),
                ));
            }
            let input = owner.input()?;
            if input.len() > 64 * 1024 {
                return Err(denied("Supervisor confirmation input exceeds bound"));
            }
            let admission = AdmissionService::new(&self.store).snapshot()?;
            let profile = admission
                .profiles
                .get(&owner.record().view.profile_id)
                .ok_or_else(|| denied("Supervisor profile disappeared"))?;
            let remaining = owner.remaining_runtime().min(Duration::from_secs(60));
            let expires = now()
                .saturating_add(remaining.as_millis() as u64)
                .min(profile.expires_at_ms);
            let preview = codeswitch_storage::redact_text(&input);
            let mut view = SupervisorTurnView {
                request: owner.record().view.clone(),
                phase: SupervisorTurnPhase::WaitingConfirmation,
                review_digest: String::new(),
                frame_digest: owner.frame_digest()?,
                input_redacted: preview != input,
                input_preview: preview,
                input_bytes: input.len(),
                charge_exposure: profile.charge_exposure,
                expires_at_ms: expires,
                live: true,
                stop_requested: false,
                confirm_available: profile.charge_exposure != ChargeExposure::Metered,
                confirmation: None,
                confirmation_acknowledged: false,
                error: None,
                persistence_pending: false,
                quiescence_verified: false,
            };
            view.review_digest = digest(&view)?;
            let review = value(&view)?;
            pending_review = Some(review.clone());
            persist_review(&self.store, &view)?;
            registry.publish(view.clone(), owner.stop_control())?;
            pending_review = None;
            let deadline = Instant::now() + remaining;
            let confirmation = loop {
                owner.poll_waiting()?;
                if shutdown.load(Ordering::Acquire)
                    || Instant::now() >= deadline
                    || now() >= expires
                {
                    return Err(denied("Supervisor confirmation expired or stopped"));
                }
                if let Some(input) = registry.take(id)? {
                    break input;
                }
                thread::sleep(Duration::from_millis(20));
            };
            let ack = DirectedTurnAcknowledgment {
                id: supervisor_request::id(&owner.record().command.command_id, "ack"),
                subject: prepared.admit_request().subject,
                project_id: view.request.project_id,
                profile_id: view.request.profile_id,
                policy_revision: owner.record().bindings.policy_revision,
                request_hash: view.frame_digest,
                expires_at_ms: expires,
                consumed_by: None,
            };
            let original_revision = AdmissionService::new(&self.store).snapshot()?.revision;
            pending_confirmation = Some(PendingConfirmation {
                value: json_confirmation(&confirmation, &ack, original_revision)?,
                ack: ack.clone(),
                expected_revision: original_revision,
            });
            let pending = pending_confirmation
                .as_ref()
                .expect("original confirmation retained");
            let key = format!("supervisor.native.confirmation.v1.{id}");
            let command = child(id, "confirmation");
            if let Err(error) =
                persist_confirmation(&self.store, id, view.request.project_id, &pending.value)
            {
                let receipt = self
                    .store
                    .load_command_evidence(&key, &command)
                    .map_err(persist)?;
                if !receipt.is_some_and(|r| {
                    r.projection == pending.value
                        && r.result.revision == 1
                        && r.events.len() == 1
                        && r.events[0].payload == pending.value
                }) {
                    return Err(persist(error));
                }
            }
            supervisor_request::check_stop(&owner.stop_control())?;
            let admitted = AdmissionService::new(&self.store).update_setting(
                session,
                &child(id, "ack"),
                pending.expected_revision,
                &Actor::User,
                AdmissionSetting::Acknowledge(pending.ack.clone()),
            )?;
            registry.update(id, SupervisorTurnPhase::Running, None, true);
            owner.submit(admitted.revision, ack.id)?;
            pending_confirmation = None;
            loop {
                if shutdown.load(Ordering::Acquire) {
                    return Err(denied("Application shutdown stopped supervisor"));
                }
                if owner.drive_once()? {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            registry.update(id, SupervisorTurnPhase::ResultPending, None, true);
            owner.apply_completed(self)?;
            Ok(())
        }));
        let result = match execution {
            Ok(result) => result,
            Err(_) => Err(denied("Supervisor owner caught an unwind")),
        };
        if let Err(error) = result {
            owner.fail(error);
        } else {
            owner.fence();
        }
        registry.update(
            id,
            SupervisorTurnPhase::ReconciliationRequired,
            owner.error().map(str::to_owned),
            false,
        );
        registry.retain_failure(
            owner.record(),
            owner.stop_control(),
            owner.error().map(str::to_owned),
            pending_review.is_some()
                || pending_confirmation.is_some()
                || owner.persistence_pending(),
        );
        // Inert retention; no fresh frame, claim, approval or writer release.
        while !shutdown.load(Ordering::Acquire) {
            owner.poll_stopped();
            thread::sleep(Duration::from_millis(20));
        }
        // Retain exact confirmation bytes through this entire owner lifetime.
        drop(pending_review);
        drop(pending_confirmation);
        owner.fence();
        owner.poll_stopped();
        Ok(())
    }
}
// These fixed writers preserve only original review/confirmation metadata.
// The live owner and separate admission still authorize any provider input.
fn persist_review(
    store: &codeswitch_storage::Store,
    view: &SupervisorTurnView,
) -> Result<codeswitch_storage::CommitResult> {
    let id = view.request.request_id;
    let review = value(view)?;
    store
        .commit_with_inventory(
            &format!("supervisor.native.review.v1.{id}"),
            0,
            &child(id, "review"),
            &review,
            &[NewEvent::new(
                view.request.project_id.to_string(),
                "supervisorTurnReviewPrepared",
                review.clone(),
            )],
            &[],
            &[],
            &CommitInventory::project(&view.request.project_id.to_string(), 1),
        )
        .map_err(persist)
}
fn persist_confirmation(
    store: &codeswitch_storage::Store,
    request: Uuid,
    project: Uuid,
    confirmation: &serde_json::Value,
) -> codeswitch_storage::Result<codeswitch_storage::CommitResult> {
    store.commit_with_inventory(
        &format!("supervisor.native.confirmation.v1.{request}"),
        0,
        &child(request, "confirmation"),
        confirmation,
        &[NewEvent::new(
            project.to_string(),
            "supervisorTurnConfirmed",
            confirmation.clone(),
        )],
        &[],
        &[],
        &CommitInventory::project(&project.to_string(), 1),
    )
}
struct PendingConfirmation {
    value: serde_json::Value,
    ack: DirectedTurnAcknowledgment,
    expected_revision: u64,
}
fn json_confirmation(
    input: &SupervisorConfirmationInput,
    ack: &DirectedTurnAcknowledgment,
    revision: u64,
) -> Result<serde_json::Value> {
    value(&(input, ack, revision))
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
#[cfg(test)]
#[path = "supervisor_turn_desktop_tests.rs"]
mod tests;
