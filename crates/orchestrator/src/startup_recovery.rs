//! Bounded worker-only startup bookkeeping. No transport, workspace handle,
//! approval callback or execution permit can be created by this service.
use crate::{
    admission::AdmissionSubject,
    context_delivery::{
        ContextDeliveryRecord, ContextDeliveryService, ReconcileNativeContextCommand,
    },
    execution::{
        CoreSession, ExecutionActionState, ExecutionAuthority, ExecutionSnapshot, LeaseState,
        KEY as EXECUTION_KEY,
    },
    service::CoordinatorService,
    tool_approvals::{
        recover_fenced_requests, RequestValidity, ResponseState, ToolApprovalSnapshot,
    },
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent, ProjectionGuard, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const KEY: &str = "worker.startup.recovery.v1";
const APPROVAL_PREFIX: &str = "native.tool.requests.v1:";
const CONTEXT_PREFIX: &str = "context.startup.v1:";
const MAX_ISSUES: usize = 32;
const PAGE: u32 = 128;

/// Trusted owner command. Never deserialize this from renderer/model input.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryStepCommand {
    pub command_id: String,
    pub expected_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryPhase {
    InterruptingApprovals,
    RecoveringContext,
    RecoveringWorkerHistory,
    Complete,
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryCurrent {
    pub run_id: Option<Uuid>,
    pub action_id: Option<Uuid>,
    pub dispatch_id: Option<Uuid>,
    pub scanned_observations: u64,
    pub total_observations: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryIssueCode {
    InvalidRecord,
    MissingExecution,
    MissingContext,
    MissingJournal,
    InvalidEvidence,
    IneligibleHistory,
    InvalidWorkerHistory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryIssue {
    pub code: RecoveryIssueCode,
    pub run_id: Option<Uuid>,
    pub action_id: Option<Uuid>,
    pub dispatch_id: Option<Uuid>,
}

/// Metadata only. Even a complete pass grants no execution or writer release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRecoveryView {
    pub revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub phase: RecoveryPhase,
    pub inspected_records: u64,
    pub interrupted_approvals: u64,
    pub reconciled_deliveries: u64,
    #[serde(default)]
    pub reconciled_worker_histories: u64,
    pub unresolved_records: u64,
    pub current: Option<RecoveryCurrent>,
    pub issues: Vec<RecoveryIssue>,
    pub issues_truncated: bool,
    pub execution_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PendingWork {
    key: String,
    revision: u64,
    command_id: String,
    target: RecoveryCurrent,
    interruption_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredRecovery {
    view: StartupRecoveryView,
    after: Option<String>,
    upper_bound: Option<String>,
    pending: Option<PendingWork>,
    command_id: String,
    command_digest: String,
    #[serde(default)]
    last_worker_history: Option<WorkerHistoryAudit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkerHistoryAudit {
    key: String,
    state: crate::worker_history::WorkerHistoryState,
    sources: Vec<crate::worker_history::WorkerHistorySource>,
}

pub struct StartupRecoveryService<'a> {
    store: &'a Store,
}

impl CoordinatorService {
    pub fn startup_recovery_status(&self, session: &CoreSession) -> Result<StartupRecoveryView> {
        StartupRecoveryService::new(&self.store).status(session)
    }

    pub fn advance_startup_recovery(
        &self,
        session: &CoreSession,
        command: &RecoveryStepCommand,
    ) -> Result<StartupRecoveryView> {
        StartupRecoveryService::new(&self.store).step(session, command)
    }
}

impl<'a> StartupRecoveryService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn status(&self, session: &CoreSession) -> Result<StartupRecoveryView> {
        self.execution(session)?;
        let stored = self.load()?;
        let view = self.for_core(session, stored).view;
        self.execution(session)?;
        Ok(view)
    }

    /// One durable saga transition: stage a source, apply one retained exact
    /// operation/page, or change scan phase. No unbounded per-action loop.
    /// A competing owner's newer revision is returned as a read-only refresh.
    pub fn step(
        &self,
        session: &CoreSession,
        command: &RecoveryStepCommand,
    ) -> Result<StartupRecoveryView> {
        if command.command_id.is_empty()
            || command.command_id.len() > 128
            || command.command_id.contains('\0')
        {
            return Err(Error::InvalidInput(
                "Invalid recovery command identity".into(),
            ));
        }
        let execution = self.execution(session)?;
        let command_digest = digest(&(session.instance(), session.generation(), command))?;
        if let Some(view) = self.receipt(session, command, &command_digest)? {
            return Ok(view);
        }
        let stored = self.load()?;
        let revision = stored.as_ref().map_or(0, |s| s.view.revision);
        if command.expected_revision < revision {
            return self.status(session);
        }
        if command.expected_revision != revision {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: revision,
            });
        }
        let new_core = stored.as_ref().is_some_and(|s| {
            s.view.core_instance != session.instance()
                || s.view.core_generation != session.generation()
        });
        let mut next = self.for_core(session, stored);
        next.last_worker_history = None;
        if matches!(
            next.view.phase,
            RecoveryPhase::Complete | RecoveryPhase::NeedsAttention
        ) {
            return Ok(next.view);
        }
        let mut guards = Vec::new();
        if !new_core {
            if let Some(pending) = next.pending.clone() {
                self.apply_pending(session, &mut next, &pending, &mut guards)?;
            } else {
                self.stage_next(session, &execution, &mut next, &mut guards)?;
            }
        }
        // Fresh-core adoption resets metadata enumeration, never the native
        // receipt cursor. This also discovers records inserted behind an older
        // scan cursor. A child commit acknowledged before owner loss stays in
        // its original exact receipt and will be validated on the new scan.
        let current = self.execution(session)?;
        guards.push(ProjectionGuard {
            key: EXECUTION_KEY.into(),
            expected_revision: current.revision,
        });
        next.view.revision = revision
            .checked_add(1)
            .ok_or_else(|| invalid("Recovery revision exhausted"))?;
        next.command_id = command.command_id.clone();
        next.command_digest = command_digest.clone();
        let result = self.store.commit_with_inventory(
            KEY,
            revision,
            &command.command_id,
            &serde_json::to_value(&next).map_err(persist)?,
            &[NewEvent::new(
                "application:startup-recovery",
                "workerStartupRecoveryAdvanced",
                serde_json::json!({
                    "coreInstance":session.instance(), "coreGeneration":session.generation(),
                    "revision":next.view.revision,"phase":next.view.phase,"executionAvailable":false,
                    "workerHistory": next.last_worker_history
                }),
            )],
            &[],
            &guards,
            &CommitInventory {
                primary: recovery_attribution(),
                companions: Default::default(),
                command: recovery_attribution(),
                events: vec![recovery_attribution()],
            },
        );
        match result {
            Ok(_) => {
                self.execution(session)?;
                Ok(next.view)
            }
            Err(error) => {
                if let Some(view) = self.receipt(session, command, &command_digest)? {
                    return Ok(view);
                }
                match error {
                    codeswitch_storage::Error::RevisionConflict { .. }
                    | codeswitch_storage::Error::GuardConflict { .. } => self.status(session),
                    other => Err(persist(other)),
                }
            }
        }
    }

    fn stage_next(
        &self,
        session: &CoreSession,
        execution: &ExecutionSnapshot,
        next: &mut StoredRecovery,
        guards: &mut Vec<ProjectionGuard>,
    ) -> Result<()> {
        let prefix = match next.view.phase {
            RecoveryPhase::InterruptingApprovals => APPROVAL_PREFIX,
            RecoveryPhase::RecoveringContext => CONTEXT_PREFIX,
            RecoveryPhase::RecoveringWorkerHistory => crate::worker_history::PREFIX,
            _ => return Ok(()),
        };
        let page = self
            .store
            .projection_keys_page(
                prefix,
                next.after.as_deref(),
                next.upper_bound.as_deref(),
                1,
            )
            .map_err(persist)?;
        next.upper_bound = page.upper_bound;
        let Some(key) = page.keys.first() else {
            next.after = None;
            next.upper_bound = None;
            next.view.current = None;
            next.view.phase = match next.view.phase {
                RecoveryPhase::InterruptingApprovals => RecoveryPhase::RecoveringContext,
                RecoveryPhase::RecoveringContext => RecoveryPhase::RecoveringWorkerHistory,
                _ if next.view.unresolved_records > 0 => RecoveryPhase::NeedsAttention,
                _ => RecoveryPhase::Complete,
            };
            return Ok(());
        };
        if next.view.phase == RecoveryPhase::RecoveringWorkerHistory
            && !crate::worker_history::is_source_key(key)
        {
            // Never place the recovery checkpoint itself in its companion
            // guards. Unrelated indexes consume one bounded scan step only.
            next.after = Some(key.clone());
            return Ok(());
        }
        let Some(projection) = self.store.load_projection(key).map_err(persist)? else {
            return Err(persist("Enumerated recovery record disappeared"));
        };
        guards.push(ProjectionGuard {
            key: key.clone(),
            expected_revision: projection.revision,
        });
        let empty = RecoveryCurrent {
            run_id: None,
            action_id: None,
            dispatch_id: None,
            scanned_observations: 0,
            total_observations: 0,
        };
        if next.view.phase == RecoveryPhase::RecoveringWorkerHistory {
            let Some(observed) = crate::worker_history::read_source(self.store, session, key)?
            else {
                // The bounded namespace scan also encounters command indexes
                // and this coordinator's checkpoint. These are not attempts.
                next.after = Some(key.clone());
                return Ok(());
            };
            for guard in observed.guards {
                if let Some(existing) = guards.iter().find(|existing| existing.key == guard.key) {
                    if existing.expected_revision != guard.expected_revision {
                        return Err(Error::StaleRevision {
                            expected: existing.expected_revision,
                            actual: guard.expected_revision,
                        });
                    }
                } else {
                    guards.push(guard);
                }
            }
            let item = observed.item;
            next.last_worker_history = Some(WorkerHistoryAudit {
                key: key.clone(),
                state: item.state,
                sources: item.sources,
            });
            next.view.reconciled_worker_histories = add(next.view.reconciled_worker_histories, 1)?;
            let target = RecoveryCurrent {
                run_id: item.run_id,
                action_id: item.action_id,
                dispatch_id: item.dispatch_id,
                ..empty
            };
            if item.state == crate::worker_history::WorkerHistoryState::InvalidEvidence {
                return finish_issue(next, key, &target, RecoveryIssueCode::InvalidWorkerHistory);
            }
            if (item.source_core_instance != Some(session.instance())
                || item.source_core_generation != Some(session.generation()))
                && (item.issue.is_some()
                    || item.state
                        == crate::worker_history::WorkerHistoryState::ReconciliationRequired)
            {
                return finish_issue(next, key, &target, RecoveryIssueCode::IneligibleHistory);
            }
            return finish_source(next, key);
        }
        let mut interruption_count = 0;
        let target = if next.view.phase == RecoveryPhase::InterruptingApprovals {
            let snapshot: ToolApprovalSnapshot = match serde_json::from_value(projection.value) {
                Ok(value) => value,
                Err(_) => return finish_issue(next, key, &empty, RecoveryIssueCode::InvalidRecord),
            };
            let target = RecoveryCurrent {
                run_id: Some(snapshot.attempt.subject.run_id()),
                action_id: Some(snapshot.attempt.subject.action_id()),
                dispatch_id: Some(snapshot.attempt.dispatch_id),
                ..empty
            };
            if snapshot.revision != projection.revision
                || key != &format!("{APPROVAL_PREFIX}{}", snapshot.attempt.dispatch_id)
                || snapshot.requests.len() > 64
                || snapshot
                    .requests
                    .iter()
                    .any(|(id, request)| id != &request.id)
            {
                return finish_issue(next, key, &target, RecoveryIssueCode::InvalidRecord);
            }
            if !matches!(snapshot.attempt.subject, AdmissionSubject::Worker { .. })
                || snapshot.attempt.core_generation >= session.generation()
            {
                return finish_source(next, key);
            }
            if !execution
                .runs
                .contains_key(&snapshot.attempt.subject.run_id())
            {
                return finish_issue(next, key, &target, RecoveryIssueCode::MissingExecution);
            }
            interruption_count = snapshot
                .requests
                .values()
                .filter(|request| {
                    (request.validity == RequestValidity::Pending && !request.native_resolved)
                        || request.response == ResponseState::Claimed
                })
                .count() as u64;
            target
        } else {
            let Some((run, action)) = parse_context_key(key) else {
                return finish_issue(next, key, &empty, RecoveryIssueCode::InvalidRecord);
            };
            let target = RecoveryCurrent {
                run_id: Some(run),
                action_id: Some(action),
                ..empty
            };
            let Some(run_record) = execution.runs.get(&run) else {
                return finish_issue(next, key, &target, RecoveryIssueCode::MissingExecution);
            };
            if run_record.lease.admitted_core_generation >= session.generation() {
                return finish_source(next, key);
            }
            let Some(action_record) = run_record.actions.get(&action) else {
                return finish_issue(next, key, &target, RecoveryIssueCode::MissingExecution);
            };
            if run_record.lease.state != LeaseState::ReconciliationRequired
                || action_record.state != ExecutionActionState::Unknown
                || action_record.dispatch_id.is_none()
            {
                return finish_source(next, key);
            }
            let raw: ContextDeliveryRecord =
                match serde_json::from_value(projection.value["record"].clone()) {
                    Ok(record) => record,
                    Err(_) => {
                        return finish_issue(next, key, &target, RecoveryIssueCode::InvalidRecord)
                    }
                };
            if raw.revision != projection.revision
                || raw.binding.run_id != run
                || raw.binding.action_id != action
                || raw.package.manifest.delivery_status != "notDelivered"
                || raw.evidence.len() > 64
            {
                return finish_issue(next, key, &target, RecoveryIssueCode::InvalidRecord);
            }
            let native_key = format!("native.dispatch.v1.{run}.{action}");
            let Some(native) = self.store.load_projection(&native_key).map_err(persist)? else {
                return finish_issue(next, key, &target, RecoveryIssueCode::MissingJournal);
            };
            guards.push(ProjectionGuard {
                key: native_key,
                expected_revision: native.revision,
            });
            if serde_json::from_value::<crate::native_dispatch::NativeDispatchRecord>(native.value)
                .is_err()
            {
                return finish_issue(next, key, &target, RecoveryIssueCode::InvalidRecord);
            }
            let snapshot = match ContextDeliveryService::new(self.store).snapshot(run, action) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    return finish_issue(next, key, &target, RecoveryIssueCode::MissingContext)
                }
                Err(Error::Persistence(error)) => return Err(Error::Persistence(error)),
                Err(_) => {
                    return finish_issue(next, key, &target, RecoveryIssueCode::InvalidEvidence)
                }
            };
            let mut target = RecoveryCurrent {
                dispatch_id: snapshot.record.dispatch_id,
                ..target
            };
            if let Some(progress) = &snapshot.record.native_reconciliation {
                target.scanned_observations = progress.scanned_revision;
                target.total_observations = progress.journal_revision;
            }
            // The importer performs the full authority/provenance validation;
            // these reads only choose a bounded unit of work, never eligibility.
            target
        };
        next.view.current = Some(target.clone());
        next.pending = Some(PendingWork {
            key: key.clone(),
            revision: projection.revision,
            command_id: format!("startup-recovery.{}", Uuid::new_v4()),
            target,
            interruption_count,
        });
        Ok(())
    }

    fn apply_pending(
        &self,
        session: &CoreSession,
        next: &mut StoredRecovery,
        pending: &PendingWork,
        guards: &mut Vec<ProjectionGuard>,
    ) -> Result<()> {
        let result = if next.view.phase == RecoveryPhase::InterruptingApprovals {
            let dispatch = pending
                .target
                .dispatch_id
                .ok_or_else(|| invalid("Recovery dispatch missing"))?;
            recover_fenced_requests(self.store, session, dispatch, &pending.command_id).and_then(
                |value| {
                    let Some(snapshot) = value else {
                        return Ok(None);
                    };
                    let current = self
                        .store
                        .load_projection(&pending.key)
                        .map_err(persist)?
                        .ok_or_else(|| invalid("Interrupted approval record disappeared"))?;
                    if current.revision > snapshot.revision {
                        let latest: ToolApprovalSnapshot = serde_json::from_value(current.value)
                            .map_err(|_| invalid("Interrupted approval record schema changed"))?;
                        if latest.revision != current.revision
                            || serde_json::to_value(&latest.attempt).map_err(persist)?
                                != serde_json::to_value(&snapshot.attempt).map_err(persist)?
                            || latest.requests.len() > 64
                            || latest.requests.iter().any(|(id, request)| {
                                id != &request.id
                                    || request.validity != RequestValidity::Interrupted
                                    || request.response == ResponseState::Claimed
                            })
                        {
                            return Err(invalid(
                                "Interrupted approval record changed incompatibly",
                            ));
                        }
                    }
                    Ok(Some((
                        current.revision,
                        true,
                        pending.interruption_count,
                        pending.target.clone(),
                    )))
                },
            )
        } else {
            self.recover_context(session, pending)
        };
        self.execution(session)?;
        match result {
            Ok(Some((revision, complete, interrupted, target))) => {
                guards.push(ProjectionGuard {
                    key: pending.key.clone(),
                    expected_revision: revision,
                });
                next.pending = None;
                next.view.current = Some(target);
                next.view.interrupted_approvals =
                    add(next.view.interrupted_approvals, interrupted)?;
                if complete {
                    if next.view.phase == RecoveryPhase::RecoveringContext {
                        next.view.reconciled_deliveries = add(next.view.reconciled_deliveries, 1)?;
                    }
                    finish_source(next, &pending.key)?;
                }
                Ok(())
            }
            Ok(None) => finish_issue(
                next,
                &pending.key,
                &pending.target,
                RecoveryIssueCode::InvalidRecord,
            ),
            Err(Error::Persistence(error)) => Err(Error::Persistence(error)),
            Err(Error::StaleRevision { .. }) => {
                // Another legitimate page advanced this record. Restage from
                // its current verified checkpoint; never reuse altered args.
                next.pending = None;
                Ok(())
            }
            Err(_) => finish_issue(
                next,
                &pending.key,
                &pending.target,
                RecoveryIssueCode::InvalidEvidence,
            ),
        }
    }

    fn recover_context(
        &self,
        session: &CoreSession,
        pending: &PendingWork,
    ) -> Result<Option<(u64, bool, u64, RecoveryCurrent)>> {
        let run = pending
            .target
            .run_id
            .ok_or_else(|| invalid("Recovery run missing"))?;
        let action = pending
            .target
            .action_id
            .ok_or_else(|| invalid("Recovery action missing"))?;
        let service = ContextDeliveryService::new(self.store);
        // Retry the exact child command before inspecting a possibly advanced
        // current record. Its successful commit may precede owner persistence.
        let receipt = self
            .store
            .load_command_projection(&pending.key, &pending.command_id)
            .map_err(persist)?;
        let existing = service
            .snapshot(run, action)?
            .ok_or_else(|| invalid("Recovery context missing"))?;
        let mut record = if receipt.is_none()
            && existing
                .record
                .native_reconciliation
                .as_ref()
                .is_some_and(|p| p.complete())
        {
            service
                .validate_native_history_checkpoint(session, run, action)?
                .record
        } else {
            service
                .reconcile_native_history(
                    session,
                    &ReconcileNativeContextCommand {
                        command_id: pending.command_id.clone(),
                        expected_revision: pending.revision,
                        run_id: run,
                        action_id: action,
                        max_observations: PAGE,
                    },
                )?
                .record
        };
        let latest = service
            .snapshot(run, action)?
            .ok_or_else(|| invalid("Recovery context missing"))?;
        if latest.record.revision > record.revision {
            // The exact retained child command is proven above. A concurrent
            // importer may have committed later pages before our owner cursor.
            // Validate and guard the latest checkpoint instead of retrying the
            // historical revision forever.
            record = service
                .validate_native_history_checkpoint(session, run, action)?
                .record;
        }
        let progress = record
            .native_reconciliation
            .as_ref()
            .ok_or_else(|| invalid("Recovery checkpoint missing"))?;
        let target = RecoveryCurrent {
            run_id: Some(run),
            action_id: Some(action),
            dispatch_id: Some(progress.dispatch_id),
            scanned_observations: progress.scanned_revision,
            total_observations: progress.journal_revision,
        };
        // Reconcile recipient facts only after the original native chain has
        // been authenticated. This can also settle a crash between the context
        // commit and inbox receipt commit without replaying provider input.
        let shared = crate::team_context::TeamContextService::new(self.store)
            .reconcile_delivery(session, run, action)?;
        let complete = progress.complete() && !shared.is_some_and(|p| p.has_more);
        Ok(Some((record.revision, complete, 0, target)))
    }

    fn execution(&self, session: &CoreSession) -> Result<ExecutionSnapshot> {
        let execution = ExecutionAuthority::new(self.store).snapshot()?;
        if execution.core_instance != Some(session.instance())
            || execution.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "Startup recovery belongs to a fenced core".into(),
            ));
        }
        Ok(execution)
    }

    fn load(&self) -> Result<Option<StoredRecovery>> {
        let Some(projection) = self.store.load_projection(KEY).map_err(persist)? else {
            return Ok(None);
        };
        let record: StoredRecovery =
            serde_json::from_value(projection.value.clone()).map_err(persist)?;
        if record.view.revision != projection.revision
            || record.view.execution_available
            || record.view.issues.len() > MAX_ISSUES
        {
            return Err(persist("Startup recovery projection is inconsistent"));
        }
        let original = self
            .store
            .load_command_evidence(KEY, &record.command_id)
            .map_err(persist)?
            .ok_or_else(|| persist("Startup recovery checkpoint receipt missing"))?;
        if original.projection != projection.value
            || original.result.revision != record.view.revision
            || original.events.len() != 1
            || original.events[0].kind != "workerStartupRecoveryAdvanced"
        {
            return Err(persist(
                "Startup recovery checkpoint differs from its exact receipt",
            ));
        }
        Ok(Some(record))
    }

    fn for_core(&self, session: &CoreSession, stored: Option<StoredRecovery>) -> StoredRecovery {
        if let Some(record) = &stored {
            if record.view.core_instance == session.instance()
                && record.view.core_generation == session.generation()
            {
                return record.clone();
            }
        }
        StoredRecovery {
            view: StartupRecoveryView {
                revision: stored.as_ref().map_or(0, |s| s.view.revision),
                core_instance: session.instance(),
                core_generation: session.generation(),
                phase: RecoveryPhase::InterruptingApprovals,
                inspected_records: 0,
                interrupted_approvals: 0,
                reconciled_deliveries: 0,
                reconciled_worker_histories: 0,
                unresolved_records: 0,
                current: None,
                issues: vec![],
                issues_truncated: false,
                execution_available: false,
            },
            after: None,
            upper_bound: None,
            pending: None,
            command_id: String::new(),
            command_digest: String::new(),
            last_worker_history: None,
        }
    }

    fn receipt(
        &self,
        session: &CoreSession,
        command: &RecoveryStepCommand,
        command_digest: &str,
    ) -> Result<Option<StartupRecoveryView>> {
        let Some(value) = self
            .store
            .load_command_projection(KEY, &command.command_id)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let record: StoredRecovery = serde_json::from_value(value).map_err(persist)?;
        if record.command_digest != command_digest || record.command_id != command.command_id {
            return Err(Error::InvalidInput(
                "Recovery command identity was reused".into(),
            ));
        }
        self.execution(session)?;
        // The receipt proves that this command already took its one transition.
        // Return the newest durable view so an owner with a delayed response
        // cannot loop forever on an older deterministic revision command.
        self.status(session).map(Some)
    }
}

