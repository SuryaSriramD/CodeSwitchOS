//! Explicit User learning proposals. No evaluation, promotion, context or model calls.
//! Original blocking workers own their permits, preparations and application lock.
use crate::DesktopState;
use codeswitch_orchestrator::{
    execution::CoreSession, learning::*, service::CoordinatorService, skills::*,
};
use codeswitch_storage::BlobStore;
use serde::Serialize;
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::fs::File;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::State;
use uuid::Uuid;
#[path = "learning_hub_types.rs"]
mod types;
pub(crate) use types::*;
const FAILED: &str =
    "Learning data could not be verified. Recover this same request before trying a new proposal.";
const BUSY: &str = "The previous Learning request is still finishing.";
const MAX_SAFE: u64 = (1u64 << 53) - 1;
const PORTABLE_BYTES: usize = 24 * 1024 * 1024;
const INPUT_BYTES: usize = 512 * 1024;
const OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const TOMBSTONES: usize = 16;

// Count exact serialization and reject unsafe JSON integer tokens without a
// second whole-output buffer. The core exposes only nonnegative integers.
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
            let fail = || std::io::Error::other("learning output bound or unsafe integer");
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
fn core<T>(r: codeswitch_orchestrator::Result<T>) -> Result<T, String> {
    r.map_err(|_| FAILED.into())
}
fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
// serde_json::Value's default sorted map gives the same recursive key ordering
// as the renderer's canonical JSON helper. Only bounded metadata reaches it.
fn digest(value: &impl Serialize) -> Result<String, String> {
    checked_bound(value, INPUT_BYTES)?;
    let value = serde_json::to_value(value).map_err(|_| FAILED)?;
    let bytes = serde_json::to_vec(&value).map_err(|_| FAILED)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn validate_stage(r: &StageLearningRequest) -> Result<(), String> {
    checked_bound(r, 8192)?;
    if r.command_id.is_nil()
        || r.preview_id.is_nil()
        || r.scope.expected_project_id.is_nil()
        || r.scope.expected_project_revision == 0
        || r.scope.expected_project_revision > MAX_SAFE
        || r.reference.project_id != r.scope.expected_project_id
        || r.reference.proposal_id.is_nil()
        || r.expected_version >= MAX_SAFE
        || r.reference.version != r.expected_version + 1
        || !hash(&r.reference.candidate_digest)
    {
        return Err(FAILED.into());
    }
    Ok(())
}
fn validate_receipt(r: &LearningReceipt, request: &StageLearningRequest) -> Result<(), String> {
    checked_bound(r, 64 * 1024)?;
    if &r.request != request
        || r.inference_available
        || r.evaluation_available
        || r.promotion_available
        || r.active
        || r.source.revision != request.reference.version
    {
        return Err(FAILED.into());
    }
    Ok(())
}
struct Held {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    _app_lock: crate::application_lock::ApplicationLockLease,
}
impl Held {
    fn matches(&self, t: &LearningReadToken) -> bool {
        self.session.instance() == t.core_instance && self.session.generation() == t.core_generation
    }
}
struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(b: &Arc<AtomicBool>) -> Result<Self, String> {
        b.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY.to_owned())?;
        Ok(Self(Arc::clone(b)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
struct Prepared {
    scope: LearningScope,
    proposal: Arc<PreparedLearningProposal>,
}
#[derive(Default)]
struct Entries {
    ticket: u64,
    reservation: Option<LearningReadToken>,
    read: Option<LearningReadView>,
    retired: VecDeque<LearningReadIdentity>,
    bundle: Option<Arc<PreparedSkillImport>>,
    prepared: Option<Prepared>,
    stage: Option<LearningStageView>,
    stage_epoch: u64,
}
pub(crate) struct LearningBroker {
    instance: Uuid,
    entries: Mutex<Entries>,
    shutdown: AtomicBool,
    busy: Arc<AtomicBool>,
    lookup_busy: Arc<AtomicBool>,
}
impl Default for LearningBroker {
    fn default() -> Self {
        Self {
            instance: Uuid::new_v4(),
            entries: Mutex::new(Entries::default()),
            shutdown: AtomicBool::new(false),
            busy: Arc::new(AtomicBool::new(false)),
            lookup_busy: Arc::new(AtomicBool::new(false)),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct LookupSample {
    epoch: u64,
    operation: Option<LearningStageView>,
}
impl LearningBroker {
    pub(crate) fn shutdown(&self) {
        if let Ok(_e) = self.entries.lock() {
            self.shutdown.store(true, Ordering::Release);
        }
    }
    fn replace_prepared(e: &mut Entries, next: Option<Prepared>) -> Result<(), String> {
        if let Some(v) = e.stage.as_mut() {
            let retained = next.as_ref().is_some_and(|p| {
                let view = p.proposal.view();
                p.scope == v.request.scope
                    && view.preview_id == v.request.preview_id
                    && view.reference == v.request.reference
            });
            let retry = !v.in_flight && v.receipt.is_none() && v.verified_absent && retained;
            if retained != v.preview_retained || retry != v.retry_available {
                let revision = v
                    .revision
                    .checked_add(1)
                    .filter(|n| *n <= MAX_SAFE)
                    .ok_or(FAILED)?;
                v.revision = revision;
                v.preview_retained = retained;
                v.retry_available = retry;
            }
        }
        e.prepared = next;
        Ok(())
    }
    fn unresolved(e: &Entries) -> bool {
        e.stage
            .as_ref()
            .is_some_and(|v| v.in_flight || (v.receipt.is_none() && !v.verified_absent))
    }
    fn reserve(&self, read_id: Uuid, stamp: (Uuid, u64)) -> Result<LearningReadToken, String> {
        if read_id.is_nil() || stamp.0.is_nil() || stamp.1 == 0 || stamp.1 > MAX_SAFE {
            return Err(FAILED.into());
        }
        let mut e = self.entries.lock().map_err(|_| FAILED)?;
        if self.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        if let Some(t) = &e.reservation {
            if t.read_id == read_id && t.core_instance == stamp.0 && t.core_generation == stamp.1 {
                return Ok(t.clone());
            }
        }
        if self.busy.load(Ordering::Acquire) {
            return Err(BUSY.into());
        }
        let ticket = e
            .ticket
            .checked_add(1)
            .filter(|n| *n <= MAX_SAFE)
            .ok_or(FAILED)?;
        if let Some(old) = e.read.take() {
            // Only a completed worker may be replaced. An unused reservation
            // never produces a completion or cancellation tombstone.
            if old.in_flight {
                return Err(BUSY.into());
            }
            if e.retired.len() == TOMBSTONES {
                e.retired.pop_front();
            }
            e.retired.push_back(old.identity);
        }
        let t = LearningReadToken {
            broker_instance: self.instance,
            core_instance: stamp.0,
            core_generation: stamp.1,
            ticket,
            read_id,
        };
        e.ticket = ticket;
        e.reservation = Some(t.clone());
        Ok(t)
    }
    fn reservation(
        &self,
        r: &LearningReservationRequest,
        stamp: (Uuid, u64),
    ) -> Result<Option<LearningReadToken>, String> {
        let e = self.entries.lock().map_err(|_| FAILED)?;
        Ok(e.reservation
            .as_ref()
            .filter(|t| {
                t.read_id == r.read_id && t.core_instance == stamp.0 && t.core_generation == stamp.1
            })
            .cloned())
    }
    fn identity_ok(&self, r: &LearningReadIdentity) -> Result<(), String> {
        checked_bound(r, 4096)?;
        if r.token.broker_instance != self.instance
            || r.token.ticket == 0
            || r.token.ticket > MAX_SAFE
            || r.token.read_id.is_nil()
            || r.token.core_instance.is_nil()
            || r.token.core_generation == 0
            || r.token.core_generation > MAX_SAFE
            || !hash(&r.request_digest)
        {
            return Err(FAILED.into());
        }
        Ok(())
    }
    fn read_status(&self, r: &LearningReadIdentity) -> Result<Option<LearningReadView>, String> {
        self.identity_ok(r)?;
        let e = self.entries.lock().map_err(|_| FAILED)?;
        Self::status_in(&e, r)
    }
    fn status_in(
        e: &Entries,
        r: &LearningReadIdentity,
    ) -> Result<Option<LearningReadView>, String> {
        if let Some(v) = &e.read {
            if v.identity.token == r.token {
                if &v.identity != r {
                    return Err(FAILED.into());
                }
                return Ok(Some(v.clone()));
            }
        }
        if let Some(old) = e.retired.iter().find(|old| old.token == r.token) {
            if old != r {
                return Err(FAILED.into());
            }
            return Ok(Some(LearningReadView {
                identity: r.clone(),
                revision: 3,
                phase: LearningReadPhase::Retired,
                in_flight: false,
                result: None,
                error_code: Some("unavailable"),
            }));
        }
        Ok(None)
    }
    fn begin_read(self: &Arc<Self>, r: &LearningReadIdentity) -> Result<ReadStart, String> {
        self.identity_ok(r)?;
        let mut e = self.entries.lock().map_err(|_| FAILED)?;
        if let Some(v) = Self::status_in(&e, r)? {
            return Ok(ReadStart::Cached(Box::new(v)));
        }
        if self.shutdown.load(Ordering::Acquire) || e.reservation.as_ref() != Some(&r.token) {
            return Err(FAILED.into());
        }
        if r.kind != LearningReadKind::Data && Self::unresolved(&e) {
            return Err(BUSY.into());
        }
        let permit = Permit::acquire(&self.busy)?;
        e.read = Some(LearningReadView {
            identity: r.clone(),
            revision: 1,
            phase: LearningReadPhase::Running,
            in_flight: true,
            result: None,
            error_code: None,
        });
        Ok(ReadStart::Work(Work {
            broker: Arc::clone(self),
            identity: WorkIdentity::Read(r.clone()),
            _permit: permit,
            held: None,
            finished: false,
        }))
    }
    fn operation(&self, r: &StageLearningRequest) -> Result<Option<LearningStageView>, String> {
        validate_stage(r)?;
        let e = self.entries.lock().map_err(|_| FAILED)?;
        match e
            .stage
            .as_ref()
            .filter(|v| v.request.command_id == r.command_id)
        {
            Some(v) if &v.request != r => Err(FAILED.into()),
            v => Ok(v.cloned()),
        }
    }
    fn begin_stage(self: &Arc<Self>, r: &StageLearningRequest) -> Result<StageStart, String> {
        validate_stage(r)?;
        let mut e = self.entries.lock().map_err(|_| FAILED)?;
        if let Some(v) = &e.stage {
            if v.request.command_id == r.command_id {
                if &v.request != r {
                    return Err(FAILED.into());
                }
                if v.in_flight || v.receipt.is_some() {
                    return Ok(StageStart::Cached(Box::new(v.clone())));
                }
                if !v.retry_available {
                    return Err(FAILED.into());
                }
            } else if Self::unresolved(&e) {
                return Err(BUSY.into());
            }
        }
        if self.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        let p = e
            .prepared
            .as_ref()
            .filter(|p| p.proposal.view().preview_id == r.preview_id);
        if let Some(p) = p {
            let v = p.proposal.view();
            if p.scope != r.scope || v.reference != r.reference {
                return Err(FAILED.into());
            }
        }
        let preview_retained = p.is_some();
        let permit = Permit::acquire(&self.busy)?;
        let revision = e
            .stage
            .as_ref()
            .filter(|v| v.request.command_id == r.command_id)
            .map_or(Ok(1), |v| {
                v.revision
                    .checked_add(1)
                    .filter(|n| *n < MAX_SAFE - 8)
                    .ok_or(FAILED)
            })?;
        let epoch = e.stage_epoch.checked_add(1).ok_or(FAILED)?;
        e.stage_epoch = epoch;
        e.stage = Some(LearningStageView {
            request: r.clone(),
            revision,
            phase: LearningStagePhase::Saving,
            in_flight: true,
            worker_entered: false,
            preview_retained,
            retry_available: false,
            verified_absent: false,
            receipt: None,
        });
        Ok(StageStart::Work(Work {
            broker: Arc::clone(self),
            identity: WorkIdentity::Stage(r.command_id, epoch),
            _permit: permit,
            held: None,
            finished: false,
        }))
    }
    fn lookup_sample(&self, r: &StageLearningRequest) -> Result<LookupSample, String> {
        validate_stage(r)?;
        let e = self.entries.lock().map_err(|_| FAILED)?;
        let operation = e
            .stage
            .as_ref()
            .filter(|v| v.request.command_id == r.command_id)
            .cloned();
        if operation.as_ref().is_some_and(|v| v.request != *r) {
            return Err(FAILED.into());
        }
        Ok(LookupSample {
            epoch: e.stage_epoch,
            operation,
        })
    }
    fn reconcile(
        &self,
        r: &StageLearningRequest,
        before: &LookupSample,
        receipt: Option<LearningReceipt>,
    ) -> Result<LearningStageLookup, String> {
        if let Some(v) = &receipt {
            validate_receipt(v, r)?;
        }
        let mut e = self.entries.lock().map_err(|_| FAILED)?;
        let current = e
            .stage
            .as_ref()
            .filter(|v| v.request.command_id == r.command_id)
            .cloned();
        if e.stage_epoch != before.epoch || current != before.operation {
            return Err(FAILED.into());
        }
        if current
            .as_ref()
            .is_some_and(|v| v.request != *r || v.receipt.is_some() && receipt.is_none())
        {
            return Err(FAILED.into());
        }
        if let Some(v) = e
            .stage
            .as_mut()
            .filter(|v| v.request.command_id == r.command_id && !v.in_flight)
        {
            if let Some(ack) = &receipt {
                if let Some(old) = &v.receipt {
                    let mut a = old.clone();
                    let mut b = ack.clone();
                    a.duplicate = false;
                    b.duplicate = false;
                    if a != b {
                        return Err(FAILED.into());
                    }
                }
                if v.receipt.is_none() {
                    v.revision += 1;
                    v.phase = LearningStagePhase::Saved;
                    v.verified_absent = false;
                    v.receipt = Some(ack.clone());
                    v.retry_available = false;
                }
            } else if !v.verified_absent {
                v.revision += 1;
                v.verified_absent = true;
                v.retry_available = v.preview_retained && v.verified_absent;
            }
        }
        if e.stage.as_ref().is_some_and(|v| {
            v.request.command_id == r.command_id && !v.in_flight && v.receipt.is_some()
        }) {
            e.prepared = None;
            if let Some(v) = e.stage.as_mut() {
                v.preview_retained = false;
            }
        }
        let out = LearningStageLookup {
            request: r.clone(),
            operation: e
                .stage
                .as_ref()
                .filter(|v| v.request.command_id == r.command_id)
                .cloned(),
            receipt,
        };
        checked_bound(&out, OUTPUT_BYTES)?;
        Ok(out)
    }
}
enum ReadStart {
    Cached(Box<LearningReadView>),
    Work(Work),
}
enum StageStart {
    Cached(Box<LearningStageView>),
    Work(Work),
}
enum WorkIdentity {
    Read(LearningReadIdentity),
    Stage(Uuid, u64),
}
struct Work {
    broker: Arc<LearningBroker>,
    identity: WorkIdentity,
    _permit: Permit,
    held: Option<Held>,
    finished: bool,
}
impl Work {
    fn enter(&self) -> Result<(), String> {
        let mut e = self.broker.entries.lock().map_err(|_| FAILED)?;
        if self.broker.shutdown.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        match &self.identity {
            WorkIdentity::Read(r) => {
                if e.read
                    .as_ref()
                    .is_none_or(|v| v.identity != *r || !v.in_flight)
                    || !self.held.as_ref().is_some_and(|h| h.matches(&r.token))
                {
                    return Err(FAILED.into());
                }
            }
            WorkIdentity::Stage(id, epoch) => {
                if e.stage_epoch != *epoch {
                    return Err(FAILED.into());
                }
                let v = e.stage.as_mut().ok_or(FAILED)?;
                if v.request.command_id != *id || !v.in_flight || v.worker_entered {
                    return Err(FAILED.into());
                }
                v.worker_entered = true;
                v.revision += 1;
            }
        }
        Ok(())
    }
    fn read(
        mut self,
        result: Result<LearningReadResult, String>,
    ) -> Result<LearningReadView, String> {
        let WorkIdentity::Read(r) = &self.identity else {
            return Err(FAILED.into());
        };
        let mut e = self.broker.entries.lock().map_err(|_| FAILED)?;
        let v = e.read.as_mut().ok_or(FAILED)?;
        if v.identity != *r || !v.in_flight {
            return Err(FAILED.into());
        }
        v.revision = 2;
        v.in_flight = false;
        match result {
            Ok(out) if checked_bound(&out, OUTPUT_BYTES - 8192).is_ok() => {
                v.phase = LearningReadPhase::Complete;
                v.result = Some(out);
            }
            _ => {
                v.phase = LearningReadPhase::Failed;
                v.error_code = Some("unavailable");
            }
        }
        self.finished = true;
        Ok(v.clone())
    }
    fn stage(
        mut self,
        result: Result<LearningReceipt, String>,
    ) -> Result<LearningStageView, String> {
        let WorkIdentity::Stage(id, epoch) = &self.identity else {
            return Err(FAILED.into());
        };
        let (id, epoch) = (*id, *epoch);
        let result = result.and_then(|r| {
            let e = self.broker.entries.lock().map_err(|_| FAILED)?;
            let v = e.stage.as_ref().ok_or(FAILED)?;
            validate_receipt(&r, &v.request)?;
            Ok(r)
        });
        let mut e = self.broker.entries.lock().map_err(|_| FAILED)?;
        if e.stage_epoch != epoch {
            return Err(FAILED.into());
        }
        let v = e.stage.as_mut().ok_or(FAILED)?;
        if v.request.command_id != id || !v.in_flight {
            return Err(FAILED.into());
        }
        v.revision += 1;
        v.in_flight = false;
        match result {
            Ok(r) => {
                v.phase = LearningStagePhase::Saved;
                v.receipt = Some(r);
                v.preview_retained = false;
                v.retry_available = false;
            }
            Err(_) => {
                v.phase = if v.worker_entered {
                    LearningStagePhase::Unconfirmed
                } else {
                    LearningStagePhase::NotEntered
                };
                v.verified_absent = !v.worker_entered;
                v.retry_available = v.preview_retained && v.verified_absent;
            }
        }
        let out = v.clone();
        if out.receipt.is_some() {
            e.prepared = None;
        }
        self.finished = true;
        Ok(out)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if let Ok(mut e) = self.broker.entries.lock() {
            match &self.identity {
                WorkIdentity::Read(r) => {
                    if let Some(v) = e.read.as_mut().filter(|v| v.identity == *r && v.in_flight) {
                        v.revision = 2;
                        v.in_flight = false;
                        v.phase = LearningReadPhase::Failed;
                        v.error_code = Some("unavailable");
                    }
                }
                WorkIdentity::Stage(id, epoch) => {
                    if e.stage_epoch == *epoch {
                        if let Some(v) = e
                            .stage
                            .as_mut()
                            .filter(|v| v.request.command_id == *id && v.in_flight)
                        {
                            v.revision += 1;
                            v.in_flight = false;
                            v.phase = if v.worker_entered {
                                LearningStagePhase::Unconfirmed
                            } else {
                                LearningStagePhase::NotEntered
                            };
                            v.verified_absent = !v.worker_entered;
                            v.retry_available = v.preview_retained && v.verified_absent;
                        }
                    }
                }
            }
        }
    }
}
fn perform_data(h: &Held, q: &LearningDataQuery) -> Result<LearningReadResult, String> {
    Ok(match q {
        LearningDataQuery::SourcesHistory(r) => LearningReadResult::SourcesHistory(Box::new(core(
            h.service.get_project_history(&h.session, r),
        )?)),
        LearningDataQuery::SourceSections(r) => LearningReadResult::SourceSections(Box::new(core(
            h.service.read_project_history(&h.session, r, &h.blobs),
        )?)),
        LearningDataQuery::SourcesSkills(r) => {
            LearningReadResult::SourcesSkills(Box::new(core(h.service.skills().list(
                &h.session,
                &r.scope,
                r.expected_registry_revision,
                r.after,
                r.limit,
            ))?))
        }
        LearningDataQuery::List(r) => LearningReadResult::List(Box::new(core(
            h.service
                .learning()
                .list(&h.session, r.project_id, r.cursor.as_deref(), r.limit),
        )?)),
        LearningDataQuery::History(r) => {
            LearningReadResult::History(Box::new(core(h.service.learning().history(
                &h.session,
                r.project_id,
                r.proposal_id,
                r.before,
                r.limit,
            ))?))
        }
        LearningDataQuery::Inspect(r) => LearningReadResult::Inspect(Box::new(core(
            h.service.learning().inspect(&h.session, r, &h.blobs),
        )?)),
    })
}
fn stamp(state: &DesktopState) -> Result<(Uuid, u64), String> {
    let runtime = state.startup.runtime()?;
    let r = runtime.lock().map_err(|_| FAILED)?;
    Ok((
        r.execution_session.instance(),
        r.execution_session.generation(),
    ))
}
fn current_identity(state: &DesktopState, r: &LearningReadIdentity) -> Result<(), String> {
    let s = stamp(state)?;
    if (r.token.core_instance, r.token.core_generation) != s {
        return Err(FAILED.into());
    }
    Ok(())
}
#[tauri::command]
pub(crate) fn reserve_learning_read(
    state: State<'_, DesktopState>,
    request: LearningReservationRequest,
) -> Result<LearningReadToken, String> {
    state
        .skills
        .learning
        .reserve(request.read_id, stamp(&state)?)
}
#[tauri::command]
pub(crate) fn get_learning_read_reservation(
    state: State<'_, DesktopState>,
    request: LearningReservationRequest,
) -> Result<Option<LearningReadToken>, String> {
    state.skills.learning.reservation(&request, stamp(&state)?)
}
#[tauri::command]
pub(crate) fn get_learning_read_status(
    state: State<'_, DesktopState>,
    request: LearningReadIdentity,
) -> Result<Option<LearningReadView>, String> {
    current_identity(&state, &request)?;
    state.skills.learning.read_status(&request)
}
#[tauri::command]
pub(crate) fn get_learning_stage_status(
    state: State<'_, DesktopState>,
    request: StageLearningRequest,
) -> Result<Option<LearningStageView>, String> {
    state.skills.learning.operation(&request)
}
async fn read_work(
    state: State<'_, DesktopState>,
    identity: LearningReadIdentity,
    operation: impl FnOnce(&Held, &LearningBroker) -> Result<LearningReadResult, String>
        + Send
        + 'static,
) -> Result<LearningReadView, String> {
    current_identity(&state, &identity)?;
    let mut work = match state.skills.learning.begin_read(&identity)? {
        ReadStart::Cached(v) => return Ok(*v),
        ReadStart::Work(w) => w,
    };
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let r = runtime.lock().map_err(|_| FAILED)?;
            work.held = Some(Held {
                service: Arc::clone(&r.service),
                session: Arc::clone(&r.execution_session),
                blobs: Arc::clone(&r.blobs),
                _app_lock: r._application_lock.try_clone().map_err(|_| FAILED)?,
            });
            drop(r);
            work.enter()?;
            operation(work.held.as_ref().ok_or(FAILED)?, &work.broker)
        })();
        work.read(result)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
#[tauri::command]
pub(crate) async fn preview_learning_bundle(
    state: State<'_, DesktopState>,
    request: LearningBundleRequest,
) -> Result<LearningReadView, String> {
    if request.identity.kind != LearningReadKind::Bundle
        || request.content.is_empty()
        || request.content.len() > PORTABLE_BYTES
        || !hash(&request.input_hash)
        || digest(&(&request.scope, &request.input_hash))? != request.identity.request_digest
    {
        return Err(FAILED.into());
    }
    read_work(state, request.identity, move |h, b| {
        if format!("{:x}", Sha256::digest(request.content.as_bytes())) != request.input_hash {
            return Err(FAILED.into());
        }
        let p = core(h.service.skills().preview_import(
            &h.session,
            &request.scope,
            request.content.as_bytes(),
        ))?;
        let v = p.view();
        checked_bound(&v, OUTPUT_BYTES - 8192)?;
        let mut e = b.entries.lock().map_err(|_| FAILED)?;
        LearningBroker::replace_prepared(&mut e, None)?;
        e.bundle = Some(Arc::new(p));
        Ok(LearningReadResult::Bundle(Box::new(v)))
    })
    .await
}
#[tauri::command]
pub(crate) async fn prepare_learning_proposal(
    state: State<'_, DesktopState>,
    request: LearningPrepareRequest,
) -> Result<LearningReadView, String> {
    if request.identity.kind != LearningReadKind::Prepare
        || digest(&(&request.draft, &request.bundle_preview_id))? != request.identity.request_digest
    {
        return Err(FAILED.into());
    }
    read_work(state, request.identity, move |h, b| {
        let bundle = {
            let e = b.entries.lock().map_err(|_| FAILED)?;
            match request.bundle_preview_id {
                Some(id) => Some(Arc::clone(
                    e.bundle
                        .as_ref()
                        .filter(|p| p.view().preview_id == id)
                        .ok_or(FAILED)?,
                )),
                None => None,
            }
        };
        let p = core(h.service.learning().prepare_user(
            &h.session,
            &request.draft,
            bundle.as_deref(),
            &h.blobs,
        ))?;
        let v = p.view();
        checked_bound(&v, OUTPUT_BYTES - 8192)?;
        let mut e = b.entries.lock().map_err(|_| FAILED)?;
        LearningBroker::replace_prepared(
            &mut e,
            Some(Prepared {
                scope: request.draft.scope,
                proposal: Arc::new(p),
            }),
        )?;
        e.bundle = None;
        Ok(LearningReadResult::Prepare(Box::new(v)))
    })
    .await
}
#[tauri::command]
pub(crate) async fn read_learning_data(
    state: State<'_, DesktopState>,
    request: LearningDataRequest,
) -> Result<LearningReadView, String> {
    if request.identity.kind != LearningReadKind::Data
        || digest(&request.query)? != request.identity.request_digest
    {
        return Err(FAILED.into());
    }
    read_work(state, request.identity, move |h, _| {
        perform_data(h, &request.query)
    })
    .await
}
#[tauri::command]
pub(crate) async fn stage_learning_proposal(
    state: State<'_, DesktopState>,
    request: StageLearningRequest,
) -> Result<LearningStageView, String> {
    let mut work = match state.skills.learning.begin_stage(&request)? {
        StageStart::Cached(v) => return Ok(*v),
        StageStart::Work(w) => w,
    };
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let r = runtime.lock().map_err(|_| FAILED)?;
            work.held = Some(Held {
                service: Arc::clone(&r.service),
                session: Arc::clone(&r.execution_session),
                blobs: Arc::clone(&r.blobs),
                _app_lock: r._application_lock.try_clone().map_err(|_| FAILED)?,
            });
            drop(r);
            let prepared = {
                let e = work.broker.entries.lock().map_err(|_| FAILED)?;
                e.prepared
                    .as_ref()
                    .filter(|p| p.proposal.view().preview_id == request.preview_id)
                    .map(|p| Arc::clone(&p.proposal))
            };
            work.enter()?;
            let h = work.held.as_ref().ok_or(FAILED)?;
            core(h.service.learning().stage_user(
                &h.session,
                &request,
                prepared.as_deref(),
                &h.blobs,
            ))
        })();
        work.stage(result)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
#[tauri::command]
pub(crate) async fn get_learning_stage_lookup(
    state: State<'_, DesktopState>,
    request: StageLearningRequest,
) -> Result<LearningStageLookup, String> {
    validate_stage(&request)?;
    let broker = Arc::clone(&state.skills.learning);
    let permit = Permit::acquire(&broker.lookup_busy)?;
    let before = broker.lookup_sample(&request)?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let r = runtime.lock().map_err(|_| FAILED)?;
        let h = Held {
            service: Arc::clone(&r.service),
            session: Arc::clone(&r.execution_session),
            blobs: Arc::clone(&r.blobs),
            _app_lock: r._application_lock.try_clone().map_err(|_| FAILED)?,
        };
        drop(r);
        let receipt = core(h.service.learning().receipt(&h.session, &request))?;
        broker.reconcile(&request, &before, receipt)
    })
    .await
    .map_err(|_| FAILED.to_string())?
}
#[cfg(test)]
#[path = "learning_hub_tests.rs"]
mod tests;
