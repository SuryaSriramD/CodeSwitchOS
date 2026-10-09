//! Bounded native probe ownership independent from UI navigation and history reads.
use codeswitch_orchestrator::{
    execution::CoreSession,
    runtime_evidence::{
        InspectCodexRuntimeRequest, InspectionCompletion, InspectionPreparation, InspectionState,
        RuntimeInspectionRecord,
    },
    service::CoordinatorService,
};
use codeswitch_providers::connection::inspection::{inspect_codex_runtime, CodexRuntimeInspection};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

#[derive(Default)]
pub struct RuntimeInspectionBroker {
    busy: AtomicBool,
    // Bounded retained results survive navigation and transient commit failure.
    // Process loss leaves the persisted intent interrupted; it never re-probes.
    retained: Mutex<BTreeMap<uuid::Uuid, Arc<InspectionCompletion>>>,
}
struct BusyGuard<'a>(&'a AtomicBool);
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl RuntimeInspectionBroker {
    /// Only the registered original native task calls the provider probe.
    pub(crate) fn inspect_guarded(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<RuntimeInspectionRecord, String> {
        self.inspect_checked(service, session, request, check, || {
            inspect_codex_runtime().ok()
        })
    }
    #[cfg(test)]
    pub(crate) fn inspect_with(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
        probe: impl FnOnce() -> Option<CodexRuntimeInspection>,
    ) -> Result<RuntimeInspectionRecord, String> {
        self.inspect_checked(service, session, request, || Ok(()), probe)
    }
    pub(crate) fn recover_original(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<RuntimeInspectionRecord, String> {
        check()?;
        let existing = service
            .runtime_evidence()
            .get(session, request)
            .map_err(|_| "Saved runtime inspection is unavailable.")?;
        if let Some(record) = existing
            .as_ref()
            .filter(|r| r.state != InspectionState::Pending)
        {
            check()?;
            return Ok(record.clone());
        }
        let completion = self
            .retained
            .lock()
            .map_err(|_| "Runtime inspection owner is unavailable.")?
            .get(&request.command_id)
            .cloned();
        let Some(completion) = completion else {
            check()?;
            return existing.ok_or_else(|| {
                "The original inspection has no saved result; it cannot be started again.".into()
            });
        };
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "The original inspection is still in progress.")?;
        let _busy = BusyGuard(&self.busy);
        check()?;
        let result = self.persist(service, session, request, &completion)?;
        check()?;
        Ok(result)
    }
    fn inspect_checked(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
        check: impl Fn() -> Result<(), String>,
        probe: impl FnOnce() -> Option<CodexRuntimeInspection>,
    ) -> Result<RuntimeInspectionRecord, String> {
        check()?;
        let evidence = service.runtime_evidence();
        let existing = evidence
            .get(session, request)
            .map_err(|_| "Saved runtime inspection is unavailable.")?;
        let retained = {
            let mut retained = self
                .retained
                .lock()
                .map_err(|_| "Runtime inspection owner is unavailable.")?;
            if let Some(record) = &existing {
                if record.state != InspectionState::Pending {
                    retained.remove(&request.command_id);
                    return Ok(record.clone());
                }
            }
            retained.get(&request.command_id).cloned()
        };
        if retained.is_none() {
            if let Some(record) = existing {
                return Ok(record);
            }
        }
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Another runtime inspection is in progress. Retry this same request.")?;
        let _busy = BusyGuard(&self.busy);
        if let Some(completion) = retained {
            return self.persist(service, session, request, &completion);
        }
        if self
            .retained
            .lock()
            .map_err(|_| "Runtime inspection owner is unavailable.")?
            .len()
            >= 16
        {
            return Err("Inspection result retention is full. Retry the existing inspection requests first.".into());
        }
        match evidence.prepare(session, request).map_err(|_| {
            "Runtime inspection could not be prepared. Check or retry this exact request."
        })? {
            InspectionPreparation::Existing(record) => Ok(*record),
            InspectionPreparation::Start(ticket) => {
                check()?;
                let report =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(probe)).unwrap_or(None);
                let completion = ticket
                    .finish(report)
                    .map_err(|_| "Runtime inspection returned incompatible evidence.")?;
                let completion = Arc::new(completion);
                self.retained
                    .lock()
                    .map_err(|_| "Runtime inspection owner is unavailable.")?
                    .insert(request.command_id, Arc::clone(&completion));
                check()?;
                let result = self.persist(service, session, request, &completion)?;
                check()?;
                Ok(result)
            }
        }
    }
    fn persist(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        request: &InspectCodexRuntimeRequest,
        completion: &InspectionCompletion,
    ) -> Result<RuntimeInspectionRecord, String> {
        let evidence = service.runtime_evidence();
        let record=evidence.commit(session,completion).or_else(|_|evidence.commit(session,completion))
            .map_err(|_|"Runtime inspection result could not be saved. Retry this exact request to save the retained result without repeating its probe.".to_string())?;
        self.retained
            .lock()
            .map_err(|_| "Saved inspection is available; its owner cleanup reply was interrupted.")?
            .remove(&request.command_id);
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::runtime_evidence::InspectionState;
    #[test]
    fn failed_commit_retains_exact_result_for_retry_without_probe() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inspection.db");
        let service =
            CoordinatorService::new(codeswitch_storage::Store::open(&path, &[68; 32]).unwrap());
        let competing = codeswitch_storage::Store::open(&path, &[68; 32]).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let broker = RuntimeInspectionBroker::default();
        let request = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        let mut held = None;
        assert!(broker
            .inspect_with(&service, &session, &request, || {
                held = Some(competing.dispatch_guard().unwrap());
                None
            })
            .is_err());
        assert_eq!(broker.retained.lock().unwrap().len(), 1);
        assert_eq!(
            service
                .runtime_evidence()
                .get(&session, &request)
                .unwrap()
                .unwrap()
                .state,
            InspectionState::Pending
        );
        drop(held);
        let result = broker
            .inspect_with(&service, &session, &request, || panic!("must not re-probe"))
            .unwrap();
        assert_eq!(result.state, InspectionState::Failed);
        assert!(broker.retained.lock().unwrap().is_empty());
        assert_eq!(result.sources.len(), 2);
    }
    #[test]
    fn original_recovery_is_no_probe_and_retains_missing_or_pending_identity() {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            codeswitch_storage::Store::open(dir.path().join("inspection.db"), &[65; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let broker = RuntimeInspectionBroker::default();
        let request = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        assert!(broker
            .recover_original(&service, &session, &request, || Ok(()))
            .is_err());
        assert!(service
            .runtime_evidence()
            .get(&session, &request)
            .unwrap()
            .is_none());
        drop(
            service
                .runtime_evidence()
                .prepare(&session, &request)
                .unwrap(),
        );
        let pending = broker
            .recover_original(&service, &session, &request, || Ok(()))
            .unwrap();
        assert_eq!(pending.state, InspectionState::Pending);
        assert!(broker.retained.lock().unwrap().is_empty());
        assert_eq!(pending.sources.len(), 1);
    }
    #[test]
    fn no_probe_recovery_commits_only_the_original_retained_completion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inspection.db");
        let service =
            CoordinatorService::new(codeswitch_storage::Store::open(&path, &[64; 32]).unwrap());
        let competing = codeswitch_storage::Store::open(&path, &[64; 32]).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        let broker = RuntimeInspectionBroker::default();
        let request = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        let mut held = None;
        assert!(broker
            .inspect_with(&service, &session, &request, || {
                held = Some(competing.dispatch_guard().unwrap());
                None
            })
            .is_err());
        assert_eq!(broker.retained.lock().unwrap().len(), 1);
        drop(held);
        let record = broker
            .recover_original(&service, &session, &request, || Ok(()))
            .unwrap();
        assert_eq!(record.command_id, request.command_id);
        assert_eq!(record.state, InspectionState::Failed);
        assert_eq!(record.sources.len(), 2);
        assert!(broker.retained.lock().unwrap().is_empty());
        let duplicate = broker
            .recover_original(&service, &session, &request, || Ok(()))
            .unwrap();
        assert_eq!(
            serde_json::to_value(record).unwrap(),
            serde_json::to_value(duplicate).unwrap()
        );
    }
    #[test]
    fn duplicate_and_panicked_probe_restore_history_without_reprobe() {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            codeswitch_storage::Store::open(dir.path().join("inspection.db"), &[66; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let broker = RuntimeInspectionBroker::default();
        let request = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        let result = broker
            .inspect_with(&service, &session, &request, || {
                panic!("fixture probe panic")
            })
            .unwrap();
        assert_eq!(result.state, InspectionState::Failed);
        let duplicate = broker
            .inspect_with(&service, &session, &request, || panic!("must never run"))
            .unwrap();
        assert_eq!(duplicate.command_id, result.command_id);
        assert!(!broker.busy.load(Ordering::Acquire));
    }
    #[test]
    fn busy_probe_leaves_history_readable_and_rejects_new_probe_before_intent() {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            codeswitch_storage::Store::open(dir.path().join("inspection.db"), &[67; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        let broker = RuntimeInspectionBroker::default();
        let request = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        let other = InspectCodexRuntimeRequest {
            command_id: uuid::Uuid::new_v4(),
        };
        broker
            .inspect_with(&service, &session, &request, || {
                assert!(broker
                    .inspect_with(&service, &session, &other, || panic!("must not run"))
                    .is_err());
                assert!(service
                    .runtime_evidence()
                    .get(&session, &other)
                    .unwrap()
                    .is_none());
                assert_eq!(
                    service
                        .runtime_evidence()
                        .get(&session, &request)
                        .unwrap()
                        .unwrap()
                        .state,
                    InspectionState::Pending
                );
                None
            })
            .unwrap();
    }
}
