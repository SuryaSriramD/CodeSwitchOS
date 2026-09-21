//! Explicit User-required check metadata. No execution, cancellation or Apply authority.
use super::{CandidateBroker, CandidateScope, DesktopState, Held, ReadPermit};
use codeswitch_orchestrator::{
    integration_candidate::{
        IntegrationCandidateReceipt, IntegrationCandidateRequest, IntegrationCheckSelectionBinding,
        IntegrationCheckSelectionReceipt, SelectIntegrationChecks,
    },
    project_checks::{ProjectCheckCatalogRequest, ProjectCheckCatalogView},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::State;
use uuid::Uuid;

const FAILED: &str = "Required check data could not be verified. Recover the original request or refresh its originating project.";
const BUSY: &str = "An original candidate read or required-check request is still retained.";
const REQUEST_BYTES: usize = 32 * 1024;
const OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_SAFE: u64 = (1u64 << 53) - 1;
const MAX_READS: usize = 64;

// Count serialized output and validate JSON integer tokens without a second
// response buffer or lossy u64 -> JavaScript conversion. Strings remain opaque.
fn checked_bound(value: &impl Serialize, limit: usize) -> Result<(), String> {
    struct Sink {
        bytes: usize,
        limit: usize,
        quoted: bool,
        escape: bool,
        number: Option<u64>,
    }
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let fail = || std::io::Error::other("selection metadata bound or unsafe integer");
            self.bytes = self.bytes.checked_add(bytes.len()).ok_or_else(fail)?;
            if self.bytes > self.limit {
                return Err(fail());
            }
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
                    let n = self
                        .number
                        .unwrap_or(0)
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(u64::from(b - b'0')))
                        .ok_or_else(fail)?;
                    if n > MAX_SAFE {
                        return Err(fail());
                    }
                    self.number = Some(n);
                } else {
                    if matches!(b, b'-' | b'.' | b'+')
                        || (self.number.is_some() && matches!(b, b'e' | b'E'))
                    {
                        return Err(fail());
                    }
                    self.number = None;
                    if b == b'"' {
                        self.quoted = true;
                    }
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
            bytes: 0,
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
    checked_bound(a, OUTPUT_BYTES)?;
    checked_bound(b, OUTPUT_BYTES)?;
    Ok(serde_json::to_value(a).map_err(|_| FAILED)?
        == serde_json::to_value(b).map_err(|_| FAILED)?)
}
fn canonical_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn request_ok(r: &SelectIntegrationChecks) -> Result<(), String> {
    checked_bound(r, REQUEST_BYTES)?;
    if r.command_id.is_nil()
        || r.candidate_id.is_nil()
        || r.selection.expected_project_id.is_nil()
        || r.selection.expected_team_id.is_nil()
        || r.selection.expected_selection_revision == 0
        || r.expected_project_revision == 0
        || r.expected_team_revision == 0
        || r.expected_candidate_revision != 1
        || !canonical_hash(&r.expected_merge_digest)
        || r.expected_selection_revision >= MAX_SAFE
        || r.checks.is_empty()
        || r.checks.len() > 32
    {
        return Err(FAILED.into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for p in &r.checks {
        if p.check_id.is_nil()
            || !ids.insert(p.check_id)
            || p.catalog_revision == 0
            || p.catalog_revision != r.checks[0].catalog_revision
            || p.definition_revision == 0
            || p.definition_revision > 64
            || p.authorization_generation == 0
            || !canonical_hash(&p.definition_hash)
        {
            return Err(FAILED.into());
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSelectionContextRequest {
    read_id: Uuid,
    candidate_request: IntegrationCandidateRequest,
    candidate_id: Uuid,
    expected_candidate_revision: u64,
    expected_merge_digest: String,
    expected_project_revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSelectionInspectRequest {
    read_id: Uuid,
    binding: IntegrationCheckSelectionBinding,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum CheckSelectionReadRequest {
    Context(Box<CheckSelectionContextRequest>),
    Eligibility(CheckSelectionInspectRequest),
}
impl CheckSelectionReadRequest {
    fn id(&self) -> Uuid {
        match self {
            Self::Context(r) => r.read_id,
            Self::Eligibility(r) => r.read_id,
        }
    }
    fn validate(&self) -> Result<(), String> {
        checked_bound(self, REQUEST_BYTES)?;
        if self.id().is_nil() {
            return Err(FAILED.into());
        }
        match self {
            Self::Context(r)
                if r.candidate_id.is_nil()
                    || r.expected_candidate_revision != 1
                    || r.expected_project_revision == 0
                    || !canonical_hash(&r.expected_merge_digest) =>
            {
                Err(FAILED.into())
            }
            Self::Eligibility(r)
                if r.binding.project_id.is_nil()
                    || r.binding.candidate_id.is_nil()
                    || r.binding.command_id.is_nil()
                    || r.binding.revision == 0
                    || !canonical_hash(&r.binding.digest) =>
            {
                Err(FAILED.into())
            }
            _ => Ok(()),
        }
    }
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSelectionContext {
    candidate: IntegrationCandidateReceipt,
    scope: Option<CandidateScope>,
    catalog: ProjectCheckCatalogView,
    current: Option<IntegrationCheckSelectionReceipt>,
    non_atomic: bool,
    execution_available: bool,
}
#[derive(Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum CheckSelectionReadResult {
    Context {
        context: Box<CheckSelectionContext>,
    },
    Eligibility {
        receipt: Box<IntegrationCheckSelectionReceipt>,
    },
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ReadPhase {
    Running,
    Complete,
    Unavailable,
    Retired,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSelectionReadView {
    request: CheckSelectionReadRequest,
    revision: u64,
    phase: ReadPhase,
    in_flight: bool,
    result: Option<CheckSelectionReadResult>,
    execution_available: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum SavePhase {
    Saving,
    Saved,
    Unconfirmed,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSelectionOperation {
    request: SelectIntegrationChecks,
    revision: u64,
    phase: SavePhase,
    in_flight: bool,
    receipt: Option<IntegrationCheckSelectionReceipt>,
    retry_available: bool,
    execution_available: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OperationState {
    revision: u64,
    phase: SavePhase,
    in_flight: bool,
    retry_available: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSelectionLookup {
    request: SelectIntegrationChecks,
    attempt: &'static str,
    operation: Option<OperationState>,
    receipt: Option<IntegrationCheckSelectionReceipt>,
    execution_available: bool,
}
#[derive(Default)]
struct Entries {
    mutation: Option<CheckSelectionOperation>,
    verified_absent: bool,
    save_entered: bool,
    read: Option<CheckSelectionReadView>,
    retired_reads: BTreeMap<Uuid, CheckSelectionReadRequest>,
}
#[derive(Default)]
pub(super) struct CheckSelectionBroker {
    entries: Mutex<Entries>,
    shutdown: AtomicBool,
    lookup_busy: Arc<AtomicBool>,
}
impl CheckSelectionBroker {
    pub(super) fn shutdown(&self) {
        // No cancellation is claimed for a synchronous atomic Store operation.
        if let Ok(_entries) = self.entries.lock() {
            self.shutdown.store(true, Ordering::Release);
        }
    }
    fn operation(
        &self,
        r: &SelectIntegrationChecks,
    ) -> Result<Option<CheckSelectionOperation>, String> {
        let entries = self.entries.lock().map_err(|_| FAILED)?;
        let Some(op) = &entries.mutation else {
            return Ok(None);
        };
        if op.request.command_id != r.command_id {
            return Ok(None);
        }
        if !same(&op.request, r)? {
            return Err(FAILED.into());
        }
        Ok(Some(op.clone()))
    }
    fn begin_save(
        self: &Arc<Self>,
        parent: &Arc<CandidateBroker>,
        r: &SelectIntegrationChecks,
    ) -> Result<SaveStart, String> {
        request_ok(r)?;
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        if let Some(op) = &entries.mutation {
            if op.request.command_id == r.command_id {
                if !same(&op.request, r)? {
                    return Err(FAILED.into());
                }
                if op.in_flight || op.receipt.is_some() {
                    return Ok(SaveStart::Cached(Box::new(op.clone())));
                }
            } else if op.in_flight || (op.receipt.is_none() && !entries.verified_absent) {
                return Err(BUSY.into());
            }
        }
        if self.shutdown.load(Ordering::Acquire) || parent.shutting_down.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        let permit = ReadPermit::acquire(Arc::clone(&parent.read_busy))?;
        let revision = entries
            .mutation
            .as_ref()
            .filter(|op| op.request.command_id == r.command_id)
            .map_or(Ok(1), |op| {
                op.revision
                    .checked_add(1)
                    .filter(|n| *n < MAX_SAFE)
                    .ok_or(FAILED)
            })?;
        entries.verified_absent = false;
        entries.save_entered = false;
        entries.mutation = Some(CheckSelectionOperation {
            request: r.clone(),
            revision,
            phase: SavePhase::Saving,
            in_flight: true,
            receipt: None,
            retry_available: false,
            execution_available: false,
        });
        Ok(SaveStart::Work(Work {
            broker: Arc::clone(self),
            identity: WorkIdentity::Save(r.command_id, revision),
            _permit: permit,
            finished: false,
            held: None,
        }))
    }
    fn reconcile_lookup(
        &self,
        request: SelectIntegrationChecks,
        before: &Option<CheckSelectionOperation>,
        receipt: Option<IntegrationCheckSelectionReceipt>,
    ) -> Result<CheckSelectionLookup, String> {
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        let current = entries
            .mutation
            .as_ref()
            .filter(|op| op.request.command_id == request.command_id);
        if !same(before, &current)? {
            // A newer exact retry may have started and finished while this read
            // waited. Neither an old absence nor ACK settles that new attempt.
            return Err(FAILED.into());
        }
        if receipt.is_none() && current.is_some_and(|op| op.receipt.is_some()) {
            return Err(FAILED.into());
        }
        if let Some(op) = entries
            .mutation
            .as_mut()
            .filter(|op| op.request.command_id == request.command_id)
        {
            if !same(&op.request, &request)? {
                return Err(FAILED.into());
            }
            // Do not clear an actual live worker merely because its durable ACK
            // is already readable. A newer retry may have begun after sampling.
            if !op.in_flight {
                if let Some(r) = &receipt {
                    if op.receipt.is_none() {
                        op.revision += 1;
                        op.phase = SavePhase::Saved;
                        op.receipt = Some(r.clone());
                        op.retry_available = false;
                    }
                }
            }
        }
        if entries
            .mutation
            .as_ref()
            .is_some_and(|op| op.request.command_id == request.command_id && !op.in_flight)
            && receipt.is_none()
        {
            entries.verified_absent = true;
        }
        let op = entries
            .mutation
            .as_ref()
            .filter(|op| op.request.command_id == request.command_id);
        let view = lookup_view(request, op, receipt);
        checked_bound(&view, OUTPUT_BYTES)?;
        Ok(view)
    }
    fn read_status(
        &self,
        r: &CheckSelectionReadRequest,
    ) -> Result<Option<CheckSelectionReadView>, String> {
        r.validate()?;
        let entries = self.entries.lock().map_err(|_| FAILED)?;
        if let Some(v) = &entries.read {
            if v.request.id() == r.id() {
                if !same(&v.request, r)? {
                    return Err(FAILED.into());
                }
                return Ok(Some(v.clone()));
            }
        }
        if let Some(old) = entries.retired_reads.get(&r.id()) {
            if !same(old, r)? {
                return Err(FAILED.into());
            }
            // The original worker ended before this tombstone was created.
            // Recover completion/cache unavailability, never eligibility.
            return Ok(Some(CheckSelectionReadView {
                request: r.clone(),
                revision: 3,
                phase: ReadPhase::Retired,
                in_flight: false,
                result: None,
                execution_available: false,
            }));
        }
        Ok(None)
    }
    fn begin_read(
        self: &Arc<Self>,
        parent: &Arc<CandidateBroker>,
        r: &CheckSelectionReadRequest,
    ) -> Result<ReadStart, String> {
        r.validate()?;
        if let Some(view) = self.read_status(r)? {
            return Ok(ReadStart::Cached(Box::new(view)));
        }
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        // Recheck under the same lock after the optimistic cached read.
        if let Some(v) = &entries.read {
            if v.request.id() == r.id() {
                if !same(&v.request, r)? {
                    return Err(FAILED.into());
                }
                return Ok(ReadStart::Cached(Box::new(v.clone())));
            }
            if v.in_flight {
                return Err(BUSY.into());
            }
        }
        if entries.retired_reads.contains_key(&r.id()) {
            return Err(FAILED.into());
        }
        if self.shutdown.load(Ordering::Acquire)
            || parent.shutting_down.load(Ordering::Acquire)
            || entries.retired_reads.len() >= MAX_READS
        {
            return Err(FAILED.into());
        }
        let permit = ReadPermit::acquire(Arc::clone(&parent.read_busy))?;
        if let Some(old) = entries.read.take() {
            entries.retired_reads.insert(old.request.id(), old.request);
        }
        entries.read = Some(CheckSelectionReadView {
            request: r.clone(),
            revision: 1,
            phase: ReadPhase::Running,
            in_flight: true,
            result: None,
            execution_available: false,
        });
        Ok(ReadStart::Work(Work {
            broker: Arc::clone(self),
            identity: WorkIdentity::Read(r.id()),
            _permit: permit,
            finished: false,
            held: None,
        }))
    }
}
enum SaveStart {
    Cached(Box<CheckSelectionOperation>),
    Work(Work),
}
enum ReadStart {
    Cached(Box<CheckSelectionReadView>),
    Work(Work),
}
#[derive(Clone, Copy)]
enum WorkIdentity {
    Save(Uuid, u64),
    Read(Uuid),
}
struct Work {
    broker: Arc<CheckSelectionBroker>,
    identity: WorkIdentity,
    _permit: ReadPermit,
    finished: bool,
    held: Option<Held>,
}
impl Work {
    fn enter_save(&self) -> Result<(), String> {
        let WorkIdentity::Save(id, revision) = self.identity else {
            return Err(FAILED.into());
        };
        let mut entries = self.broker.entries.lock().map_err(|_| FAILED)?;
        if self.broker.shutdown.load(Ordering::Acquire)
            || entries.save_entered
            || entries.mutation.as_ref().is_none_or(|op| {
                op.request.command_id != id || op.revision != revision || !op.in_flight
            })
        {
            return Err(FAILED.into());
        }
        // Same lock as shutdown: queued work cannot acquire entry afterward.
        // Once this original entry is claimed, the synchronous atomic call may
        // finish after shutdown; no cancellation or rollback is asserted.
        entries.save_entered = true;
        Ok(())
    }
    fn save(
        mut self,
        result: Result<IntegrationCheckSelectionReceipt, String>,
    ) -> Result<CheckSelectionOperation, String> {
        let WorkIdentity::Save(id, revision) = self.identity else {
            return Err(FAILED.into());
        };
        let mut entries = self.broker.entries.lock().map_err(|_| FAILED)?;
        let op = entries.mutation.as_mut().ok_or(FAILED)?;
        if op.request.command_id != id || op.revision != revision || !op.in_flight {
            return Err(FAILED.into());
        }
        op.revision += 1;
        op.in_flight = false;
        if let Ok(receipt) = result {
            op.receipt = Some(receipt);
            op.phase = SavePhase::Saved;
            op.retry_available = false;
        } else {
            op.phase = SavePhase::Unconfirmed;
            op.retry_available = true;
        }
        self.finished = true;
        Ok(op.clone())
    }
    fn read(
        mut self,
        result: Result<CheckSelectionReadResult, String>,
    ) -> Result<CheckSelectionReadView, String> {
        let WorkIdentity::Read(id) = self.identity else {
            return Err(FAILED.into());
        };
        let mut entries = self.broker.entries.lock().map_err(|_| FAILED)?;
        let v = entries.read.as_mut().ok_or(FAILED)?;
        if v.request.id() != id || !v.in_flight {
            return Err(FAILED.into());
        }
        v.revision = 2;
        v.in_flight = false;
        if let Ok(result) = result {
            v.phase = ReadPhase::Complete;
            v.result = Some(result)
        } else {
            v.phase = ReadPhase::Unavailable
        }
        if checked_bound(v, OUTPUT_BYTES).is_err() {
            v.phase = ReadPhase::Unavailable;
            v.result = None;
        }
        self.finished = true;
        Ok(v.clone())
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Ok(mut entries) = self.broker.entries.lock() {
            match self.identity {
                WorkIdentity::Save(id, rev) => {
                    if let Some(v) = entries
                        .mutation
                        .as_mut()
                        .filter(|v| v.request.command_id == id && v.revision == rev && v.in_flight)
                    {
                        v.revision += 1;
                        v.in_flight = false;
                        v.phase = SavePhase::Unconfirmed;
                        v.retry_available = true;
                    }
                }
                WorkIdentity::Read(id) => {
                    if let Some(v) = entries
                        .read
                        .as_mut()
                        .filter(|v| v.request.id() == id && v.in_flight)
                    {
                        v.revision = 2;
                        v.in_flight = false;
                        v.phase = ReadPhase::Unavailable;
                    }
                }
            }
        }
    }
}
fn receipt_ok(
    receipt: &IntegrationCheckSelectionReceipt,
    request: Option<&SelectIntegrationChecks>,
) -> Result<(), String> {
    checked_bound(receipt, OUTPUT_BYTES)?;
    request_ok(&receipt.record.request)?;
    if receipt.record.execution_available
        || receipt.record.definitions.len() != receipt.record.request.checks.len()
        || receipt.record.revision != receipt.record.request.expected_selection_revision + 1
        || receipt.binding.revision != receipt.record.revision
        || receipt.binding.project_id != receipt.record.request.selection.expected_project_id
        || receipt.binding.candidate_id != receipt.record.request.candidate_id
        || receipt.binding.command_id != receipt.record.request.command_id
        || request.is_some_and(|r| !same(r, &receipt.record.request).unwrap_or(false))
    {
        return Err(FAILED.into());
    }
    Ok(())
}
fn context_once(
    held: &Held,
    r: &CheckSelectionContextRequest,
) -> Result<CheckSelectionContext, String> {
    let candidate = super::core(
        held.service
            .integration_candidates()
            .receipt(&held.session, &r.candidate_request),
    )?
    .ok_or(FAILED)?;
    if candidate.record.candidate_id != r.candidate_id
        || candidate.record.revision != r.expected_candidate_revision
        || candidate.record.merge_digest != r.expected_merge_digest
        || candidate.record.outcome
            != codeswitch_orchestrator::integration_candidate::IntegrationCandidateOutcome::Clean
    {
        return Err(FAILED.into());
    }
    let project = candidate.record.request.selection.expected_project_id;
    let input = super::inputs(held, project)?;
    if input.project_revision != r.expected_project_revision {
        return Err(FAILED.into());
    }
    if let Some(scope) = &input.scope {
        if !same(&scope.selection, &candidate.record.request.selection)?
            || scope.approved_plan_revision != candidate.record.request.approved_plan_revision
            || scope.approved_plan_hash != candidate.record.request.approved_plan_hash
        {
            return Err(FAILED.into());
        }
    }
    let catalog = super::core(held.service.project_check_catalog(
        &held.session,
        &ProjectCheckCatalogRequest {
            expected_project_id: project,
            expected_project_revision: r.expected_project_revision,
        },
    ))?;
    let current = super::core(
        held.service
            .integration_candidates()
            .current_required_check_selection(&held.session, project, r.candidate_id),
    )?;
    if let Some(current) = &current {
        receipt_ok(current, None)?;
        if current.record.request.expected_merge_digest != r.expected_merge_digest {
            return Err(FAILED.into());
        }
    }
    let result = CheckSelectionContext {
        candidate,
        scope: input.scope,
        catalog,
        current,
        non_atomic: true,
        execution_available: false,
    };
    checked_bound(&result, OUTPUT_BYTES)?;
    Ok(result)
}
fn perform_read(
    held: &Held,
    r: &CheckSelectionReadRequest,
) -> Result<CheckSelectionReadResult, String> {
    match r {
        CheckSelectionReadRequest::Context(r) => {
            let first = context_once(held, r)?;
            let after = context_once(held, r)?;
            if !same(&first, &after)? {
                return Err(FAILED.into());
            }
            Ok(CheckSelectionReadResult::Context {
                context: Box::new(after),
            })
        }
        CheckSelectionReadRequest::Eligibility(r) => {
            let receipt = super::core(
                held.service
                    .integration_candidates()
                    .inspect_required_check_selection(&held.session, &r.binding),
            )?;
            receipt_ok(&receipt, None)?;
            if receipt.binding != r.binding {
                return Err(FAILED.into());
            }
            Ok(CheckSelectionReadResult::Eligibility {
                receipt: Box::new(receipt),
            })
        }
    }
}
#[tauri::command]
pub(crate) async fn select_required_integration_checks(
    state: State<'_, DesktopState>,
    request: SelectIntegrationChecks,
) -> Result<CheckSelectionOperation, String> {
    let parent = Arc::clone(&state.candidates);
    let broker = Arc::clone(&parent.check_selection);
    let work = match broker.begin_save(&parent, &request)? {
        SaveStart::Cached(v) => return Ok(*v),
        SaveStart::Work(w) => w,
    };
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut work = work;
        let result = Held::capture(&runtime).and_then(|held| {
            work.held = Some(held);
            work.enter_save()?;
            let held = work.held.as_ref().ok_or(FAILED)?;
            let receipt = super::core(
                held.service
                    .integration_candidates()
                    .select_required_checks_user(&held.session, &request),
            )?;
            receipt_ok(&receipt, Some(&request))?;
            Ok(receipt)
        });
        let view = work.save(result)?;
        checked_bound(&view, OUTPUT_BYTES)?;
        Ok(view)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
#[tauri::command]
pub(crate) async fn get_integration_check_selection_lookup(
    state: State<'_, DesktopState>,
    request: SelectIntegrationChecks,
) -> Result<CheckSelectionLookup, String> {
    request_ok(&request)?;
    let broker = Arc::clone(&state.candidates.check_selection);
    // Local active evidence does not wait for the original Store/read lane.
    let before = broker.operation(&request)?;
    if let Some(v) = &before {
        if v.in_flight {
            return Ok(lookup_view(request, Some(v), None));
        }
    }
    let lookup_permit = ReadPermit::acquire(Arc::clone(&broker.lookup_busy))?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lookup_permit = lookup_permit;
        let held = Held::capture(&runtime)?;
        let receipt = super::core(
            held.service
                .integration_candidates()
                .required_check_selection_receipt(
                    &held.session,
                    request.selection.expected_project_id,
                    request.candidate_id,
                    request.command_id,
                ),
        )?;
        if let Some(r) = &receipt {
            receipt_ok(r, Some(&request))?;
        }
        broker.reconcile_lookup(request, &before, receipt)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
fn lookup_view(
    request: SelectIntegrationChecks,
    op: Option<&CheckSelectionOperation>,
    receipt: Option<IntegrationCheckSelectionReceipt>,
) -> CheckSelectionLookup {
    CheckSelectionLookup {
        request,
        attempt: if op.is_some_and(|v| v.in_flight) {
            "inFlight"
        } else if op.is_some() {
            "terminal"
        } else {
            "unseen"
        },
        operation: op.map(|v| OperationState {
            revision: v.revision,
            phase: v.phase,
            in_flight: v.in_flight,
            retry_available: v.retry_available,
        }),
        receipt,
        execution_available: false,
    }
}
async fn read(
    state: State<'_, DesktopState>,
    request: CheckSelectionReadRequest,
) -> Result<CheckSelectionReadView, String> {
    let parent = Arc::clone(&state.candidates);
    let broker = Arc::clone(&parent.check_selection);
    let work = match broker.begin_read(&parent, &request)? {
        ReadStart::Cached(v) => return Ok(*v),
        ReadStart::Work(w) => w,
    };
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut work = work;
        let result = Held::capture(&runtime).and_then(|held| {
            work.held = Some(held);
            perform_read(work.held.as_ref().ok_or(FAILED)?, &request)
        });
        let view = work.read(result)?;
        checked_bound(&view, OUTPUT_BYTES)?;
        Ok(view)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
#[tauri::command]
pub(crate) async fn read_integration_check_selection_context(
    state: State<'_, DesktopState>,
    request: CheckSelectionContextRequest,
) -> Result<CheckSelectionReadView, String> {
    read(state, CheckSelectionReadRequest::Context(Box::new(request))).await
}
#[tauri::command]
pub(crate) async fn inspect_integration_check_selection(
    state: State<'_, DesktopState>,
    request: CheckSelectionInspectRequest,
) -> Result<CheckSelectionReadView, String> {
    read(state, CheckSelectionReadRequest::Eligibility(request)).await
}
#[tauri::command]
pub(crate) fn get_integration_check_selection_read_status(
    state: State<'_, DesktopState>,
    request: CheckSelectionReadRequest,
) -> Result<Option<CheckSelectionReadView>, String> {
    state.candidates.check_selection.read_status(&request)
}

#[cfg(test)]
#[path = "integration_check_selection_tests.rs"]
mod tests;
