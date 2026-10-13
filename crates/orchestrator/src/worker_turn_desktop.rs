//! Scoped confirmation of one retained native frame. The registry contains only
//! display data, exact User intent and a Stop control; it cannot restore a turn.
use crate::{
    admission::{AdmissionService, AdmissionSetting, DirectedTurnAcknowledgment},
    approval_desktop::ApprovalRegistry,
    connections,
    context_delivery::ContextDeliveryService,
    execution::{CoreSession, ExecutionAuthority},
    native_dispatch::UserApprovalOptions,
    native_worker::{setup_snapshot, PreparedNativeWorkerTurn, RetainedNativeWorkerTurn},
    plans::PlanRegistry,
    service::CoordinatorService,
    Actor, Error, Result,
};
use codeswitch_providers::{ChargeExposure, ProviderKind};
use codeswitch_storage::{redact_text, CommitInventory, NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_TURNS: usize = 64;
const MAX_COMMANDS: usize = 16;
const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const FRESHNESS: Duration = Duration::from_millis(750);
const TICK: Duration = Duration::from_millis(20);
const ENDED: &str =
    "The retained turn is unavailable. Inspect its saved result before preparing another turn.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerTurnConfirmationInput {
    pub dispatch_id: Uuid,
    pub expected_revision: u64,
    pub review_digest: String,
    pub command_id: String,
    pub acknowledge_charge_exposure: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerTurnConfirmationState {
    Queued,
    Applying,
    Acknowledged,
    Rejected,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTurnConfirmationReceipt {
    pub request: WorkerTurnConfirmationInput,
    pub state: WorkerTurnConfirmationState,
    pub message: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerTurnStopInput {
    pub dispatch_id: Uuid,
    pub expected_revision: u64,
    pub command_id: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerTurnStopState {
    Requested,
    AlreadyEnded,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTurnStopReceipt {
    pub request: WorkerTurnStopInput,
    pub state: WorkerTurnStopState,
    pub cancellation_requested: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerTurnPhase {
    WaitingConfirmation,
    Confirming,
    Running,
    Stopping,
    Finished,
    Expired,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTurnView {
    pub dispatch_id: Uuid,
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub team_id: Uuid,
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub workspace_id: Uuid,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub context_manifest_hash: String,
    pub context_input_hash: String,
    pub native_session_id: String,
    pub title: String,
    pub provider: ProviderKind,
    pub account_label: Option<String>,
    pub runtime_version: String,
    pub revision: u64,
    pub review_digest: String,
    pub frame_digest: String,
    pub input_preview: String,
    pub input_bytes: usize,
    pub input_truncated: bool,
    pub input_redacted: bool,
    pub charge_exposure: ChargeExposure,
    pub charge_disclosure: String,
    pub expires_at_ms: u64,
    pub phase: WorkerTurnPhase,
    pub live: bool,
    pub confirm_available: bool,
    pub stop_available: bool,
    pub confirmations: Vec<WorkerTurnConfirmationReceipt>,
    pub stops: Vec<WorkerTurnStopReceipt>,
    pub error: Option<String>,
}

pub struct WorkerTurnWaitOptions {
    confirmation_wait: Duration,
    tool_wait: Duration,
}
impl WorkerTurnWaitOptions {
    pub fn bounded(confirmation_wait: Duration, tool_wait: Duration) -> Result<Self> {
        if confirmation_wait.is_zero() || confirmation_wait > Duration::from_secs(60) {
            return Err(invalid(
                "Confirmation wait must be between zero and 60 seconds",
            ));
        }
        UserApprovalOptions::bounded(tool_wait)?;
        Ok(Self {
            confirmation_wait,
            tool_wait,
        })
    }
}
impl Default for WorkerTurnWaitOptions {
    fn default() -> Self {
        Self {
            confirmation_wait: Duration::from_secs(60),
            tool_wait: Duration::from_secs(45),
        }
    }
}

struct Entry {
    view: WorkerTurnView,
    cancellation: Arc<AtomicBool>,
    validated_at: Instant,
    confirmation_deadline: Instant,
    pending: Option<String>,
    confirmation_selected: bool,
}
#[derive(Default)]
pub struct WorkerTurnRegistry {
    entries: Mutex<BTreeMap<Uuid, Entry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewRecord {
    pub(crate) revision: u64,
    pub(crate) core_instance: Uuid,
    pub(crate) core_generation: u64,
    pub(crate) profile_id: Uuid,
    pub(crate) policy_revision: u64,
    pub(crate) subject: crate::admission::AdmissionSubject,
    pub(crate) view: WorkerTurnView,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConfirmationRecord {
    pub(crate) revision: u64,
    pub(crate) request: WorkerTurnConfirmationInput,
    pub(crate) acknowledgment: DirectedTurnAcknowledgment,
    pub(crate) admission_command_id: String,
    pub(crate) expected_admission_revision: u64,
}

impl WorkerTurnRegistry {
    /// Lock-only display snapshot. A slow owner cannot leave a stale Confirm
    /// action available, and Stop remains independent of native/storage IO.
    pub fn views(&self) -> Result<Vec<WorkerTurnView>> {
        let entries = self.entries.lock().map_err(|_| unavailable())?;
        Ok(entries
            .values()
            .map(|e| {
                let mut view = e.view.clone();
                view.confirm_available &= e.validated_at.elapsed() <= FRESHNESS
                    && Instant::now() < e.confirmation_deadline
                    && view.expires_at_ms > now()
                    && !e.cancellation.load(Ordering::Acquire);
                view.stop_available &= view.live && !e.cancellation.load(Ordering::Acquire);
                view
            })
            .collect())
    }

    pub fn confirm(
        &self,
        input: WorkerTurnConfirmationInput,
    ) -> Result<WorkerTurnConfirmationReceipt> {
        validate_command(&input.command_id)?;
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries
            .get_mut(&input.dispatch_id)
            .ok_or_else(unavailable)?;
        if let Some(receipt) = entry
            .view
            .confirmations
            .iter()
            .find(|r| r.request.command_id == input.command_id)
        {
            return if receipt.request == input {
                Ok(receipt.clone())
            } else {
                Err(invalid("Conflicting confirmation command"))
            };
        }
        if !entry.view.live
            || !entry.view.confirm_available
            || entry.confirmation_selected
            || entry.validated_at.elapsed() > FRESHNESS
            || Instant::now() >= entry.confirmation_deadline
            || entry.view.expires_at_ms <= now()
            || entry.cancellation.load(Ordering::Acquire)
            || input.review_digest != entry.view.review_digest
            || entry.view.input_truncated
            || entry.view.charge_exposure == ChargeExposure::Metered
            || (entry.view.charge_exposure == ChargeExposure::Unknown
                && !input.acknowledge_charge_exposure)
        {
            return Err(denied("This exact turn cannot currently be confirmed"));
        }
        if input.expected_revision != entry.view.revision {
            return Err(Error::StaleRevision {
                expected: input.expected_revision,
                actual: entry.view.revision,
            });
        }
        if entry.view.confirmations.len() >= MAX_COMMANDS {
            return Err(unavailable());
        }
        let receipt = WorkerTurnConfirmationReceipt {
            request: input,
            state: WorkerTurnConfirmationState::Queued,
            message: None,
        };
        entry.pending = Some(receipt.request.command_id.clone());
        entry.confirmation_selected = true;
        entry.view.confirm_available = false;
        entry.view.confirmations.push(receipt.clone());
        advance(&mut entry.view)?;
        Ok(receipt)
    }

    pub fn stop(&self, input: WorkerTurnStopInput) -> Result<WorkerTurnStopReceipt> {
        validate_command(&input.command_id)?;
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries
            .get_mut(&input.dispatch_id)
            .ok_or_else(unavailable)?;
        if let Some(receipt) = entry
            .view
            .stops
            .iter()
            .find(|r| r.request.command_id == input.command_id)
        {
            return if receipt.request == input {
                Ok(receipt.clone())
            } else {
                Err(invalid("Conflicting Stop command"))
            };
        }
        if entry.view.stops.len() >= MAX_COMMANDS || input.expected_revision > entry.view.revision {
            return Err(unavailable());
        }
        let state = if entry.view.live {
            entry.cancellation.store(true, Ordering::Release);
            entry.view.confirm_available = false;
            entry.view.stop_available = false;
            entry.view.phase = WorkerTurnPhase::Stopping;
            advance(&mut entry.view)?;
            WorkerTurnStopState::Requested
        } else if entry.view.phase == WorkerTurnPhase::ReconciliationRequired {
            WorkerTurnStopState::ReconciliationRequired
        } else {
            WorkerTurnStopState::AlreadyEnded
        };
        let receipt = WorkerTurnStopReceipt {
            request: input,
            state,
            cancellation_requested: state == WorkerTurnStopState::Requested,
        };
        entry.view.stops.push(receipt.clone());
        Ok(receipt)
    }

    /// Run on the existing scoped workspace owner. No new thread and no Send or
    /// 'static requirement is imposed on the retained frame or live workspace.
    pub fn drive(
        &self,
        store: &Store,
        session: &CoreSession,
        mut prepared: PreparedNativeWorkerTurn<'_, '_, '_>,
        approvals: &ApprovalRegistry,
        options: WorkerTurnWaitOptions,
    ) -> Result<()> {
        if !prepared.owner_matches(store, session) {
            return Err(denied("Confirmation belongs to another live core/Store"));
        }
        prepared.poll_waiting()?;
        let review = build_review(store, session, &prepared, &options)?;
        prepared.poll_waiting()?;
        persist_review(store, session, &review)?;
        let dispatch = review.view.dispatch_id;
        let cancellation = prepared.cancellation_control();
        self.register(
            review.view.clone(),
            Arc::clone(&cancellation),
            options.confirmation_wait,
        )?;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            match self.confirm_owned(store, session, &mut prepared, options, &review, &mut None)? {
                Some((revision, acknowledgment, tool_options)) => {
                    prepared.drive(revision, Some(acknowledgment), tool_options, approvals)
                }
                None => Ok(()),
            }
        }));
        let result = outcome.unwrap_or_else(|_| Err(unavailable()));
        if result.is_err() {
            cancellation.store(true, Ordering::Release);
        }
        self.finish(dispatch, result.is_err())?;
        result
    }

    /// Runs the same confirmation and approval protocol while keeping the
    /// original prepared/submitted owner on this stack, including failed ACKs.
    pub fn drive_retained<'store, 'workspace, 'session>(
        &self,
        store: &Store,
        session: &CoreSession,
        prepared: PreparedNativeWorkerTurn<'store, 'workspace, 'session>,
        approvals: &ApprovalRegistry,
        options: WorkerTurnWaitOptions,
    ) -> RetainedNativeWorkerTurn<'store, 'workspace, 'session> {
        let mut retained = RetainedNativeWorkerTurn::new(prepared);
        let mut registered = None;
        let mut retained_review = None;
        let mut retained_confirmation = None;
        let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            let prepared = retained.prepared()?;
            if !prepared.owner_matches(store, session) {
                return Err(denied("Confirmation belongs to another live core/Store"));
            }
            prepared.poll_waiting()?;
            let review = build_review(store, session, prepared, &options)?;
            retained_review = Some(review.clone());
            prepared.poll_waiting()?;
            persist_review(store, session, &review)?;
            let cancellation = prepared.cancellation_control();
            self.register(review.view.clone(), cancellation, options.confirmation_wait)?;
            registered = Some(review.view.dispatch_id);
            match self.confirm_owned(
                store,
                session,
                prepared,
                options,
                &review,
                &mut retained_confirmation,
            )? {
                Some((revision, acknowledgment, tool_options)) => retained.drive_submitted(
                    revision,
                    Some(acknowledgment),
                    tool_options,
                    approvals,
                ),
                None => Ok(()),
            }
        }));
        let mut result = outcome.unwrap_or_else(|_| Err(unavailable()));
        if let Some(dispatch) = registered {
            if let Err(error) = self.finish(dispatch, result.is_err()) {
                result = Err(error);
            }
        }
        retained.hold_confirmation(retained_review, retained_confirmation);
        retained.finish(result);
        retained
    }

    fn confirm_owned(
        &self,
        store: &Store,
        session: &CoreSession,
        prepared: &mut PreparedNativeWorkerTurn<'_, '_, '_>,
        options: WorkerTurnWaitOptions,
        review: &ReviewRecord,
        pending: &mut Option<ConfirmationRecord>,
    ) -> Result<Option<(u64, Uuid, UserApprovalOptions)>> {
        let dispatch = review.view.dispatch_id;
        let cancellation = prepared.cancellation_control();
        loop {
            if cancellation.load(Ordering::Acquire) {
                return Ok(None);
            }
            if self.expired(dispatch)? {
                cancellation.store(true, Ordering::Release);
                self.phase(dispatch, WorkerTurnPhase::Expired)?;
                return Ok(None);
            }
            if let Err(error) = prepared.poll_waiting() {
                // Stop may arrive inside the synchronous native preflight.
                // No turn has been admitted here; ending this waiting owner
                // acknowledges that control, without claiming quiescence.
                if cancellation.load(Ordering::Acquire) {
                    return Ok(None);
                }
                return Err(error);
            }
            self.fresh(dispatch)?;
            if let Some(input) = self.take_confirmation(dispatch)? {
                // Renderer eligibility is a hint. Recheck the actual retained
                // turn immediately before recording this exact User consent.
                if let Err(error) = prepared.poll_waiting() {
                    if cancellation.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    return Err(error);
                }
                if cancellation.load(Ordering::Acquire) {
                    return Ok(None);
                }
                if self.expired(dispatch)? {
                    cancellation.store(true, Ordering::Release);
                    self.phase(dispatch, WorkerTurnPhase::Expired)?;
                    return Ok(None);
                }
                let (revision, acknowledgment) =
                    apply_confirmation(store, session, review, &input, pending)?;
                self.receipt_state(
                    dispatch,
                    &input.command_id,
                    WorkerTurnConfirmationState::Acknowledged,
                    None,
                )?;
                if cancellation.load(Ordering::Acquire) {
                    return Ok(None);
                }
                self.phase(dispatch, WorkerTurnPhase::Running)?;
                return Ok(Some((
                    revision,
                    acknowledgment,
                    UserApprovalOptions::bounded(options.tool_wait)?,
                )));
            }
            thread::sleep(TICK);
        }
    }

    fn register(
        &self,
        view: WorkerTurnView,
        cancellation: Arc<AtomicBool>,
        max_wait: Duration,
    ) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        if entries.contains_key(&view.dispatch_id) || entries.len() >= MAX_TURNS {
            return Err(unavailable());
        }
        let confirmation_deadline = Instant::now()
            + max_wait.min(Duration::from_millis(
                view.expires_at_ms.saturating_sub(now()),
            ));
        entries.insert(
            view.dispatch_id,
            Entry {
                view,
                cancellation,
                validated_at: Instant::now(),
                confirmation_deadline,
                pending: None,
                confirmation_selected: false,
            },
        );
        Ok(())
    }
    fn expired(&self, dispatch: Uuid) -> Result<bool> {
        let entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries.get(&dispatch).ok_or_else(unavailable)?;
        Ok(Instant::now() >= entry.confirmation_deadline || now() >= entry.view.expires_at_ms)
    }
    fn fresh(&self, dispatch: Uuid) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        entries
            .get_mut(&dispatch)
            .ok_or_else(unavailable)?
            .validated_at = Instant::now();
        Ok(())
    }
    fn take_confirmation(&self, dispatch: Uuid) -> Result<Option<WorkerTurnConfirmationInput>> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries.get_mut(&dispatch).ok_or_else(unavailable)?;
        if entry.cancellation.load(Ordering::Acquire) {
            return Ok(None);
        }
        let Some(command) = entry.pending.take() else {
            return Ok(None);
        };
        let receipt = entry
            .view
            .confirmations
            .iter_mut()
            .find(|r| r.request.command_id == command)
            .ok_or_else(unavailable)?;
        receipt.state = WorkerTurnConfirmationState::Applying;
        let input = receipt.request.clone();
        entry.view.phase = WorkerTurnPhase::Confirming;
        advance(&mut entry.view)?;
        Ok(Some(input))
    }
    fn receipt_state(
        &self,
        dispatch: Uuid,
        command: &str,
        state: WorkerTurnConfirmationState,
        message: Option<String>,
    ) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries.get_mut(&dispatch).ok_or_else(unavailable)?;
        let receipt = entry
            .view
            .confirmations
            .iter_mut()
            .find(|r| r.request.command_id == command)
            .ok_or_else(unavailable)?;
        receipt.state = state;
        receipt.message = message;
        advance(&mut entry.view)
    }
    fn phase(&self, dispatch: Uuid, phase: WorkerTurnPhase) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries.get_mut(&dispatch).ok_or_else(unavailable)?;
        // A concurrent Stop remains visible while the owner finishes its work.
        if entry.view.phase != WorkerTurnPhase::Stopping || phase == WorkerTurnPhase::Expired {
            entry.view.phase = phase;
        }
        advance(&mut entry.view)
    }
    fn finish(&self, dispatch: Uuid, failed: bool) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| unavailable())?;
        let entry = entries.get_mut(&dispatch).ok_or_else(unavailable)?;
        entry.view.live = false;
        entry.view.confirm_available = false;
        entry.view.stop_available = false;
        entry.view.phase = if failed {
            WorkerTurnPhase::ReconciliationRequired
        } else if entry.view.phase == WorkerTurnPhase::Expired {
            WorkerTurnPhase::Expired
        } else {
            WorkerTurnPhase::Finished
        };
        if failed {
            entry.view.error = Some(ENDED.into());
        }
        for receipt in &mut entry.view.confirmations {
            if matches!(
                receipt.state,
                WorkerTurnConfirmationState::Queued | WorkerTurnConfirmationState::Applying
            ) {
                receipt.state = if failed {
                    WorkerTurnConfirmationState::ReconciliationRequired
                } else {
                    WorkerTurnConfirmationState::Rejected
                };
                receipt.message = Some(
                    if failed {
                        ENDED
                    } else {
                        "This turn ended before confirmation completed."
                    }
                    .into(),
                );
            }
        }
        entry.pending = None;
        advance(&mut entry.view)
    }
}

