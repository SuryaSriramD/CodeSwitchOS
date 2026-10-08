//! Explicit User policy only. Saved scope never enrolls a runtime or launches work.
//! The original background operation retains its service, app lock and permit.
use super::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::CoordinatorService,
    worker_tool_scope::{
        SetWorkerToolScope, WorkerToolScopeContext, WorkerToolScopeContextRequest,
        WorkerToolScopeHistoryPage, WorkerToolScopeHistoryRequest, WorkerToolScopeReceipt,
    },
};
use serde::Serialize;
#[cfg(test)]
use std::fs::File;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::State;

const FAILED: &str = "Tool review scope could not be verified. Recover the original request or refresh its workspace.";
const BUSY: &str = "A tool scope request is still finishing. Recover its original saved outcome before another save.";
const INTERRUPTED: &str =
    "The tool scope reply was interrupted. Recover the original request before another save.";
const REQUEST_BYTES: usize = 16 * 1024;
const RESPONSE_BYTES: usize = 1024 * 1024;
const STATUS_BYTES: usize = 128 * 1024;
const LOOKUP_BYTES: usize = 64 * 1024;
const MAX_SAFE: u64 = (1u64 << 53) - 1;

fn checked(value: &impl Serialize, limit: usize) -> Result<(), String> {
    struct Sink {
        used: usize,
        limit: usize,
        quoted: bool,
        escape: bool,
        number: Option<u64>,
    }
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let fail = || std::io::Error::other("tool scope wire bound");
            self.used = self
                .used
                .checked_add(bytes.len())
                .filter(|n| *n <= self.limit)
                .ok_or_else(fail)?;
            for &b in bytes {
                if self.quoted {
                    if self.escape {
                        self.escape = false;
                    } else if b == b'\\' {
                        self.escape = true;
                    } else if b == b'"' {
                        self.quoted = false;
                    }
                } else if b.is_ascii_digit() {
                    self.number = Some(
                        self.number
                            .unwrap_or(0)
                            .checked_mul(10)
                            .and_then(|n| n.checked_add(u64::from(b - b'0')))
                            .filter(|n| *n <= MAX_SAFE)
                            .ok_or_else(fail)?,
                    );
                } else {
                    if matches!(b, b'-' | b'.' | b'+')
                        || (self.number.is_some() && matches!(b, b'e' | b'E'))
                    {
                        return Err(fail());
                    }
                    self.number = None;
                    self.quoted = b == b'"';
                }
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(
        Sink {
            used: 0,
            limit,
            quoted: false,
            escape: false,
            number: None,
        },
        value,
    )
    .map_err(|_| FAILED.into())
}
fn same(a: &impl Serialize, b: &impl Serialize) -> Result<bool, String> {
    checked(a, RESPONSE_BYTES)?;
    checked(b, RESPONSE_BYTES)?;
    Ok(serde_json::to_value(a).map_err(|_| FAILED)?
        == serde_json::to_value(b).map_err(|_| FAILED)?)
}
fn conflict_ok(
    request: &SetWorkerToolScope,
    original: &WorkerToolScopeReceipt,
) -> Result<(), String> {
    checked(original, RESPONSE_BYTES)?;
    if original.execution_available
        || original.record.request.command_id != request.command_id
        || original.record.request.binding.identity.job_id != request.binding.identity.job_id
        || original.record.request.binding.identity.workspace_id
            != request.binding.identity.workspace_id
        || same(request, &original.record.request)?
    {
        return Err(FAILED.into());
    }
    Ok(())
}
fn request_ok(request: &SetWorkerToolScope) -> Result<(), String> {
    checked(request, REQUEST_BYTES)?;
    request.validate_shape().map_err(|_| FAILED.to_string())
}
fn receipt_ok(
    request: &SetWorkerToolScope,
    receipt: &WorkerToolScopeReceipt,
) -> Result<(), String> {
    checked(receipt, RESPONSE_BYTES)?;
    if receipt.execution_available || !same(request, &receipt.record.request)? {
        return Err(FAILED.into());
    }
    Ok(())
}
struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(active: &Arc<AtomicBool>) -> Result<Self, String> {
        active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY)?;
        Ok(Self(Arc::clone(active)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
// Ordered teardown: service/session first, then their original application lock.
struct Held {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _application_lock: crate::application_lock::ApplicationLockLease,
}
impl Held {
    fn prepare(runtime: Arc<Mutex<DesktopRuntime>>) -> Result<Self, String> {
        let held = runtime.lock().map_err(|_| FAILED)?;
        Ok(Self {
            service: Arc::clone(&held.service),
            session: Arc::clone(&held.execution_session),
            _application_lock: held._application_lock.try_clone().map_err(|_| FAILED)?,
        })
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopeOperation {
    request: SetWorkerToolScope,
    revision: u64,
    in_flight: bool,
    receipt: Option<WorkerToolScopeReceipt>,
    conflict: Option<WorkerToolScopeReceipt>,
    verified_absent: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopeStatus {
    request: SetWorkerToolScope,
    operation: Option<ScopeOperation>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopeLookup {
    request: SetWorkerToolScope,
    receipt: Option<WorkerToolScopeReceipt>,
    conflict: Option<WorkerToolScopeReceipt>,
    in_flight: bool,
}
#[derive(Default)]
struct Entries {
    epoch: u64,
    operation: Option<ScopeOperation>,
}
#[derive(Default)]
pub(crate) struct WorkerToolScopeBroker {
    entries: Mutex<Entries>,
    shutdown: AtomicBool,
    mutation: Arc<AtomicBool>,
    read: Arc<AtomicBool>,
    lookup: Arc<AtomicBool>,
}
impl WorkerToolScopeBroker {
    pub(crate) fn shutdown(&self) {
        if let Ok(_held) = self.entries.lock() {
            self.shutdown.store(true, Ordering::Release);
        }
    }
    fn status(&self, request: &SetWorkerToolScope) -> Result<ScopeStatus, String> {
        request_ok(request)?;
        let entries = self.entries.lock().map_err(|_| FAILED)?;
        let operation = match &entries.operation {
            Some(op) if same(&op.request, request)? => Some(op.clone()),
            _ => None,
        };
        let result = ScopeStatus {
            request: request.clone(),
            operation,
        };
        checked(&result, STATUS_BYTES)?;
        Ok(result)
    }
    fn begin(
        self: &Arc<Self>,
        held: Held,
        request: SetWorkerToolScope,
    ) -> Result<MutationWork, String> {
        request_ok(&request)?;
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        if self.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        if entries.operation.as_ref().is_some_and(|op| {
            op.in_flight || (op.receipt.is_none() && op.conflict.is_none() && !op.verified_absent)
        }) {
            return Err(BUSY.into());
        }
        let permit = Permit::acquire(&self.mutation)?;
        // Reserve one further epoch for the mandatory terminal transition.
        let epoch = entries
            .epoch
            .checked_add(1)
            .filter(|n| *n < MAX_SAFE)
            .ok_or(FAILED)?;
        entries.epoch = epoch;
        entries.operation = Some(ScopeOperation {
            request: request.clone(),
            revision: epoch,
            in_flight: true,
            receipt: None,
            conflict: None,
            verified_absent: false,
        });
        Ok(MutationWork {
            held,
            broker: Arc::clone(self),
            request,
            epoch,
            finished: false,
            _permit: permit,
        })
    }
    fn read_work(self: &Arc<Self>, held: Held, lookup: bool) -> Result<ReadWork, String> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        let permit = Permit::acquire(if lookup { &self.lookup } else { &self.read })?;
        Ok(ReadWork {
            held,
            broker: Arc::clone(self),
            _permit: permit,
        })
    }
    fn sample(&self) -> Result<u64, String> {
        Ok(self.entries.lock().map_err(|_| FAILED)?.epoch)
    }
    fn reconcile(
        &self,
        request: SetWorkerToolScope,
        before: u64,
        receipt: Option<WorkerToolScopeReceipt>,
        conflict: Option<WorkerToolScopeReceipt>,
    ) -> Result<ScopeLookup, String> {
        if let Some(receipt) = &receipt {
            receipt_ok(&request, receipt)?;
        }
        if let Some(original) = &conflict {
            conflict_ok(&request, original)?;
        }
        if receipt.is_some() && conflict.is_some() {
            return Err(FAILED.into());
        }
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        // Even an initially absent operation is epoch-bound: a newer original
        // request/retry must not be settled by an earlier sampled absence.
        if entries.epoch != before {
            return Err(FAILED.into());
        }
        let matching = match entries.operation.as_ref() {
            Some(op) => same(&op.request, &request)?,
            None => false,
        };
        let mut in_flight = false;
        if matching {
            let current = entries.operation.as_ref().ok_or(FAILED)?;
            in_flight = current.in_flight;
            if (receipt.is_none() && current.receipt.is_some())
                || (conflict.is_none() && current.conflict.is_some())
            {
                return Err(FAILED.into());
            }
            if !in_flight {
                let changed = !same(&current.receipt, &receipt)?
                    || !same(&current.conflict, &conflict)?
                    || current.verified_absent != (receipt.is_none() && conflict.is_none());
                if changed {
                    let epoch = entries
                        .epoch
                        .checked_add(1)
                        .filter(|n| *n <= MAX_SAFE)
                        .ok_or(FAILED)?;
                    entries.epoch = epoch;
                    let op = entries.operation.as_mut().ok_or(FAILED)?;
                    op.revision = epoch;
                    op.receipt = receipt.clone();
                    op.conflict = conflict.clone();
                    op.verified_absent = receipt.is_none() && conflict.is_none();
                }
            }
        }
        let result = ScopeLookup {
            request,
            receipt,
            conflict,
            in_flight,
        };
        checked(&result, LOOKUP_BYTES)?;
        Ok(result)
    }
}
// The actual worker owns Held and the final permit, even when the async receiver
// disappears. Drop records an uncertain terminal status on error or unwind.
struct MutationWork {
    held: Held,
    broker: Arc<WorkerToolScopeBroker>,
    request: SetWorkerToolScope,
    epoch: u64,
    finished: bool,
    _permit: Permit,
}
impl MutationWork {
    fn execute(
        mut self,
        operation: impl FnOnce(
            &CoordinatorService,
            &CoreSession,
            &SetWorkerToolScope,
        ) -> codeswitch_orchestrator::Result<WorkerToolScopeReceipt>,
    ) -> Result<WorkerToolScopeReceipt, String> {
        {
            let entries = self.broker.entries.lock().map_err(|_| FAILED)?;
            if self.broker.shutdown.load(Ordering::Acquire) || entries.epoch != self.epoch {
                return Err(FAILED.into());
            }
        }
        match operation(&self.held.service, &self.held.session, &self.request) {
            Ok(receipt) => {
                receipt_ok(&self.request, &receipt)?;
                self.finish(Some(receipt.clone()), None)?;
                Ok(receipt)
            }
            Err(codeswitch_orchestrator::Error::WorkerToolScopeConflict { original }) => {
                conflict_ok(&self.request, &original)?;
                self.finish(None, Some(*original))?;
                Err(FAILED.into())
            }
            Err(_) => {
                self.finish(None, None)?;
                Err(FAILED.into())
            }
        }
    }
    fn finish(
        &mut self,
        receipt: Option<WorkerToolScopeReceipt>,
        conflict: Option<WorkerToolScopeReceipt>,
    ) -> Result<(), String> {
        let mut entries = self.broker.entries.lock().map_err(|_| FAILED)?;
        if entries.epoch != self.epoch {
            return Err(FAILED.into());
        }
        let epoch = entries
            .epoch
            .checked_add(1)
            .filter(|n| *n <= MAX_SAFE)
            .ok_or(FAILED)?;
        entries.epoch = epoch;
        let op = entries.operation.as_mut().ok_or(FAILED)?;
        op.revision = epoch;
        op.in_flight = false;
        op.receipt = receipt;
        op.conflict = conflict;
        op.verified_absent = false;
        self.finished = true;
        Ok(())
    }
}
impl Drop for MutationWork {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.finish(None, None);
        }
    }
}
struct ReadWork {
    held: Held,
    broker: Arc<WorkerToolScopeBroker>,
    _permit: Permit,
}
impl ReadWork {
    fn execute<T: Serialize>(
        self,
        operation: impl FnOnce(&CoordinatorService, &CoreSession) -> codeswitch_orchestrator::Result<T>,
    ) -> Result<T, String> {
        if self.broker.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        let value = operation(&self.held.service, &self.held.session).map_err(|_| FAILED)?;
        checked(&value, RESPONSE_BYTES)?;
        Ok(value)
    }
    fn lookup(self, request: SetWorkerToolScope) -> Result<ScopeLookup, String> {
        if self.broker.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        let before = self.broker.sample()?;
        let (receipt, conflict) = match self
            .held
            .service
            .worker_tool_scope()
            .receipt(&self.held.session, &request)
        {
            Ok(receipt) => (receipt, None),
            Err(codeswitch_orchestrator::Error::WorkerToolScopeConflict { original }) => {
                (None, Some(*original))
            }
            Err(_) => return Err(FAILED.into()),
        };
        self.broker.reconcile(request, before, receipt, conflict)
    }
}
#[tauri::command]
pub async fn get_worker_tool_scope_context(
    state: State<'_, DesktopState>,
    request: WorkerToolScopeContextRequest,
) -> Result<WorkerToolScopeContext, String> {
    checked(&request, REQUEST_BYTES)?;
    if request.job_id.is_nil() || request.expected_job_revision == 0 {
        return Err(FAILED.into());
    }
    let work = state
        .worker_tool_scope
        .read_work(Held::prepare(state.startup.runtime()?)?, false)?;
    tauri::async_runtime::spawn_blocking(move || {
        work.execute(|s, c| s.worker_tool_scope().context(c, &request))
    })
    .await
    .map_err(|_| INTERRUPTED.to_string())?
}
#[tauri::command]
pub async fn set_worker_tool_scope(
    state: State<'_, DesktopState>,
    request: SetWorkerToolScope,
) -> Result<WorkerToolScopeReceipt, String> {
    let work = state
        .worker_tool_scope
        .begin(Held::prepare(state.startup.runtime()?)?, request)?;
    tauri::async_runtime::spawn_blocking(move || {
        work.execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
    })
    .await
    .map_err(|_| INTERRUPTED.to_string())?
}
#[tauri::command]
pub async fn get_worker_tool_scope_receipt(
    state: State<'_, DesktopState>,
    request: SetWorkerToolScope,
) -> Result<ScopeLookup, String> {
    request_ok(&request)?;
    let work = state
        .worker_tool_scope
        .read_work(Held::prepare(state.startup.runtime()?)?, true)?;
    tauri::async_runtime::spawn_blocking(move || work.lookup(request))
        .await
        .map_err(|_| INTERRUPTED.to_string())?
}
#[tauri::command]
pub async fn get_worker_tool_scope_history(
    state: State<'_, DesktopState>,
    request: WorkerToolScopeHistoryRequest,
) -> Result<WorkerToolScopeHistoryPage, String> {
    checked(&request, REQUEST_BYTES)?;
    if request.job_id.is_nil()
        || !(1..=16).contains(&request.limit)
        || request.after.as_ref().is_some_and(|s| s.len() > 2048)
    {
        return Err(FAILED.into());
    }
    let work = state
        .worker_tool_scope
        .read_work(Held::prepare(state.startup.runtime()?)?, false)?;
    tauri::async_runtime::spawn_blocking(move || {
        work.execute(|s, c| s.worker_tool_scope().history(c, &request))
    })
    .await
    .map_err(|_| INTERRUPTED.to_string())?
}
#[tauri::command]
pub fn get_worker_tool_scope_status(
    state: State<'_, DesktopState>,
    request: SetWorkerToolScope,
) -> Result<ScopeStatus, String> {
    state.worker_tool_scope.status(&request)
}
#[cfg(test)]
#[path = "worker_tool_scope_tests.rs"]
mod tests;
