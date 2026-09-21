//! Trusted desktop command broker. Live turns remain on their scoped owner thread;
//! the shared registry contains only bounded commands and redacted display data.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    native_dispatch::ManagedNativeTurn,
    service::CoordinatorService,
    tool_approvals::{RequestValidity, ResponseState, ToolApprovalSnapshot, ToolDecision},
    worker_input::{
        self, WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputAnswerState,
        WorkerInputTurnPhase, WorkerInputTurnView,
    },
    Actor, Error, Result,
};
use codeswitch_storage::{redact_value, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const PREFIX: &str = "native.tool.requests.v1:";
const MAX_TURNS: usize = 16;
const MAX_COMMANDS: usize = 128;
const MAX_REQUESTS: usize = 64;
const MAX_REVIEW_BYTES: usize = 32 * 1024;
const TICK: Duration = Duration::from_millis(20);
const RECOVERY_WINDOW: Duration = Duration::from_secs(3);
const ELIGIBILITY_HINT_AGE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolDecisionInput {
    pub dispatch_id: Uuid,
    pub approval_id: Uuid,
    pub expected_revision: u64,
    pub identity_digest: String,
    pub command_id: String,
    pub choice: ToolDecision,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolDecisionState {
    Queued,
    Applying,
    Applied,
    Rejected,
    RetryRequired,
    ReconciliationRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDecisionReceipt {
    pub command_id: String,
    pub request: ToolDecisionInput,
    pub state: ToolDecisionState,
    pub message: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalTurnPhase {
    Running,
    Stopping,
    Finished,
    RetryRequired,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestView {
    pub approval_id: Uuid,
    pub identity_digest: String,
    pub revision: u64,
    pub review: Value,
    pub details_omitted: bool,
    pub deadline_ms: u64,
    pub validity: RequestValidity,
    pub decision: Option<ToolDecision>,
    pub response: ResponseState,
    pub native_resolved: bool,
    pub user_decision_available: bool,
    pub approve_once_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalTurnView {
    pub dispatch_id: Uuid,
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub action_id: Uuid,
    /// Current approval projection revision, not a native transport sequence.
    pub revision: u64,
    pub phase: ApprovalTurnPhase,
    pub requests: Vec<ApprovalRequestView>,
    pub commands: Vec<ToolDecisionReceipt>,
    pub error: Option<String>,
    pub live: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalHistoryInput {
    pub project_id: Option<Uuid>,
    pub after: Option<String>,
    pub limit: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalHistoryPage {
    pub turns: Vec<ApprovalTurnView>,
    pub next_cursor: Option<String>,
}

#[derive(Default)]
pub struct ApprovalRegistry {
    state: Mutex<RegistryState>,
}
#[derive(Default)]
struct RegistryState {
    turns: BTreeMap<Uuid, RegisteredTurn>,
    order: VecDeque<Uuid>,
}
struct RegisteredTurn {
    view: ApprovalTurnView,
    commands: BTreeMap<String, CommandEntry>,
    queue: VecDeque<String>,
    cancellation_requested: bool,
    inputs: Option<WorkerInputTurnView>,
    input_commands: BTreeMap<String, WorkerInputAnswerReceipt>,
    input_queue: VecDeque<String>,
}
struct CommandEntry {
    receipt: ToolDecisionReceipt,
}

impl ApprovalRegistry {
    fn lock(&self) -> Result<MutexGuard<'_, RegistryState>> {
        self.state.lock().map_err(|_| unavailable())
    }
    /// No Store, helper, provider or workspace IO occurs under this status lock.
    pub fn views(&self) -> Result<Vec<ApprovalTurnView>> {
        Ok(self
            .lock()?
            .turns
            .values()
            .map(view_with_commands)
            .collect())
    }
    /// Bounded inert status only; live native owners stay on their original thread.
    pub fn worker_inputs(&self) -> Result<Vec<WorkerInputTurnView>> {
        let state = self.lock()?;
        let mut views = Vec::new();
        for entry in state.turns.values() {
            if let Some(view) = &entry.inputs {
                if view.requests.len() > 8 || entry.input_commands.len() > 16 {
                    return Err(unavailable());
                }
                let mut view = view.clone();
                view.commands = entry.input_commands.values().cloned().collect();
                views.push(view);
            }
        }
        if serde_json::to_vec(&views).map_err(|_| unavailable())?.len() > 8 * 1024 * 1024 {
            return Err(unavailable());
        }
        Ok(views)
    }
    /// Exact durable ACK precedes registry lookup, including after restart. A
    /// receipt can settle history but never reconstruct an owner or enqueue bytes.
    pub fn answer_worker_input(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        input: WorkerInputAnswerInput,
    ) -> Result<WorkerInputAnswerReceipt> {
        worker_input::validate_answer_shape(&input)?;
        if let Some(receipt) = worker_input::answer_receipt(service, session, &input)? {
            return Ok(receipt);
        }
        let mut state = self.lock()?;
        let entry = state
            .turns
            .get_mut(&input.dispatch_id)
            .ok_or_else(|| Error::Permission("No original live input owner exists".into()))?;
        if let Some(receipt) = entry.input_commands.get(&input.command_id) {
            if receipt.request != input {
                return Err(Error::InvalidInput(
                    "Conflicting input answer command".into(),
                ));
            }
            // A queued exact command is already retained. Uncertain commands
            // are reconciled only by history/owner observation, never requeued.
            return Ok(receipt.clone());
        }
        let view = entry.inputs.as_ref().ok_or_else(unavailable)?;
        let request = view
            .requests
            .iter()
            .find(|r| r.input_id == input.input_id)
            .ok_or_else(unavailable)?;
        if !view.live
            || entry.cancellation_requested
            || !request.answer_available
            || request.request_digest != input.request_digest
            || request.deadline_ms <= now()
        {
            return Err(Error::Permission(
                "Input request is no longer available".into(),
            ));
        }
        if view.revision != input.expected_revision {
            return Err(Error::StaleRevision {
                expected: input.expected_revision,
                actual: view.revision,
            });
        }
        if entry.input_commands.len() >= 16 {
            return Err(Error::InvalidState(
                "Input answer command bound exceeded".into(),
            ));
        }
        let receipt = WorkerInputAnswerReceipt {
            command_id: input.command_id.clone(),
            request: input,
            revision: 0,
            state: WorkerInputAnswerState::Queued,
            message: None,
        };
        entry.input_queue.push_back(receipt.command_id.clone());
        entry
            .input_commands
            .insert(receipt.command_id.clone(), receipt.clone());
        Ok(receipt)
    }
    fn next_input_command(&self, dispatch: Uuid) -> Result<Option<WorkerInputAnswerInput>> {
        let mut state = self.lock()?;
        let entry = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        let Some(id) = entry.input_queue.pop_front() else {
            return Ok(None);
        };
        let receipt = entry.input_commands.get_mut(&id).ok_or_else(unavailable)?;
        receipt.state = WorkerInputAnswerState::Applying;
        Ok(Some(receipt.request.clone()))
    }
    fn input_command_result(
        &self,
        dispatch: Uuid,
        command: &str,
        result: &Result<WorkerInputAnswerReceipt>,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let entry = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        let receipt = entry
            .input_commands
            .get_mut(command)
            .ok_or_else(unavailable)?;
        match result {
            Ok(actual) => {
                if actual.request != receipt.request
                    || actual.command_id != command
                    || actual.revision == 0
                {
                    return Err(unavailable());
                }
                if actual.revision >= receipt.revision {
                    *receipt = actual.clone();
                }
            }
            Err(error) => {
                if receipt.revision == 0 {
                    receipt.state = if matches!(error, Error::Persistence(_)) {
                        WorkerInputAnswerState::RetryRequired
                    } else {
                        WorkerInputAnswerState::Rejected
                    };
                    receipt.message=Some(if matches!(error,Error::Persistence(_)){"Answer persistence is uncertain; the original owner is stopping. Recover only this exact command."}else{"Answer was rejected because its original request or current authority changed."}.into());
                }
            }
        }
        Ok(())
    }
    fn publish_inputs(&self, dispatch: Uuid, view: Option<WorkerInputTurnView>) -> Result<()> {
        let Some(mut view) = view else { return Ok(()) };
        if view.requests.len() > 8 || view.commands.len() > 16 {
            return Err(unavailable());
        }
        let mut state = self.lock()?;
        let entry = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        if view.dispatch_id != dispatch
            || view.project_id != entry.view.project_id
            || view.run_id != entry.view.run_id
            || view.action_id != entry.view.action_id
            || entry
                .inputs
                .as_ref()
                .is_some_and(|old| old.revision > view.revision)
        {
            return Err(unavailable());
        }
        for receipt in view.commands.drain(..) {
            if let Some(old) = entry.input_commands.get(&receipt.command_id) {
                if old.request != receipt.request {
                    return Err(unavailable());
                }
                if old.revision > receipt.revision {
                    continue;
                }
            } else if entry.input_commands.len() >= 16 {
                return Err(unavailable());
            }
            entry
                .input_commands
                .insert(receipt.command_id.clone(), receipt);
        }
        if entry.cancellation_requested {
            view.live = false;
            if view.phase != WorkerInputTurnPhase::Finished {
                view.phase = WorkerInputTurnPhase::Stopping;
            }
            for row in &mut view.requests {
                row.answer_available = false;
            }
        }
        entry.inputs = Some(view);
        Ok(())
    }
    /// Queue one exact User choice. This returns queue state, not authorization
    /// or proof that a native response was written. Only the owner calls decide_tool.
    pub fn decide(&self, input: ToolDecisionInput) -> Result<ToolDecisionReceipt> {
        validate_input(&input)?;
        let mut state = self.lock()?;
        let entry = state.turns.get_mut(&input.dispatch_id).ok_or_else(|| {
            Error::Permission("No live owner exists for this tool request".into())
        })?;
        if let Some(old) = entry.commands.get_mut(&input.command_id) {
            if old.receipt.request != input {
                return Err(Error::InvalidInput(
                    "Conflicting tool decision command".into(),
                ));
            }
            if old.receipt.state == ToolDecisionState::RetryRequired
                && entry.view.live
                && !entry.cancellation_requested
            {
                old.receipt.state = ToolDecisionState::Queued;
                old.receipt.message = None;
                entry.queue.push_back(input.command_id);
            }
            return Ok(old.receipt.clone());
        }
        let request = entry
            .view
            .requests
            .iter()
            .find(|r| r.approval_id == input.approval_id)
            .ok_or_else(|| Error::Permission("Unknown tool request".into()))?;
        if !entry.view.live
            || entry.cancellation_requested
            || !request.user_decision_available
            || request.identity_digest != input.identity_digest
            || request.deadline_ms <= now()
            || (input.choice == ToolDecision::ApproveOnce
                && (!request.approve_once_available || request.details_omitted))
        {
            return Err(Error::Permission(
                "Tool request is no longer available for this decision".into(),
            ));
        }
        if input.expected_revision != entry.view.revision {
            return Err(Error::StaleRevision {
                expected: input.expected_revision,
                actual: entry.view.revision,
            });
        }
        if entry.commands.len() >= MAX_COMMANDS {
            return Err(Error::InvalidState(
                "Tool decision queue capacity exhausted".into(),
            ));
        }
        let receipt = ToolDecisionReceipt {
            command_id: input.command_id.clone(),
            request: input,
            state: ToolDecisionState::Queued,
            message: None,
        };
        entry.queue.push_back(receipt.command_id.clone());
        entry.commands.insert(
            receipt.command_id.clone(),
            CommandEntry {
                receipt: receipt.clone(),
            },
        );
        Ok(receipt)
    }

    /// Call inside the trusted workspace executor's scope. This function owns
    /// the actual turn for its entire lifetime; it spawns no thread and imposes
    /// no Send/'static bound on borrowed workspace or native handles.
    pub fn drive(&self, turn: ManagedNativeTurn<'_, '_, '_>) -> Result<()> {
        self.drive_with_cancellation(turn, Arc::new(AtomicBool::new(false)))
    }

    /// The trusted scoped owner sets this one-way flag to request a general stop,
    /// including while no approval is pending. Once observed, cancellation stays
    /// latched even if the caller resets the flag. No command/reply is synthesized.
    /// Draining is bounded between synchronous native/storage calls; a blocked
    /// call must return before its next cancellation check can run.
    pub fn drive_with_cancellation(
        &self,
        turn: ManagedNativeTurn<'_, '_, '_>,
        cancellation: Arc<AtomicBool>,
    ) -> Result<()> {
        let mut turn = turn;
        self.drive_retained(&mut turn, &cancellation)
    }

    /// Borrow the original turn so every return (including persistence errors)
    /// leaves its transport and exact pending observations on the caller's stack.
    pub(crate) fn drive_retained(
        &self,
        turn: &mut ManagedNativeTurn<'_, '_, '_>,
        cancellation: &AtomicBool,
    ) -> Result<()> {
        let mut owned = NativeOwnedTurn {
            turn,
            eligibility: BTreeMap::new(),
            eligibility_revision: 0,
        };
        self.drive_borrowed_with_cancellation(&mut owned, cancellation)
    }

    #[cfg(test)]
    fn drive_owned(&self, turn: impl OwnedTurn) -> Result<()> {
        self.drive_owned_with_cancellation(turn, &AtomicBool::new(false))
    }

    #[cfg(test)]
    fn drive_owned_with_cancellation(
        &self,
        mut turn: impl OwnedTurn,
        cancellation: &AtomicBool,
    ) -> Result<()> {
        self.drive_borrowed_with_cancellation(&mut turn, cancellation)
    }

    fn drive_borrowed_with_cancellation(
        &self,
        turn: &mut impl OwnedTurn,
        cancellation: &AtomicBool,
    ) -> Result<()> {
        let initial = match turn.view() {
            Ok(view) => view,
            Err(error) => {
                let _ = turn.cancel();
                return Err(error);
            }
        };
        let dispatch = initial.dispatch_id;
        if let Err(error) = self.register(initial) {
            let _ = turn.cancel();
            return Err(error);
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            self.drive_loop(dispatch, turn, cancellation)
        }));
        let result = match outcome {
            Ok(result) => result,
            Err(_) => Err(unavailable()),
        };
        if result.is_err() {
            // Existing cancel/tick preserve unknown effects and reservations.
            // Best-effort bounded drain cannot establish process quiescence.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _ = turn.cancel();
                let deadline = Instant::now() + Duration::from_millis(250);
                while Instant::now() < deadline {
                    if turn.tick().is_err() {
                        break;
                    }
                    if turn
                        .view()
                        .is_ok_and(|v| v.phase == ApprovalTurnPhase::Finished)
                    {
                        break;
                    }
                    thread::sleep(TICK);
                }
            }));
        }
        // An uncertain decision may already have an exact durable receipt. The
        // retained turn checks that receipt before its stopping/terminal checks;
        // never reconstruct a handle or replay bytes to resolve this question.
        let uncertain = self.uncertain_commands(dispatch)?;
        for input in uncertain {
            if matches!(
                catch_unwind(AssertUnwindSafe(|| turn.decide(&input))),
                Ok(Ok(()))
            ) {
                self.command_result(dispatch, &input.command_id, &Ok(()))?;
            }
        }
        if let Ok(Ok(view)) = catch_unwind(AssertUnwindSafe(|| turn.view())) {
            let _ = self.publish(dispatch, view);
        }
        if let Ok(Ok(view)) = catch_unwind(AssertUnwindSafe(|| turn.input_view())) {
            let _ = self.publish_inputs(dispatch, view);
        }
        self.finish(dispatch, result.is_err())?;
        // The ordinary wrapper drops the actual owner. A retained caller keeps
        // the same owner and its pending facts; neither path releases a writer.
        result
    }

    fn drive_loop(
        &self,
        dispatch: Uuid,
        turn: &mut impl OwnedTurn,
        cancellation: &AtomicBool,
    ) -> Result<()> {
        let mut first_failure: Option<Instant> = None;
        let mut cancellation_since: Option<Instant> = None;
        loop {
            self.observe_cancellation(dispatch, turn, cancellation, &mut cancellation_since)?;
            if cancellation_since.is_none() {
                if let Some(input) = self.next_command(dispatch)? {
                    // Check again after taking the command. Cancellation can
                    // arrive while another thread holds the short status lock.
                    self.observe_cancellation(
                        dispatch,
                        turn,
                        cancellation,
                        &mut cancellation_since,
                    )?;
                    let result = if cancellation_since.is_some() {
                        Err(Error::Permission("Decision stopped before applying".into()))
                    } else {
                        turn.decide(&input)
                    };
                    self.command_result(dispatch, &input.command_id, &result)?;
                    if matches!(result, Err(Error::Persistence(_))) {
                        first_failure.get_or_insert_with(Instant::now);
                    }
                }
            }
            self.observe_cancellation(dispatch, turn, cancellation, &mut cancellation_since)?;
            if cancellation_since.is_none() {
                if let Some(input) = self.next_input_command(dispatch)? {
                    self.observe_cancellation(
                        dispatch,
                        turn,
                        cancellation,
                        &mut cancellation_since,
                    )?;
                    let result = if cancellation_since.is_some() {
                        Err(Error::Permission(
                            "Input answer stopped before applying".into(),
                        ))
                    } else {
                        turn.answer(&input)
                    };
                    self.input_command_result(dispatch, &input.command_id, &result)?;
                    if matches!(result, Err(Error::Persistence(_))) {
                        first_failure.get_or_insert_with(Instant::now);
                    }
                }
            }
            // A decision can block on storage; do not tick a pending reply if
            // general cancellation arrived during that call.
            self.observe_cancellation(dispatch, turn, cancellation, &mut cancellation_since)?;
            match turn.tick().and_then(|()| turn.view()) {
                Ok(view) => {
                    let terminal = view.phase == ApprovalTurnPhase::Finished;
                    self.publish(dispatch, view)?;
                    self.publish_inputs(dispatch, turn.input_view()?)?;
                    if terminal && (cancellation_since.is_some() || !self.has_commands(dispatch)?) {
                        return Ok(());
                    }
                    first_failure = None;
                }
                Err(_) => {
                    let _ = turn.cancel();
                    self.mark_retry(dispatch)?;
                    let since = first_failure.get_or_insert_with(Instant::now);
                    if since.elapsed() >= RECOVERY_WINDOW {
                        return Err(unavailable());
                    }
                }
            }
            if cancellation_since.is_some_and(|since| since.elapsed() >= RECOVERY_WINDOW) {
                return Err(unavailable());
            }
            thread::sleep(TICK);
        }
    }

    fn observe_cancellation(
        &self,
        dispatch: Uuid,
        turn: &mut impl OwnedTurn,
        cancellation: &AtomicBool,
        since: &mut Option<Instant>,
    ) -> Result<()> {
        if since.is_none() && cancellation.load(Ordering::Acquire) {
            *since = Some(Instant::now());
            {
                let mut state = self.lock()?;
                let entry = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
                entry.cancellation_requested = true;
                entry.view.phase = ApprovalTurnPhase::Stopping;
                if let Some(view) = &mut entry.inputs {
                    view.live = false;
                    view.phase = WorkerInputTurnPhase::Stopping;
                    for row in &mut view.requests {
                        row.answer_available = false;
                    }
                }
                for request in &mut entry.view.requests {
                    request.user_decision_available = false;
                    request.approve_once_available = false;
                }
            }
            // Native cancel fences writes even if its durable acknowledgment
            // fails. Keep pumping the retained turn to observe late receipts.
            let _ = turn.cancel();
        }
        Ok(())
    }

    fn register(&self, view: ApprovalTurnView) -> Result<()> {
        let mut state = self.lock()?;
        if state.turns.contains_key(&view.dispatch_id) {
            return Err(Error::Permission(
                "Dispatch already has an owner or retained result".into(),
            ));
        }
        if state.turns.len() >= MAX_TURNS {
            let index = state
                .order
                .iter()
                .position(|id| state.turns.get(id).is_some_and(|e| !e.view.live))
                .ok_or_else(|| {
                    Error::InvalidState("Live turn registry capacity exhausted".into())
                })?;
            let id = state.order.remove(index).expect("observed entry");
            state.turns.remove(&id);
        }
        state.order.push_back(view.dispatch_id);
        state.turns.insert(
            view.dispatch_id,
            RegisteredTurn {
                view,
                commands: BTreeMap::new(),
                queue: VecDeque::new(),
                cancellation_requested: false,
                inputs: None,
                input_commands: BTreeMap::new(),
                input_queue: VecDeque::new(),
            },
        );
        Ok(())
    }
    fn next_command(&self, dispatch: Uuid) -> Result<Option<ToolDecisionInput>> {
        let mut state = self.lock()?;
        let turn = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        let Some(id) = turn.queue.pop_front() else {
            return Ok(None);
        };
        let command = turn.commands.get_mut(&id).ok_or_else(unavailable)?;
        command.receipt.state = ToolDecisionState::Applying;
        Ok(Some(command.receipt.request.clone()))
    }
    fn command_result(&self, dispatch: Uuid, command: &str, result: &Result<()>) -> Result<()> {
        let mut state = self.lock()?;
        let receipt = &mut state
            .turns
            .get_mut(&dispatch)
            .ok_or_else(unavailable)?
            .commands
            .get_mut(command)
            .ok_or_else(unavailable)?
            .receipt;
        (receipt.state, receipt.message) = match result {
            Ok(()) => (ToolDecisionState::Applied, None),
            Err(Error::Persistence(_)) => (ToolDecisionState::RetryRequired, Some("Decision outcome is uncertain. Retry the same command while its owner remains available; otherwise inspect saved history.".into())),
            Err(_) => (ToolDecisionState::Rejected, Some("Decision was rejected because the request, scope or authority is no longer valid. Refresh the request.".into())),
        };
        Ok(())
    }
    fn publish(&self, dispatch: Uuid, mut view: ApprovalTurnView) -> Result<()> {
        let mut state = self.lock()?;
        let current = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        if view.dispatch_id != dispatch
            || view.project_id != current.view.project_id
            || view.run_id != current.view.run_id
            || view.action_id != current.view.action_id
            || view.revision < current.view.revision
        {
            return Err(unavailable());
        }
        if current.cancellation_requested {
            if view.phase != ApprovalTurnPhase::Finished {
                view.phase = ApprovalTurnPhase::Stopping;
            }
            for request in &mut view.requests {
                request.user_decision_available = false;
                request.approve_once_available = false;
            }
        }
        view.commands.clear();
        current.view = view;
        Ok(())
    }
    fn has_commands(&self, dispatch: Uuid) -> Result<bool> {
        let state = self.lock()?;
        let turn = state.turns.get(&dispatch).ok_or_else(unavailable)?;
        Ok(!turn.queue.is_empty() || !turn.input_queue.is_empty())
    }
    fn uncertain_commands(&self, dispatch: Uuid) -> Result<Vec<ToolDecisionInput>> {
        Ok(self
            .lock()?
            .turns
            .get(&dispatch)
            .ok_or_else(unavailable)?
            .commands
            .values()
            .filter(|c| {
                matches!(
                    c.receipt.state,
                    ToolDecisionState::RetryRequired | ToolDecisionState::Applying
                )
            })
            .map(|c| c.receipt.request.clone())
            .collect())
    }
    fn mark_retry(&self, dispatch: Uuid) -> Result<()> {
        let mut state = self.lock()?;
        let turn = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        if let Some(inputs) = &mut turn.inputs {
            inputs.phase = WorkerInputTurnPhase::RetryRequired;
            inputs.live = false;
            for request in &mut inputs.requests {
                request.answer_available = false;
            }
        }
        let view = &mut turn.view;
        view.phase = ApprovalTurnPhase::RetryRequired;
        view.error = Some("Live observations could not be saved. Execution is stopping and the original owner is retaining recovery state.".into());
        for request in &mut view.requests {
            request.user_decision_available = false;
            request.approve_once_available = false;
        }
        Ok(())
    }
    fn finish(&self, dispatch: Uuid, failed: bool) -> Result<()> {
        let mut state = self.lock()?;
        let turn = state.turns.get_mut(&dispatch).ok_or_else(unavailable)?;
        turn.view.live = false;
        if failed {
            turn.view.phase = ApprovalTurnPhase::RetryRequired;
            turn.view.error = Some(
                "The live owner stopped. Inspect saved recovery evidence before starting new work."
                    .into(),
            );
        }
        for request in &mut turn.view.requests {
            request.user_decision_available = false;
            request.approve_once_available = false;
        }
        for command in turn.commands.values_mut() {
            if matches!(
                command.receipt.state,
                ToolDecisionState::Queued
                    | ToolDecisionState::Applying
                    | ToolDecisionState::RetryRequired
            ) {
                command.receipt.state = ToolDecisionState::ReconciliationRequired;
                command.receipt.message = Some("Owner stopped before acknowledging this exact decision. Inspect saved history; no reply is replayed.".into());
            }
        }
        if let Some(view) = &mut turn.inputs {
            view.live = false;
            view.phase = if failed {
                WorkerInputTurnPhase::RetryRequired
            } else {
                WorkerInputTurnPhase::Finished
            };
            for row in &mut view.requests {
                row.answer_available = false;
            }
        }
        for receipt in turn.input_commands.values_mut() {
            if matches!(
                receipt.state,
                WorkerInputAnswerState::Queued
                    | WorkerInputAnswerState::Applying
                    | WorkerInputAnswerState::RetryRequired
            ) {
                receipt.state = WorkerInputAnswerState::ReconciliationRequired;
                receipt.message = Some(
                    "Original owner stopped; recover exact saved intent without resending.".into(),
                );
            }
        }
        turn.input_queue.clear();
        turn.queue.clear();
        Ok(())
    }
}

trait OwnedTurn {
    fn view(&mut self) -> Result<ApprovalTurnView>;
    fn tick(&mut self) -> Result<()>;
    fn decide(&mut self, input: &ToolDecisionInput) -> Result<()>;
    fn cancel(&mut self) -> Result<()>;
    fn input_view(&mut self) -> Result<Option<WorkerInputTurnView>> {
        Ok(None)
    }
    fn answer(&mut self, _input: &WorkerInputAnswerInput) -> Result<WorkerInputAnswerReceipt> {
        Err(unavailable())
    }
}
struct NativeOwnedTurn<'turn, 'store, 'workspace, 'session> {
    turn: &'turn mut ManagedNativeTurn<'store, 'workspace, 'session>,
    eligibility: BTreeMap<Uuid, (Instant, bool)>,
    eligibility_revision: u64,
}
impl OwnedTurn for NativeOwnedTurn<'_, '_, '_, '_> {
    fn view(&mut self) -> Result<ApprovalTurnView> {
        let record = self.turn.record();
        let phase = if record.terminal.is_some() {
            ApprovalTurnPhase::Finished
        } else if record.stop_requested {
            ApprovalTurnPhase::Stopping
        } else {
            ApprovalTurnPhase::Running
        };
        let mut view = ApprovalTurnView {
            dispatch_id: record.binding.dispatch_id,
            project_id: Uuid::parse_str(&record.project_id).map_err(|_| unavailable())?,
            run_id: record.binding.run_id,
            action_id: record.binding.action_id,
            revision: 0,
            phase,
            requests: vec![],
            commands: vec![],
            error: None,
            live: true,
        };
        if let Some(snapshot) = self.turn.tool_approvals()? {
            fill_requests(&mut view, &snapshot)?;
        }
        if self.eligibility_revision != view.revision {
            self.eligibility.clear();
            self.eligibility_revision = view.revision;
        }
        // These are display hints only. Every decision revalidates current policy.
        // Refresh at most one expensive preflight per pump iteration, oldest
        // hint first, outside all registry locks. Expired hints display false.
        let refresh = view
            .requests
            .iter()
            .filter(|r| r.user_decision_available && !r.details_omitted)
            .filter(|r| {
                self.eligibility
                    .get(&r.approval_id)
                    .is_none_or(|(at, _)| at.elapsed() >= ELIGIBILITY_HINT_AGE)
            })
            .min_by_key(|r| self.eligibility.get(&r.approval_id).map(|(at, _)| *at))
            .map(|r| r.approval_id);
        if let Some(id) = refresh {
            let available = self.turn.approve_once_available(id)?;
            self.eligibility.insert(id, (Instant::now(), available));
        }
        for request in &mut view.requests {
            if request.user_decision_available && !request.details_omitted {
                request.approve_once_available = self
                    .eligibility
                    .get(&request.approval_id)
                    .is_some_and(|(at, available)| {
                        *available && at.elapsed() < ELIGIBILITY_HINT_AGE
                    });
            }
        }
        Ok(view)
    }
    fn tick(&mut self) -> Result<()> {
        self.turn.tick().map(|_| ())
    }
    fn decide(&mut self, input: &ToolDecisionInput) -> Result<()> {
        self.turn
            .decide_tool(
                &Actor::User,
                &input.command_id,
                input.expected_revision,
                input.approval_id,
                &input.identity_digest,
                input.choice,
            )
            .map(|_| ())
    }
    fn cancel(&mut self) -> Result<()> {
        self.turn.cancel().map(|_| ())
    }
    fn input_view(&mut self) -> Result<Option<WorkerInputTurnView>> {
        self.turn.worker_inputs().map(Some)
    }
    fn answer(&mut self, input: &WorkerInputAnswerInput) -> Result<WorkerInputAnswerReceipt> {
        self.turn.answer_worker_input(&Actor::User, input)
    }
}

fn fill_requests(view: &mut ApprovalTurnView, snapshot: &ToolApprovalSnapshot) -> Result<()> {
    if snapshot.attempt.dispatch_id != view.dispatch_id
        || snapshot.attempt.project_id != view.project_id
        || snapshot.attempt.subject.run_id() != view.run_id
        || snapshot.attempt.subject.action_id() != view.action_id
        || snapshot.requests.len() > MAX_REQUESTS
    {
        return Err(unavailable());
    }
    view.revision = snapshot.revision;
    view.requests = snapshot
        .requests
        .iter()
        .map(|(id, request)| {
            if *id != request.id || id.is_nil() || !valid_digest(&request.identity_digest) {
                return Err(unavailable());
            }
            // Allowlist display fields; even a malformed historical payload cannot
            // return a native callback, admission record or response capability.
            let (review, details_omitted) = review_view(&request.review)?;
            Ok(ApprovalRequestView {
                approval_id: *id,
                identity_digest: request.identity_digest.clone(),
                revision: snapshot.revision,
                review,
                details_omitted,
                deadline_ms: request.deadline_ms,
                validity: request.validity,
                decision: request.decision,
                response: request.response,
                native_resolved: request.native_resolved,
                user_decision_available: view.live
                    && view.phase == ApprovalTurnPhase::Running
                    && request.validity == RequestValidity::Pending
                    && request.decision.is_none()
                    && !request.native_resolved
                    && request.deadline_ms > now(),
                approve_once_available: false,
            })
        })
        .collect::<Result<_>>()?;
    Ok(())
}

fn review_view(raw: &Value) -> Result<(Value, bool)> {
    let omitted = || (json!({"detailsOmitted":true}), true);
    if !raw.is_object() || raw["detailsOmitted"] == true {
        return Ok(omitted());
    }
    let mut review = serde_json::Map::new();
    for key in ["kind", "command", "cwd", "reason"] {
        if let Some(value) = raw.get(key).filter(|v| !v.is_null()) {
            let Some(text) = value.as_str() else {
                return Ok(omitted());
            };
            if text.len() > MAX_REVIEW_BYTES {
                return Ok(omitted());
            }
            review.insert(key.into(), redact_value(&Value::String(text.into())));
        }
    }
    let kind = raw["kind"].as_str();
    if !matches!(kind, Some("Command" | "FileChange")) {
        return Ok(omitted());
    }
    if kind == Some("Command")
        && (raw["command"].as_str().is_none() || raw["cwd"].as_str().is_none())
    {
        return Ok(omitted());
    }
    if let Some(value) = raw.get("files").filter(|v| !v.is_null()) {
        let Some(files) = value.as_array() else {
            return Ok(omitted());
        };
        if files.len() > 256 || (kind == Some("FileChange") && files.is_empty()) {
            return Ok(omitted());
        }
        let mut filtered = Vec::with_capacity(files.len());
        for file in files {
            let mut output = serde_json::Map::new();
            for key in ["path", "kind", "diff"] {
                let Some(text) = file.get(key).and_then(Value::as_str) else {
                    return Ok(omitted());
                };
                if text.len() > MAX_REVIEW_BYTES {
                    return Ok(omitted());
                }
                output.insert(key.into(), redact_value(&Value::String(text.into())));
            }
            filtered.push(Value::Object(output));
        }
        review.insert("files".into(), Value::Array(filtered));
    } else if kind == Some("FileChange") {
        return Ok(omitted());
    }
    let review = Value::Object(review);
    if serde_json::to_vec(&review)
        .map_err(|_| unavailable())?
        .len()
        > MAX_REVIEW_BYTES
    {
        return Ok(omitted());
    }
    Ok((review, false))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryCursor {
    after: String,
    upper: String,
    project_id: Option<Uuid>,
    core: Uuid,
    generation: u64,
}

/// Bounded metadata scan; filtered pages may be empty while retaining a cursor.
/// No history record can create an owner or become actionable after restart.
pub fn history(
    store: &Store,
    session: &CoreSession,
    input: &ApprovalHistoryInput,
) -> Result<ApprovalHistoryPage> {
    if input.limit == 0
        || input.limit > 16
        || input.project_id.is_some_and(|id| id.is_nil())
        || input.after.as_ref().is_some_and(|s| s.len() > 2048)
    {
        return Err(Error::InvalidInput("Invalid approval history page".into()));
    }
    check_core(store, session)?;
    let cursor: Option<HistoryCursor> = input
        .after
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| Error::InvalidInput("Invalid approval history cursor".into()))?;
    if cursor.as_ref().is_some_and(|c| {
        c.project_id != input.project_id
            || c.core != session.instance()
            || c.generation != session.generation()
    }) {
        return Err(Error::Permission(
            "Approval history cursor belongs to another scope or core".into(),
        ));
    }
    let page = store
        .projection_keys_page(
            PREFIX,
            cursor.as_ref().map(|c| c.after.as_str()),
            cursor.as_ref().map(|c| c.upper.as_str()),
            input.limit,
        )
        .map_err(|_| unavailable())?;
    let mut turns = Vec::new();
    for key in &page.keys {
        let dispatch = key
            .strip_prefix(PREFIX)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(unavailable)?;
        let projection = store
            .load_projection(key)
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let snapshot: ToolApprovalSnapshot =
            serde_json::from_value(projection.value).map_err(|_| unavailable())?;
        if snapshot.revision != projection.revision || snapshot.attempt.dispatch_id != dispatch {
            return Err(unavailable());
        }
        if input
            .project_id
            .is_some_and(|id| id != snapshot.attempt.project_id)
        {
            continue;
        }
        let mut view = ApprovalTurnView {
            dispatch_id: dispatch,
            project_id: snapshot.attempt.project_id,
            run_id: snapshot.attempt.subject.run_id(),
            action_id: snapshot.attempt.subject.action_id(),
            revision: snapshot.revision,
            phase: ApprovalTurnPhase::Finished,
            requests: vec![],
            commands: vec![],
            error: None,
            live: false,
        };
        // No live owner means only saved request facts are available. A Pending
        // record may await startup interruption; never relabel it as completed.
        if snapshot.requests.values().any(|r| {
            r.validity == RequestValidity::Pending
                && (!r.native_resolved || r.response == ResponseState::Claimed)
        }) {
            view.phase = ApprovalTurnPhase::RetryRequired;
            view.error = Some("Saved request has no live owner. Recovery must reconcile its outcome; decisions are disabled.".into());
        }
        fill_requests(&mut view, &snapshot)?;
        turns.push(view);
    }
    check_core(store, session)?;
    let next_cursor = if page.has_more {
        Some(
            serde_json::to_string(&HistoryCursor {
                after: page.keys.last().ok_or_else(unavailable)?.clone(),
                upper: page.upper_bound.ok_or_else(unavailable)?,
                project_id: input.project_id,
                core: session.instance(),
                generation: session.generation(),
            })
            .map_err(|_| unavailable())?,
        )
    } else {
        None
    };
    Ok(ApprovalHistoryPage { turns, next_cursor })
}
fn check_core(store: &Store, session: &CoreSession) -> Result<()> {
    let execution = ExecutionAuthority::new(store).snapshot()?;
    if execution.core_instance != Some(session.instance())
        || execution.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Approval history belongs to a fenced core".into(),
        ));
    }
    Ok(())
}
fn view_with_commands(entry: &RegisteredTurn) -> ApprovalTurnView {
    let mut view = entry.view.clone();
    view.commands = entry.commands.values().map(|c| c.receipt.clone()).collect();
    view
}
fn validate_input(input: &ToolDecisionInput) -> Result<()> {
    if input.dispatch_id.is_nil()
        || input.approval_id.is_nil()
        || input.expected_revision == 0
        || !valid_digest(&input.identity_digest)
        || input.command_id.is_empty()
        || input.command_id.len() > 128
        || !input
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(Error::InvalidInput("Invalid tool decision identity".into()));
    }
    Ok(())
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn unavailable() -> Error {
    Error::Persistence(
        "Tool approval state is unavailable; inspect recovery before new work".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Barrier,
    };

    fn view() -> ApprovalTurnView {
        ApprovalTurnView {
            dispatch_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            action_id: Uuid::new_v4(),
            revision: 1,
            phase: ApprovalTurnPhase::Running,
            commands: vec![],
            error: None,
            live: true,
            requests: vec![ApprovalRequestView {
                approval_id: Uuid::new_v4(),
                identity_digest: "a".repeat(64),
                revision: 1,
                review: json!({"kind":"Command","command":"fixture"}),
                details_omitted: false,
                deadline_ms: now() + 60_000,
                validity: RequestValidity::Pending,
                decision: None,
                response: ResponseState::None,
                native_resolved: false,
                user_decision_available: true,
                approve_once_available: true,
            }],
        }
    }
    #[test]
    fn persistence_retry_invalidates_input_cache_before_another_answer_can_queue() {
        use crate::worker_input::{
            WorkerInputBinding, WorkerInputContent, WorkerInputPhase, WorkerInputRequestView,
        };
        let registry = ApprovalRegistry::default();
        let original = view();
        let dispatch = original.dispatch_id;
        let row = WorkerInputRequestView {
            input_id: Uuid::new_v4(),
            request_digest: "a".repeat(64),
            identity_digest: "b".repeat(64),
            profile_digest: "c".repeat(64),
            revision: 1,
            binding: WorkerInputBinding {
                core_instance: Uuid::new_v4().to_string(),
                core_generation: 1,
                run_id: original.run_id.to_string(),
                action_id: original.action_id.to_string(),
                dispatch_id: dispatch.to_string(),
                authority_digest: "d".repeat(64),
            },
            native_identity: Some(worker_input::WorkerInputNativeIdentity {
                request_id: worker_input::WorkerInputNativeId {
                    kind: "text".into(),
                    value: "original-request".into(),
                },
                native_session_id: "thread".into(),
                native_turn_id: "turn".into(),
                item_id: "item".into(),
            }),
            questions: Some(vec![codeswitch_providers::session::InputQuestion {
                id: "direction".into(),
                header: "Direction".into(),
                question: "Which direction?".into(),
                is_other: true,
                is_secret: false,
                options: None,
            }]),
            content: WorkerInputContent::FullSafe,
            deadline_ms: now() + 60_000,
            phase: WorkerInputPhase::AwaitingUser,
            answer_available: true,
            native_resolved: false,
            answer_command_id: None,
            answer_digest: None,
        };
        let input = WorkerInputAnswerInput {
            command_id: "retry-must-not-queue".into(),
            dispatch_id: dispatch,
            input_id: row.input_id,
            expected_revision: 1,
            request_digest: row.request_digest.clone(),
            answers: BTreeMap::from([("direction".into(), vec!["Inspect".into()])]),
        };
        let inputs = WorkerInputTurnView {
            dispatch_id: dispatch,
            project_id: original.project_id,
            run_id: original.run_id,
            action_id: original.action_id,
            revision: 1,
            phase: WorkerInputTurnPhase::Running,
            requests: vec![row],
            commands: vec![],
            live: true,
        };
        registry.register(original).unwrap();
        registry.publish_inputs(dispatch, Some(inputs)).unwrap();
        assert!(registry.worker_inputs().unwrap()[0].requests[0].answer_available);
        registry.mark_retry(dispatch).unwrap();
        let view = registry.worker_inputs().unwrap().remove(0);
        assert_eq!(view.phase, WorkerInputTurnPhase::RetryRequired);
        assert!(!view.live);
        assert!(!view.requests[0].answer_available);
        // Empty encrypted history provides no receipt; only the original cache
        // refusal is exercised. This fixture grants no native response authority.
        let directory = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(directory.path().join("retry-cache.db"), &[56; 32]).unwrap(),
        );
        let session = ExecutionAuthority::new(&service.store)
            .begin_core("retry-cache-core", 0)
            .unwrap()
            .session;
        assert!(registry
            .answer_worker_input(&service, &session, input)
            .is_err());
        let state = registry.lock().unwrap();
        let turn = &state.turns[&dispatch];
        assert!(turn.input_queue.is_empty());
        assert!(turn.input_commands.is_empty());
    }
    fn input(view: &ApprovalTurnView) -> ToolDecisionInput {
        ToolDecisionInput {
            dispatch_id: view.dispatch_id,
            approval_id: view.requests[0].approval_id,
            expected_revision: view.revision,
            identity_digest: view.requests[0].identity_digest.clone(),
            command_id: Uuid::new_v4().to_string(),
            choice: ToolDecision::Deny,
        }
    }
    type Decide = dyn FnMut(&ToolDecisionInput) -> Result<()> + Send;
    struct FakeTurn {
        view: ApprovalTurnView,
        tick: Box<dyn FnMut() + Send>,
        decide: Box<Decide>,
        finished: Arc<AtomicBool>,
        cancels: Arc<AtomicUsize>,
    }
    impl OwnedTurn for FakeTurn {
        fn view(&mut self) -> Result<ApprovalTurnView> {
            let mut view = self.view.clone();
            if self.finished.load(Ordering::Acquire) {
                view.phase = ApprovalTurnPhase::Finished;
            }
            Ok(view)
        }
        fn tick(&mut self) -> Result<()> {
            (self.tick)();
            Ok(())
        }
        fn decide(&mut self, input: &ToolDecisionInput) -> Result<()> {
            (self.decide)(input)
        }
        fn cancel(&mut self) -> Result<()> {
            self.cancels.fetch_add(1, Ordering::AcqRel);
            self.finished.store(true, Ordering::Release);
            Ok(())
        }
    }
    #[test]
    fn blocked_owner_keeps_status_responsive_and_navigation_does_not_own_it() {
        let registry = Arc::new(ApprovalRegistry::default());
        let initial = view();
        let request = input(&initial);
        let gate = Arc::new(Barrier::new(2));
        let entered = Arc::new(Barrier::new(2));
        let finished = Arc::new(AtomicBool::new(false));
        let cancels = Arc::new(AtomicUsize::new(0));
        let decisions = Arc::new(AtomicUsize::new(0));
        let owner = {
            let registry = registry.clone();
            let (entered, gate) = (entered.clone(), gate.clone());
            let (finished, cancels, decisions) =
                (finished.clone(), cancels.clone(), decisions.clone());
            thread::spawn(move || {
                let completed = finished.clone();
                let mut first = true;
                registry.drive_owned(FakeTurn {
                    view: initial,
                    finished,
                    cancels,
                    tick: Box::new(move || {
                        if first {
                            first = false;
                            entered.wait();
                            gate.wait();
                        }
                    }),
                    decide: Box::new(move |_| {
                        decisions.fetch_add(1, Ordering::AcqRel);
                        completed.store(true, Ordering::Release);
                        Ok(())
                    }),
                })
            })
        };
        entered.wait();
        let start = Instant::now();
        let navigation_view = registry.views().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(navigation_view);
        assert_eq!(
            registry.decide(request.clone()).unwrap().state,
            ToolDecisionState::Queued
        );
        assert_eq!(
            registry.decide(request.clone()).unwrap().state,
            ToolDecisionState::Queued
        );
        let mut conflicting = request.clone();
        conflicting.choice = ToolDecision::Stop;
        assert!(registry.decide(conflicting).is_err());
        gate.wait();
        owner.join().unwrap().unwrap();
        assert_eq!(decisions.load(Ordering::Acquire), 1);
        assert_eq!(cancels.load(Ordering::Acquire), 0);
        let final_view = &registry.views().unwrap()[0];
        assert!(!final_view.live && !final_view.requests[0].user_decision_available);
        assert_eq!(final_view.commands[0].request, request);
        assert_eq!(
            registry.decide(request).unwrap().state,
            ToolDecisionState::Applied
        );
    }

    #[test]
    fn exact_retry_retains_revision_identity_and_choice_after_uncertain_ack() {
        let registry = ApprovalRegistry::default();
        let initial = view();
        registry.register(initial.clone()).unwrap();
        let request = input(&initial);
        registry.decide(request.clone()).unwrap();
        let first = registry.next_command(initial.dispatch_id).unwrap().unwrap();
        registry
            .command_result(
                initial.dispatch_id,
                &first.command_id,
                &Err(Error::Persistence("secret internal failure".into())),
            )
            .unwrap();
        let restored = registry.views().unwrap()[0].commands[0].clone();
        assert_eq!(restored.request, request);
        assert!(!restored.message.unwrap().contains("secret"));
        assert_eq!(
            registry.decide(restored.request).unwrap().state,
            ToolDecisionState::Queued
        );
        assert_eq!(
            registry.next_command(initial.dispatch_id).unwrap().unwrap(),
            first
        );
        registry.finish(initial.dispatch_id, true).unwrap();
        let receipt = registry.decide(first).unwrap();
        assert_eq!(receipt.state, ToolDecisionState::ReconciliationRequired);
        assert!(!registry.has_commands(initial.dispatch_id).unwrap());
    }

    #[test]
    fn owner_panic_cancels_retains_history_and_disables_all_decisions() {
        let registry = ApprovalRegistry::default();
        let initial = view();
        let request = input(&initial);
        let cancels = Arc::new(AtomicUsize::new(0));
        let result = registry.drive_owned(FakeTurn {
            view: initial,
            finished: Arc::new(AtomicBool::new(false)),
            cancels: cancels.clone(),
            tick: Box::new(|| panic!("fixture private panic detail")),
            decide: Box::new(|_| Ok(())),
        });
        assert!(result.is_err());
        assert!(cancels.load(Ordering::Acquire) > 0);
        let view = &registry.views().unwrap()[0];
        assert!(!view.live && !view.requests[0].user_decision_available);
        assert_eq!(view.phase, ApprovalTurnPhase::RetryRequired);
        assert!(!view.error.as_ref().unwrap().contains("private"));
        assert!(registry.decide(request).is_err());
    }

    #[test]
    fn unknown_actor_fields_missing_ceilings_and_stale_or_foreign_choices_fail() {
        let registry = ApprovalRegistry::default();
        let mut initial = view();
        initial.requests[0].approve_once_available = false;
        registry.register(initial.clone()).unwrap();
        let request = input(&initial);
        let mut raw = serde_json::to_value(&request).unwrap();
        raw["actor"] = json!("user");
        assert!(serde_json::from_value::<ToolDecisionInput>(raw).is_err());
        let mut approve = request.clone();
        approve.choice = ToolDecision::ApproveOnce;
        assert!(registry.decide(approve).is_err());
        let mut stale = request.clone();
        stale.expected_revision += 1;
        assert!(matches!(
            registry.decide(stale),
            Err(Error::StaleRevision { .. })
        ));
        let mut foreign = request.clone();
        foreign.identity_digest = "b".repeat(64);
        assert!(registry.decide(foreign).is_err());
        assert_eq!(
            registry.decide(request).unwrap().state,
            ToolDecisionState::Queued
        );
    }

    #[test]
    fn historical_review_is_recursively_allowlisted_and_malformed_details_are_omitted() {
        let raw = json!({"kind":"FileChange","nativeToken":"private", "files":[{
            "path":"src/a.rs","kind":"update","diff":"+fixture", "claim":{"nativeToken":"private"}
        }]});
        let (view, omitted) = review_view(&raw).unwrap();
        assert!(!omitted);
        assert_eq!(
            view,
            json!({"kind":"FileChange","files":[{"path":"src/a.rs","kind":"update","diff":"+fixture"}]})
        );
        for raw in [
            json!({"kind":"Command","command":{"secret":"private"},"cwd":"/tmp"}),
            json!({"kind":"Command","command":"echo fixture"}),
            json!({"kind":"FileChange","files":[{"path":"a","kind":"update","diff":{"nativeToken":"private"}}]}),
            json!({"kind":"FileChange","files":[]}),
            json!({"kind":"FileChange","files":[{"path":"a","kind":"update"}]}),
        ] {
            let (view, omitted) = review_view(&raw).unwrap();
            assert!(omitted);
            assert_eq!(view, json!({"detailsOmitted":true}));
        }
    }

    #[test]
    fn terminal_uncertain_decision_requires_its_exact_receipt_or_reconciliation() {
        for committed in [true, false] {
            let registry = Arc::new(ApprovalRegistry::default());
            let initial = view();
            let request = input(&initial);
            let finished = Arc::new(AtomicBool::new(false));
            let attempts = Arc::new(AtomicUsize::new(0));
            let caller = registry.clone();
            let queued = request.clone();
            let expected = request.clone();
            let done = finished.clone();
            let observed = attempts.clone();
            let mut first_tick = true;
            registry
                .drive_owned(FakeTurn {
                    view: initial,
                    finished,
                    cancels: Arc::new(AtomicUsize::new(0)),
                    tick: Box::new(move || {
                        if first_tick {
                            first_tick = false;
                            caller.decide(queued.clone()).unwrap();
                        }
                    }),
                    decide: Box::new(move |input| {
                        assert_eq!(*input, expected);
                        let attempt = observed.fetch_add(1, Ordering::AcqRel);
                        done.store(true, Ordering::Release);
                        if attempt == 0 {
                            return Err(Error::Persistence(
                                "uncertain decision acknowledgment".into(),
                            ));
                        }
                        if committed {
                            Ok(())
                        } else {
                            Err(Error::Permission(
                                "No original receipt; stopped turn cannot decide".into(),
                            ))
                        }
                    }),
                })
                .unwrap();
            assert_eq!(attempts.load(Ordering::Acquire), 2);
            let view = registry.views().unwrap().remove(0);
            assert!(!view.live);
            assert_eq!(view.commands[0].request, request);
            assert_eq!(
                view.commands[0].state,
                if committed {
                    ToolDecisionState::Applied
                } else {
                    ToolDecisionState::ReconciliationRequired
                }
            );
            assert_eq!(
                registry.decide(request).unwrap().state,
                view.commands[0].state
            );
        }
    }

    #[test]
    fn general_cancellation_without_a_request_precedes_the_first_tick() {
        let registry = ApprovalRegistry::default();
        let mut initial = view();
        initial.requests.clear();
        let cancels = Arc::new(AtomicUsize::new(0));
        let ticks = Arc::new(AtomicUsize::new(0));
        let observed_cancels = cancels.clone();
        let observed_ticks = ticks.clone();
        registry
            .drive_owned_with_cancellation(
                FakeTurn {
                    view: initial,
                    finished: Arc::new(AtomicBool::new(false)),
                    cancels: cancels.clone(),
                    tick: Box::new(move || {
                        assert_eq!(observed_cancels.load(Ordering::Acquire), 1);
                        observed_ticks.fetch_add(1, Ordering::AcqRel);
                    }),
                    decide: Box::new(|_| panic!("Cancellation cannot invent a tool decision")),
                },
                &AtomicBool::new(true),
            )
            .unwrap();
        assert_eq!(cancels.load(Ordering::Acquire), 1);
        assert_eq!(ticks.load(Ordering::Acquire), 1);
        let final_view = registry.views().unwrap().remove(0);
        assert_eq!(final_view.phase, ApprovalTurnPhase::Finished);
        assert!(!final_view.live);
        assert!(final_view.requests.is_empty() && final_view.commands.is_empty());
    }

    #[test]
    fn cancellation_during_blocked_tick_keeps_status_responsive_and_skips_queued_decisions() {
        let registry = Arc::new(ApprovalRegistry::default());
        let initial = view();
        let request = input(&initial);
        let cancellation = Arc::new(AtomicBool::new(false));
        let cancels = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let owner = {
            let registry = registry.clone();
            let cancellation = cancellation.clone();
            let cancels = cancels.clone();
            let entered = entered.clone();
            let release = release.clone();
            thread::spawn(move || {
                let mut first = true;
                registry.drive_owned_with_cancellation(
                    FakeTurn {
                        view: initial,
                        finished: Arc::new(AtomicBool::new(false)),
                        cancels,
                        tick: Box::new(move || {
                            if first {
                                first = false;
                                entered.wait();
                                release.wait();
                            }
                        }),
                        decide: Box::new(|_| panic!("A queued decision must not start after stop")),
                    },
                    &cancellation,
                )
            })
        };
        entered.wait();
        registry.decide(request.clone()).unwrap();
        cancellation.store(true, Ordering::Release);
        let at = Instant::now();
        let navigation_view = registry.views().unwrap();
        assert!(at.elapsed() < Duration::from_secs(1));
        assert!(navigation_view[0].live);
        drop(navigation_view);
        release.wait();
        owner.join().unwrap().unwrap();
        assert_eq!(cancels.load(Ordering::Acquire), 1);
        let final_view = registry.views().unwrap().remove(0);
        assert!(!final_view.live && !final_view.requests[0].user_decision_available);
        assert_eq!(final_view.commands[0].request, request);
        assert_eq!(
            final_view.commands[0].state,
            ToolDecisionState::ReconciliationRequired
        );
    }

    #[test]
    fn general_cancellation_retains_late_exact_decision_receipts_without_replay() {
        for committed in [true, false] {
            let registry = Arc::new(ApprovalRegistry::default());
            let initial = view();
            let request = input(&initial);
            let cancellation = Arc::new(AtomicBool::new(false));
            let finished = Arc::new(AtomicBool::new(false));
            let cancels = Arc::new(AtomicUsize::new(0));
            let attempts = Arc::new(AtomicUsize::new(0));
            let caller = registry.clone();
            let queued = request.clone();
            let expected = request.clone();
            let stopping = cancellation.clone();
            let stopped = finished.clone();
            let observed = attempts.clone();
            let mut first_tick = true;
            registry
                .drive_owned_with_cancellation(
                    FakeTurn {
                        view: initial,
                        finished,
                        cancels: cancels.clone(),
                        tick: Box::new(move || {
                            if first_tick {
                                first_tick = false;
                                caller.decide(queued.clone()).unwrap();
                            } else {
                                // An exact uncertain retry remains inspectable,
                                // but cancellation cannot requeue it for work.
                                assert_eq!(
                                    caller.decide(queued.clone()).unwrap().state,
                                    ToolDecisionState::RetryRequired
                                );
                                assert!(!caller.has_commands(queued.dispatch_id).unwrap());
                                let stopping = caller.views().unwrap().remove(0);
                                assert_eq!(stopping.phase, ApprovalTurnPhase::Stopping);
                                assert!(!stopping.requests[0].user_decision_available);
                            }
                        }),
                        decide: Box::new(move |input| {
                            assert_eq!(*input, expected);
                            let attempt = observed.fetch_add(1, Ordering::AcqRel);
                            if attempt == 0 {
                                stopping.store(true, Ordering::Release);
                                return Err(Error::Persistence("uncertain acknowledgment".into()));
                            }
                            assert!(stopped.load(Ordering::Acquire));
                            if committed {
                                Ok(())
                            } else {
                                Err(Error::Permission("No exact committed receipt".into()))
                            }
                        }),
                    },
                    &cancellation,
                )
                .unwrap();
            assert_eq!(cancels.load(Ordering::Acquire), 1);
            assert_eq!(attempts.load(Ordering::Acquire), 2);
            let final_view = registry.views().unwrap().remove(0);
            assert!(!final_view.live);
            assert_eq!(final_view.commands[0].request, request);
            assert_eq!(
                final_view.commands[0].state,
                if committed {
                    ToolDecisionState::Applied
                } else {
                    ToolDecisionState::ReconciliationRequired
                }
            );
        }
    }

    #[test]
    fn cancellation_latches_and_bounds_drain_when_no_terminal_arrives() {
        let registry = ApprovalRegistry::default();
        let mut initial = view();
        initial.requests.clear();
        let cancellation = Arc::new(AtomicBool::new(true));
        let reset_flag = cancellation.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let stay_unfinished = finished.clone();
        let cancels = Arc::new(AtomicUsize::new(0));
        let at = Instant::now();
        let result = registry.drive_owned_with_cancellation(
            FakeTurn {
                view: initial,
                finished,
                cancels: cancels.clone(),
                tick: Box::new(move || {
                    // Neither a reset control nor successful reads can extend
                    // draining indefinitely or restore actionability.
                    reset_flag.store(false, Ordering::Release);
                    stay_unfinished.store(false, Ordering::Release);
                }),
                decide: Box::new(|_| panic!("No decision exists")),
            },
            &cancellation,
        );
        assert!(result.is_err());
        assert!(at.elapsed() >= RECOVERY_WINDOW);
        assert!(at.elapsed() < Duration::from_secs(10));
        assert!(cancels.load(Ordering::Acquire) >= 1);
        let final_view = registry.views().unwrap().remove(0);
        assert!(!final_view.live);
        assert_eq!(final_view.phase, ApprovalTurnPhase::RetryRequired);
        assert!(final_view.requests.is_empty() && final_view.commands.is_empty());
    }
    struct RetentionTurn {
        view: ApprovalTurnView,
        drops: Arc<AtomicUsize>,
        cancels: Arc<AtomicUsize>,
        fail_view: bool,
        panic_tick: bool,
    }
    impl Drop for RetentionTurn {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::AcqRel);
        }
    }
    impl OwnedTurn for RetentionTurn {
        fn view(&mut self) -> Result<ApprovalTurnView> {
            if self.fail_view {
                return Err(unavailable());
            }
            let mut view = self.view.clone();
            view.phase = if self.panic_tick {
                ApprovalTurnPhase::Running
            } else {
                ApprovalTurnPhase::Finished
            };
            view.requests.clear();
            Ok(view)
        }
        fn tick(&mut self) -> Result<()> {
            assert!(!self.panic_tick, "synthetic tick failure");
            Ok(())
        }
        fn decide(&mut self, _: &ToolDecisionInput) -> Result<()> {
            panic!("retention cannot decide")
        }
        fn cancel(&mut self) -> Result<()> {
            self.cancels.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    }
    fn original_borrowed_turn_survives(fail_view: bool, panic_tick: bool) {
        let drops = Arc::new(AtomicUsize::new(0));
        let cancels = Arc::new(AtomicUsize::new(0));
        let mut turn = RetentionTurn {
            view: view(),
            drops: drops.clone(),
            cancels: cancels.clone(),
            fail_view,
            panic_tick,
        };
        let registry = ApprovalRegistry::default();
        let result = registry.drive_borrowed_with_cancellation(&mut turn, &AtomicBool::new(false));
        assert_eq!(result.is_err(), fail_view || panic_tick);
        assert_eq!(drops.load(Ordering::Acquire), 0);
        if fail_view || panic_tick {
            assert!(cancels.load(Ordering::Acquire) > 0);
        }
        drop(turn);
        assert_eq!(drops.load(Ordering::Acquire), 1);
    }
    #[test]
    fn borrowed_terminal_turn_is_handed_back_without_drop() {
        original_borrowed_turn_survives(false, false);
    }
    #[test]
    fn borrowed_initial_error_keeps_original_owner_until_caller_drop() {
        original_borrowed_turn_survives(true, false);
    }
    #[test]
    fn borrowed_tick_panic_keeps_original_owner_until_caller_drop() {
        original_borrowed_turn_survives(false, true);
    }
}
