//! One native bounded current-record inspection. Saved qualification metadata
//! and progress can never recreate this owner or authorize a provider process.
use super::*;
use codeswitch_storage::{
    NativeNamespaceCurrent, NativeNamespaceCurrentProgress, NativeNamespaceSelection,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub struct QualificationCurrentInspection {
    core_instance: Uuid,
    core_generation: u64,
    core_revision: u64,
    record: QualificationRecord,
    owner: NativeNamespaceCurrent,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    interrupted: bool,
    consumed: bool,
}
impl QualificationCurrentInspection {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        let mut progress = self.owner.progress();
        progress.interrupted |= self.interrupted || self.consumed;
        progress.complete &= !progress.interrupted;
        progress
    }
    fn live(&self) -> Result<()> {
        if self.interrupted
            || self.consumed
            || self.stop.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
        {
            return Err(denied("Original qualification inspection is unavailable"));
        }
        Ok(())
    }
}
fn selection(record: &QualificationRecord) -> NativeNamespaceSelection {
    NativeNamespaceSelection::NativeQualification {
        project: record.binding.project_id,
        qualification: record.id,
    }
}
impl QualificationService<'_> {
    /// Already-gated positive readers reuse only native completed currentness.
    /// Neither an intact historical original nor a public head warms the cache.
    pub(super) fn current_record_matches(&self, record: &QualificationRecord) -> Result<bool> {
        let current = self
            .store
            .read_native_namespace_current(selection(record))
            .map_err(persist)?;
        Ok(current.is_some_and(|current| {
            current.revision == record.revision
                && value(record).is_ok_and(|expected| current.value == expected)
        }))
    }
    pub fn prepare_current_inspection(
        &self,
        session: &CoreSession,
        id: Uuid,
        stop: Arc<AtomicBool>,
    ) -> Result<QualificationCurrentInspection> {
        let deadline = Instant::now() + Duration::from_secs(120);
        if stop.load(Ordering::Acquire) {
            return Err(denied("Qualification inspection stopped"));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = self.current(session)?;
        let (record, sources) = self.read_record(id)?.ok_or_else(invalid)?;
        if sources
            .iter()
            .any(|source| !source.project_ownership_authenticated)
        {
            return Err(denied("Historical qualification ownership is unproven"));
        }
        let owner = self
            .store
            .prepare_native_namespace_current_with_dispatch(&gate, selection(&record))
            .map_err(persist)?
            .ok_or_else(invalid)?;
        if stop.load(Ordering::Acquire)
            || Instant::now() >= deadline
            || self.current(session)? != core
        {
            return Err(denied("Qualification inspection source changed or stopped"));
        }
        Ok(QualificationCurrentInspection {
            core_instance: session.instance(),
            core_generation: session.generation(),
            core_revision: core.expected_revision,
            record,
            owner,
            stop,
            deadline,
            interrupted: false,
            consumed: false,
        })
    }
    fn inspection_core(
        &self,
        session: &CoreSession,
        owner: &QualificationCurrentInspection,
    ) -> Result<()> {
        if owner.core_instance != session.instance()
            || owner.core_generation != session.generation()
            || owner.core_revision != self.current(session)?.expected_revision
        {
            return Err(denied("Qualification inspection belongs to a changed Core"));
        }
        Ok(())
    }
    /// At most one existing bounded native source page. No dispatch, Store,
    /// activity, reply, or runtime lock is retained by this owner between calls.
    pub fn advance_current_inspection(
        &self,
        session: &CoreSession,
        owner: &mut QualificationCurrentInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        owner.interrupted = true;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.inspection_core(session, owner)?;
        let progress = self
            .store
            .advance_native_namespace_current_with_dispatch(&gate, &mut owner.owner)
            .map_err(persist)?;
        self.inspection_core(session, owner)?;
        if owner.stop.load(Ordering::Acquire) || Instant::now() >= owner.deadline {
            return Err(denied("Qualification inspection stopped"));
        }
        owner.interrupted = false;
        Ok(progress)
    }
    /// Consumes this inspection once; readiness still requires all genuine
    /// runtime gates. File-only and synthetic measurements remain ineligible.
    pub fn finish_current_inspection(
        &self,
        session: &CoreSession,
        owner: &mut QualificationCurrentInspection,
    ) -> Result<QualificationReadiness> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        if !owner.owner.progress().complete {
            return Err(denied("Qualification inspection is incomplete"));
        }
        owner.consumed = true;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.inspection_core(session, owner)?;
        let current = self
            .store
            .read_native_qualification_current_owner_with_dispatch(&gate, &owner.owner)
            .map_err(persist)?;
        if current.revision != owner.record.revision || current.value != value(&owner.record)? {
            return Err(denied("Qualification source changed"));
        }
        let (record, sources) = self.read_record(owner.record.id)?.ok_or_else(invalid)?;
        if value(&record)? != value(&owner.record)? {
            return Err(invalid());
        }
        let result = self.readiness(record, sources)?;
        if owner.stop.load(Ordering::Acquire) || Instant::now() >= owner.deadline {
            return Err(denied("Qualification inspection stopped"));
        }
        self.inspection_core(session, owner)?;
        Ok(result)
    }
}