fn finish_source(next: &mut StoredRecovery, key: &str) -> Result<()> {
    next.view.inspected_records = add(next.view.inspected_records, 1)?;
    next.after = Some(key.into());
    next.pending = None;
    next.view.current = None;
    Ok(())
}
fn finish_issue(
    next: &mut StoredRecovery,
    key: &str,
    target: &RecoveryCurrent,
    code: RecoveryIssueCode,
) -> Result<()> {
    next.view.unresolved_records = add(next.view.unresolved_records, 1)?;
    if next.view.issues.len() < MAX_ISSUES {
        next.view.issues.push(RecoveryIssue {
            code,
            run_id: target.run_id,
            action_id: target.action_id,
            dispatch_id: target.dispatch_id,
        });
    } else {
        next.view.issues_truncated = true;
    }
    finish_source(next, key)
}
fn parse_context_key(key: &str) -> Option<(Uuid, Uuid)> {
    let (run, action) = key.strip_prefix(CONTEXT_PREFIX)?.split_once(':')?;
    let run = Uuid::parse_str(run).ok()?;
    let action = Uuid::parse_str(action).ok()?;
    (!run.is_nil() && !action.is_nil() && key == format!("{CONTEXT_PREFIX}{run}:{action}"))
        .then_some((run, action))
}
fn add(value: u64, amount: u64) -> Result<u64> {
    value
        .checked_add(amount)
        .ok_or_else(|| invalid("Recovery counter exhausted"))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn invalid(message: &str) -> Error {
    Error::InvalidState(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

// One shared application saga may retain recovery metadata for several projects.
// This conservative ownership grants no project deletion or effect settlement.
fn recovery_attribution() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}

#[cfg(test)]
#[path = "startup_recovery_inventory_tests.rs"]
mod inventory_tests;