impl CoordinatorService {
    pub fn drive_worker_turn(
        &self,
        session: &CoreSession,
        prepared: PreparedNativeWorkerTurn<'_, '_, '_>,
        registry: &WorkerTurnRegistry,
        approvals: &ApprovalRegistry,
        options: WorkerTurnWaitOptions,
    ) -> Result<()> {
        registry.drive(&self.store, session, prepared, approvals, options)
    }
    pub fn drive_worker_turn_retained<'store, 'workspace, 'session>(
        &self,
        session: &CoreSession,
        prepared: PreparedNativeWorkerTurn<'store, 'workspace, 'session>,
        registry: &WorkerTurnRegistry,
        approvals: &ApprovalRegistry,
        options: WorkerTurnWaitOptions,
    ) -> RetainedNativeWorkerTurn<'store, 'workspace, 'session> {
        registry.drive_retained(&self.store, session, prepared, approvals, options)
    }
}

fn build_review(
    store: &Store,
    session: &CoreSession,
    prepared: &PreparedNativeWorkerTurn<'_, '_, '_>,
    options: &WorkerTurnWaitOptions,
) -> Result<ReviewRecord> {
    let request = prepared.request();
    let setup = setup_snapshot(store, request.subject.run_id(), request.subject.action_id())?
        .ok_or_else(unavailable)?;
    if setup.frame_digest.as_deref() != Some(prepared.frame_digest().as_str())
        || setup.dispatch_id != request.dispatch_id
        || setup.core_instance != session.instance()
        || setup.core_generation != session.generation()
    {
        return Err(unavailable());
    }
    let admission = AdmissionService::new(store).snapshot()?;
    let profile = admission
        .profiles
        .get(&request.profile_id)
        .ok_or_else(unavailable)?;
    let context = ContextDeliveryService::new(store)
        .snapshot(request.subject.run_id(), request.subject.action_id())?
        .ok_or_else(unavailable)?;
    let binding = &context.record.package.manifest.binding;
    let team_id = binding.team_id.parse().map_err(|_| unavailable())?;
    let plan = PlanRegistry::new(store)
        .snapshot(team_id)?
        .ok_or_else(unavailable)?;
    let approved = plan.approved.as_ref().ok_or_else(unavailable)?;
    let assignment_id = binding
        .assignment_id
        .as_deref()
        .ok_or_else(unavailable)?
        .parse()
        .map_err(|_| unavailable())?;
    let assignment = approved
        .assignments
        .iter()
        .find(|a| a.id == assignment_id)
        .ok_or_else(unavailable)?;
    let account = connections::load_registry(store)?
        .connections
        .into_iter()
        .find(|c| c.id == profile.connection.id.to_string())
        .ok_or_else(unavailable)?;
    let input = &context.record.package.provider_input;
    let redacted = redact_text(input);
    let input_redacted = redacted != *input;
    let input_truncated = redacted.len() > MAX_PREVIEW_BYTES;
    let mut input_preview = redacted;
    if input_truncated {
        let mut end = MAX_PREVIEW_BYTES;
        while !input_preview.is_char_boundary(end) {
            end -= 1;
        }
        input_preview.truncate(end);
    }
    let wait_ms = options
        .confirmation_wait
        .min(prepared.remaining_runtime())
        .as_millis() as u64;
    let expires_at_ms = now().saturating_add(wait_ms).min(profile.expires_at_ms);
    if expires_at_ms <= now() {
        return Err(denied("Retained turn has no remaining confirmation time"));
    }
    let mut view = WorkerTurnView {
        dispatch_id: request.dispatch_id, project_id: setup.project_id, run_id: request.subject.run_id(), action_id: request.subject.action_id(),
        team_id, assignment_id, assignment_generation: assignment.generation,
        workspace_id: binding.workspace_id.as_deref().ok_or_else(unavailable)?.parse().map_err(|_| unavailable())?,
        approved_plan_revision: approved.revision, approved_plan_hash: approved.content_hash.clone(),
        context_manifest_hash: context.record.package.manifest.content_hash.clone(), context_input_hash: hash_bytes(input.as_bytes()),
        native_session_id: prepared.native_session_id().ok_or_else(unavailable)?.into(),
        title: redact_text(&assignment.title), provider: profile.connection.provider,
        account_label: account.account_label, runtime_version: profile.connection.runtime_version.clone(),
        revision: 1, review_digest: String::new(), frame_digest: prepared.frame_digest(), input_preview, input_bytes: input.len(), input_truncated, input_redacted,
        charge_exposure: profile.charge_exposure,
        charge_disclosure: match profile.charge_exposure {
            ChargeExposure::SubscriptionOnly => "This qualified configuration uses the connected subscription. Confirming starts one directed turn; tool requests require their separate review.",
            ChargeExposure::Unknown => "Charge exposure cannot be established for this subscription configuration. Confirming acknowledges possible charges for this exact directed turn. Token and time limits are not guaranteed currency caps. Automatic API fallback is disabled.",
            ChargeExposure::Metered => "Metered execution is unavailable through this subscription connector.",
        }.into(),
        expires_at_ms, phase: WorkerTurnPhase::WaitingConfirmation, live: true,
        confirm_available: !input_truncated && profile.charge_exposure != ChargeExposure::Metered,
        stop_available: true, confirmations: vec![], stops: vec![], error: None,
    };
    view.review_digest = digest(&view)?;
    Ok(ReviewRecord {
        revision: 1,
        core_instance: session.instance(),
        core_generation: session.generation(),
        profile_id: request.profile_id,
        policy_revision: binding.policy_revision,
        subject: request.subject.clone(),
        view,
    })
}

fn persist_review(store: &Store, session: &CoreSession, review: &ReviewRecord) -> Result<()> {
    let execution = current_core(store, session)?;
    let value = serde_json::to_value(review).map_err(persistence)?;
    let key = review_key(review.view.dispatch_id);
    // An original review is immutable. Loading one never authorizes a new owner.
    if store.load_projection(&key).map_err(persistence)?.is_some() {
        return Err(unavailable());
    }
    let result = store
        .commit_with_inventory(
            &key,
            0,
            &format!("worker-turn-review.{}", review.view.dispatch_id),
            &value,
            &[NewEvent::new(
                review.view.project_id.to_string(),
                "workerTurnReviewPrepared",
                value.clone(),
            )],
            &[],
            &[ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: execution.revision,
            }],
            &CommitInventory::project(&review.view.project_id.to_string(), 1),
        )
        .map_err(persistence)?;
    if result.duplicate {
        return Err(unavailable());
    }
    Ok(())
}

fn apply_confirmation(
    store: &Store,
    session: &CoreSession,
    review: &ReviewRecord,
    input: &WorkerTurnConfirmationInput,
    pending: &mut Option<ConfirmationRecord>,
) -> Result<(u64, Uuid)> {
    if input.dispatch_id != review.view.dispatch_id
        || input.review_digest != review.view.review_digest
        || input.expected_revision != review.view.revision
        || now() >= review.view.expires_at_ms
        || (review.view.charge_exposure == ChargeExposure::Unknown
            && !input.acknowledge_charge_exposure)
    {
        return Err(denied("Confirmation does not match the retained review"));
    }
    let service = AdmissionService::new(store);
    let state = service.snapshot()?;
    let execution = current_core(store, session)?;
    let run = execution
        .runs
        .get(&review.view.run_id)
        .ok_or_else(unavailable)?;
    if run.lease.generation != review.subject.generation() {
        return Err(unavailable());
    }
    let acknowledgment = DirectedTurnAcknowledgment {
        id: Uuid::new_v4(),
        subject: review.subject.clone(),
        project_id: review.view.project_id,
        profile_id: review.profile_id,
        policy_revision: review.policy_revision,
        request_hash: review.view.frame_digest.clone(),
        expires_at_ms: review.view.expires_at_ms,
        consumed_by: None,
    };
    let record = ConfirmationRecord {
        revision: 1,
        request: input.clone(),
        acknowledgment,
        admission_command_id: format!("worker-turn-ack.{}", review.view.dispatch_id),
        expected_admission_revision: state.revision,
    };
    *pending = Some(record.clone());
    let key = confirmation_key(input.dispatch_id);
    let command = format!("worker-turn-confirm.{}", input.dispatch_id);
    let value = serde_json::to_value(&record).map_err(persistence)?;
    if let Err(error) = store.commit_with_inventory(
        &key,
        0,
        &command,
        &value,
        &[NewEvent::new(
            review.view.project_id.to_string(),
            "workerTurnConfirmationPrepared",
            value.clone(),
        )],
        &[],
        &[ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: execution.revision,
        }],
        &CommitInventory::project(&review.view.project_id.to_string(), 1),
    ) {
        // Same live call can recognize its exact committed response after an
        // acknowledgment loss; a different intent cannot replace these bytes.
        let receipt = store
            .load_command_evidence(&key, &command)
            .map_err(persistence)?;
        if !receipt.is_some_and(|r| {
            r.projection == value
                && r.result.revision == 1
                && r.events.len() == 1
                && r.events[0].payload == value
        }) {
            return Err(persistence(error));
        }
    }
    let updated = service.update_setting(
        session,
        &record.admission_command_id,
        record.expected_admission_revision,
        &Actor::User,
        AdmissionSetting::Acknowledge(record.acknowledgment.clone()),
    )?;
    let stored = updated
        .acknowledgments
        .get(&record.acknowledgment.id)
        .ok_or_else(unavailable)?;
    if serde_json::to_value(stored).map_err(persistence)?
        != serde_json::to_value(&record.acknowledgment).map_err(persistence)?
    {
        return Err(unavailable());
    }
    Ok((updated.revision, record.acknowledgment.id))
}

fn current_core(
    store: &Store,
    session: &CoreSession,
) -> Result<crate::execution::ExecutionSnapshot> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(denied("Worker confirmation belongs to a fenced core"));
    }
    Ok(state)
}
fn review_key(dispatch: Uuid) -> String {
    format!("worker.turn.review.v1:{dispatch}")
}
fn confirmation_key(dispatch: Uuid) -> String {
    format!("worker.turn.confirmation.v1:{dispatch}")
}
fn advance(view: &mut WorkerTurnView) -> Result<()> {
    view.revision = view.revision.checked_add(1).ok_or_else(unavailable)?;
    Ok(())
}
fn validate_command(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        Err(invalid("A bounded command identity is required"))
    } else {
        Ok(())
    }
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash_bytes(&serde_json::to_vec(value).map_err(persistence)?))
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn unavailable() -> Error {
    Error::InvalidState(ENDED.into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
