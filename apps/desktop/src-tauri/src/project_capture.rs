//! One capture at a time, without holding the desktop mutex during source/blob IO.
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    capture_archive::PublishedCapture,
    capture_desktop::{CaptureProjectBaselineRequest, ProjectBaselineView},
    execution::CoreSession,
    service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

pub(crate) struct ProjectCaptureJob {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    request: CaptureProjectBaselineRequest,
    state: Arc<Mutex<CaptureState>>,
    publication: Option<PublishedCapture>,
    // Retains cross-process application ownership as well as the same Store.
    _runtime: Option<Arc<Mutex<DesktopRuntime>>>,
    _resources: Option<Arc<crate::native_activity::resources::Resources>>,
    may_prepare: bool,
    _slot: CaptureSlot,
}

pub(crate) struct PendingCapture {
    request: CaptureProjectBaselineRequest,
    publication: Option<PublishedCapture>,
}

#[derive(Default)]
pub(crate) struct CaptureState {
    running: Option<CaptureProjectBaselineRequest>,
    pending: Option<PendingCapture>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectCaptureStatus {
    phase: CapturePhase,
    request: Option<CaptureProjectBaselineRequest>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CapturePhase {
    Idle,
    Running,
    RetryRequired,
}

struct CaptureSlot(Arc<AtomicBool>);

impl CaptureSlot {
    fn acquire(busy: &Arc<AtomicBool>) -> Result<Self, String> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                "A project snapshot is already running. Wait for it to finish before retrying."
                    .to_string()
            })?;
        Ok(Self(Arc::clone(busy)))
    }
}

impl Drop for CaptureSlot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl CaptureState {
    #[cfg(test)]
    pub(crate) fn clear_publication_for_test(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.publication = None;
        }
    }
    #[cfg(test)]
    pub(crate) fn has_publication_for_test(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.publication.is_some())
    }
    /// Bounded SQLCipher metadata only. Startup calls this after beginning the fresh core;
    /// authenticating the listed blobs waits for an explicit background retry.
    pub(crate) fn restore(
        service: &CoordinatorService,
        session: &CoreSession,
    ) -> Result<Self, String> {
        let request = service
            .pending_project_baselines(session)
            .map_err(|error| safe_error(&error.to_string()))?
            .into_iter()
            .next();
        Ok(Self {
            running: None,
            pending: request.map(|request| PendingCapture {
                request,
                publication: None,
            }),
        })
    }
}

impl ProjectCaptureJob {
    #[cfg(test)]
    pub fn prepare(
        runtime: Arc<Mutex<DesktopRuntime>>,
        request: CaptureProjectBaselineRequest,
    ) -> Result<Self, String> {
        let guard = runtime.lock().map_err(|_| {
            "Application state is unavailable; reopen the app to recover".to_string()
        })?;
        let slot = CaptureSlot::acquire(&guard.capture_busy)?;
        let service = Arc::clone(&guard.service);
        let session = Arc::clone(&guard.execution_session);
        let blobs = Arc::clone(&guard.blobs);
        let state = Arc::clone(&guard.capture_state);
        drop(guard);
        let publication = {
            let mut capture = state.lock().map_err(|_| recovery_error())?;
            if capture
                .pending
                .as_ref()
                .is_some_and(|previous| previous.request != request)
            {
                return Err("A previous snapshot still needs recovery. Retry its original request before starting another capture.".into());
            }
            capture.running = Some(request.clone());
            capture
                .pending
                .take()
                .and_then(|previous| previous.publication)
        };
        Ok(Self {
            service,
            session,
            blobs,
            request,
            state,
            publication,
            _runtime: Some(runtime),
            _resources: None,
            may_prepare: true,
            _slot: slot,
        })
    }

    // Only the native original task supplies these retained source owners. A
    // retry consumes the existing PublishedCapture from this exact state, or
    // reads a completed original ACK; it can never traverse/capture again.
    pub(crate) fn prepare_native(
        resources: Arc<crate::native_activity::resources::Resources>,
        state: Arc<Mutex<CaptureState>>,
        busy: &Arc<AtomicBool>,
        request: CaptureProjectBaselineRequest,
    ) -> Result<Self, String> {
        Self::from_original(resources, state, busy, request, true)
    }
    pub(crate) fn retry_native(
        resources: Arc<crate::native_activity::resources::Resources>,
        state: Arc<Mutex<CaptureState>>,
        busy: &Arc<AtomicBool>,
        request: CaptureProjectBaselineRequest,
    ) -> Result<Self, String> {
        Self::from_original(resources, state, busy, request, false)
    }
    fn from_original(
        resources: Arc<crate::native_activity::resources::Resources>,
        state: Arc<Mutex<CaptureState>>,
        busy: &Arc<AtomicBool>,
        request: CaptureProjectBaselineRequest,
        may_prepare: bool,
    ) -> Result<Self, String> {
        let slot = CaptureSlot::acquire(busy)?;
        let publication = {
            let mut capture = state.lock().map_err(|_| recovery_error())?;
            if capture
                .pending
                .as_ref()
                .is_some_and(|p| p.request != request)
                || capture.running.is_some()
            {
                return Err(recovery_error());
            }
            capture.running = Some(request.clone());
            capture.pending.take().and_then(|p| p.publication)
        };
        Ok(Self {
            service: Arc::clone(resources.service()),
            session: Arc::clone(resources.session()),
            blobs: Arc::clone(resources.blobs()),
            request,
            state,
            publication,
            _runtime: None,
            _resources: Some(resources),
            may_prepare,
            _slot: slot,
        })
    }
    #[cfg(test)]
    pub(crate) fn run_test(
        self,
        commit: impl FnOnce(
            &CoordinatorService,
            &CoreSession,
            &PublishedCapture,
            &CaptureProjectBaselineRequest,
        ) -> codeswitch_orchestrator::Result<ProjectBaselineView>,
    ) -> Result<ProjectBaselineView, String> {
        self.run_with(commit)
    }

    pub fn run(self) -> Result<ProjectBaselineView, String> {
        self.run_with(|service, session, publication, request| {
            service.commit_project_baseline(session, publication, request.expected_project_id)
        })
    }

    fn run_with(
        mut self,
        commit: impl FnOnce(
            &CoordinatorService,
            &CoreSession,
            &PublishedCapture,
            &CaptureProjectBaselineRequest,
        ) -> codeswitch_orchestrator::Result<ProjectBaselineView>,
    ) -> Result<ProjectBaselineView, String> {
        if self.publication.is_none() {
            if let Some(view) = self
                .service
                .recover_project_baseline(&self.session, &self.request)
                .map_err(|error| safe_error(&error.to_string()))?
            {
                return Ok(view);
            }
            if !self.may_prepare {
                return Err("The original snapshot outcome is unavailable. No source was captured again; recover the original request.".into());
            }
            self.publication = Some(
                self.service
                    .prepare_project_baseline(&self.session, &self.request)
                    .and_then(|preparation| preparation.publish(&self.blobs))
                    .map_err(|error| safe_error(&error.to_string()))?,
            );
        }
        let result = commit(
            &self.service,
            &self.session,
            self.publication.as_ref().expect("publication was retained"),
            &self.request,
        );
        // Unknown persistence failures retain the same capture, including a
        // failure after SQL commit but before its acknowledgment. Successful or
        // definitively fenced attempts release it; they grant no execution.
        if matches!(&result, Err(codeswitch_orchestrator::Error::Persistence(_))) {
            self.state.lock().map_err(|_| recovery_error())?.pending = Some(PendingCapture {
                request: self.request.clone(),
                publication: self.publication.take(),
            });
        } else {
            self.publication = None;
        }
        result.map_err(|error| safe_error(&error.to_string()))
    }

    pub fn status(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<ProjectCaptureStatus, String> {
        let state = Arc::clone(&runtime.lock().map_err(|_| recovery_error())?.capture_state);
        let capture = state.lock().map_err(|_| recovery_error())?;
        Ok(if let Some(request) = &capture.running {
            ProjectCaptureStatus {
                phase: CapturePhase::Running,
                request: Some(request.clone()),
            }
        } else if let Some(pending) = &capture.pending {
            ProjectCaptureStatus {
                phase: CapturePhase::RetryRequired,
                request: Some(pending.request.clone()),
            }
        } else {
            ProjectCaptureStatus {
                phase: CapturePhase::Idle,
                request: None,
            }
        })
    }
}

impl Drop for ProjectCaptureJob {
    fn drop(&mut self) {
        // No capture-state lock is held during filesystem, blob or database IO.
        // Renderer navigation cannot remove the job's runtime/app-lock owner.
        let restored = if self.publication.is_none() {
            Some(CaptureState::restore(&self.service, &self.session))
        } else {
            None
        };
        if let Ok(mut capture) = self.state.lock() {
            // A dropped queued retry or panic during commit must not discard
            // the publication whose outcome may still be uncertain.
            if let Some(publication) = self.publication.take() {
                capture.pending = Some(PendingCapture {
                    request: self.request.clone(),
                    publication: Some(publication),
                });
            } else if let Some(restored) = restored.filter(|_| capture.pending.is_none()) {
                match restored {
                    Ok(restored) => capture.pending = restored.pending,
                    Err(_) => {
                        capture.pending = Some(PendingCapture {
                            request: self.request.clone(),
                            publication: None,
                        })
                    }
                }
            }
            capture.running = None;
        }
    }
}

fn recovery_error() -> String {
    "Project snapshot recovery is unavailable; reopen the app to recover".into()
}

pub(crate) fn safe_error(error: &str) -> String {
    let redacted = codeswitch_storage::redact_value(&serde_json::Value::String(error.into()));
    redacted
        .as_str()
        .unwrap_or("Project snapshot could not complete")
        .chars()
        .filter(|character| !character.is_control())
        .take(1024)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::{Actor, Command, Operation};
    use codeswitch_storage::Store;
    use fs2::FileExt;
    use std::{fs, sync::mpsc, time::Duration};

    #[test]
    fn completed_retry_uses_metadata_only_after_lifecycle_fence_and_archive_loss() {
        let (directory, runtime, request) = fixture();
        let first = ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone())
            .unwrap()
            .run()
            .unwrap();
        let capture = {
            let native = runtime.lock().unwrap();
            native
                .service
                .capture_archives()
                .record(first.selected.as_ref().unwrap().capture_id)
                .unwrap()
                .unwrap()
        };
        let store = Store::open(directory.path().join("state.db"), &[83; 32]).unwrap();
        store.commit_with_inventory(
            &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(request.expected_project_id),
            0, "delete-after-completed-capture",
            &serde_json::json!({"schema_version":1,"project_id":request.expected_project_id,"generation":1,"state":"deleted"}),
            &[], &[], &[], &codeswitch_storage::CommitInventory::project(&request.expected_project_id.to_string(), 0),
        ).unwrap();
        for reference in capture.chunks {
            fs::remove_file(
                directory
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", reference.hash)),
            )
            .unwrap();
        }
        fs::remove_dir_all(directory.path().join("source")).unwrap();
        let retry = ProjectCaptureJob::prepare(Arc::clone(&runtime), request)
            .unwrap()
            .run_with(|_, _, _, _| {
                panic!("completed recovery must not reopen or commit an archive")
            })
            .unwrap();
        assert_eq!(retry.selection_revision, first.selection_revision);
        assert_eq!(
            retry.selected.unwrap().capture_id,
            first.selected.unwrap().capture_id
        );
        assert_eq!(
            ProjectCaptureJob::status(&runtime).unwrap().phase,
            CapturePhase::Idle
        );
    }

    fn fixture() -> (
        tempfile::TempDir,
        Arc<Mutex<DesktopRuntime>>,
        CaptureProjectBaselineRequest,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let key = [83; 32];
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.path().join("state.db"), &key).unwrap(),
        ));
        let execution_session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let root = directory.path().join("source");
        fs::create_dir(&root).unwrap();
        git2::Repository::init(&root).unwrap();
        fs::write(root.join("asset.bin"), [0xff, 0x00, 0x41]).unwrap();
        let project = service
            .execute(Command {
                command_id: "create-native-capture-fixture".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Native capture fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let request = CaptureProjectBaselineRequest {
            command_id: "capture-native-fixture".into(),
            expected_project_id: project.id.parse().unwrap(),
            expected_selection_revision: 0,
            selected_paths: vec!["asset.bin".into()],
        };
        let application_lock = fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(directory.path().join("application.lock"))
            .unwrap();
        application_lock.try_lock_exclusive().unwrap();
        let runtime = Arc::new(Mutex::new(DesktopRuntime {
            service,
            execution_session,
            blobs: Arc::new(BlobStore::open(directory.path().join("blobs"), &key).unwrap()),
            capture_busy: Arc::new(AtomicBool::new(false)),
            capture_state: Arc::new(Mutex::new(CaptureState::default())),
            recovery: crate::recovery::RecoveryJob::new(),
            _inbox_owner: None,
            application_directory: directory.path().to_owned(),
            workspace_root: directory.path().join("workspaces"),
            _application_ownership: None,
            _application_lock: application_lock.into(),
        }));
        (directory, runtime, request)
    }

    #[test]
    fn capture_retains_application_ownership_without_blocking_status_or_runtime() {
        let (directory, runtime, request) = fixture();
        let job = ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone()).unwrap();
        let (entered, observed) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            job.run_with(|service, session, publication, request| {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                service.commit_project_baseline(session, publication, request.expected_project_id)
            })
        });
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            runtime.try_lock().is_ok(),
            "capture must not hold the desktop lock"
        );
        assert_eq!(
            ProjectCaptureJob::status(&runtime).unwrap().phase,
            CapturePhase::Running
        );
        assert!(ProjectCaptureJob::prepare(Arc::clone(&runtime), request).is_err());
        let other_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.path().join("application.lock"))
            .unwrap();
        let weak = Arc::downgrade(&runtime);
        drop(runtime);
        assert!(
            weak.upgrade().is_some(),
            "job must retain the application owner"
        );
        assert!(other_lock.try_lock_exclusive().is_err());
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap().selection_revision, 1);
        assert!(weak.upgrade().is_none());
        other_lock.try_lock_exclusive().unwrap();
    }

    #[test]
    fn uncertain_commit_and_panic_retry_original_publication_without_recapture() {
        for failure in ["before", "after", "panic_after"] {
            let (directory, runtime, request) = fixture();
            let job = ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone()).unwrap();
            let mut snapshot_id = String::new();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                job.run_with(|service, session, publication, request| {
                    snapshot_id = publication.record().snapshot_id.clone();
                    if failure != "before" {
                        service.commit_project_baseline(
                            session,
                            publication,
                            request.expected_project_id,
                        )?;
                    }
                    assert_ne!(failure, "panic_after", "synthetic post-commit interruption");
                    Err(codeswitch_orchestrator::Error::Persistence(
                        "synthetic uncertain acknowledgment".into(),
                    ))
                })
            }));
            assert!(result.is_err() || result.unwrap().is_err());
            let status = ProjectCaptureJob::status(&runtime).unwrap();
            assert_eq!(status.phase, CapturePhase::RetryRequired);
            assert_eq!(status.request, Some(request.clone()));
            let encoded = serde_json::to_value(status).unwrap();
            assert!(encoded.get("publication").is_none());
            assert!(encoded["request"].get("chunks").is_none());

            fs::write(
                directory.path().join("source/asset.bin"),
                b"changed after uncertain commit",
            )
            .unwrap();
            let mut changed = request.clone();
            changed.selected_paths = vec!["replacement.bin".into()];
            assert!(ProjectCaptureJob::prepare(Arc::clone(&runtime), changed).is_err());
            let mut replacement = request.clone();
            replacement.command_id = "replacement-command".into();
            assert!(ProjectCaptureJob::prepare(Arc::clone(&runtime), replacement).is_err());

            // Abandoning a queued retry cannot discard the uncertain publication.
            drop(ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone()).unwrap());
            assert_eq!(
                ProjectCaptureJob::status(&runtime).unwrap().phase,
                CapturePhase::RetryRequired
            );
            let view = ProjectCaptureJob::prepare(Arc::clone(&runtime), request)
                .unwrap()
                .run()
                .unwrap();
            assert_eq!(view.selection_revision, 1);
            let selected = view.selected.unwrap();
            assert_eq!(selected.snapshot_id, snapshot_id);
            assert_eq!(selected.raw_bytes, 3);
            assert_eq!(
                ProjectCaptureJob::status(&runtime).unwrap().phase,
                CapturePhase::Idle
            );
            let guard = runtime.lock().unwrap();
            let record = guard
                .service
                .capture_archives()
                .record(selected.capture_id)
                .unwrap()
                .unwrap();
            assert_eq!(record.open(&guard.blobs).unwrap().id(), snapshot_id);
        }
    }

    #[test]
    fn exact_pending_retry_resolves_a_project_fence_before_a_new_capture() {
        let (directory, runtime, request) = fixture();
        ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone())
            .unwrap()
            .run_with(|_, _, _, _| {
                Err(codeswitch_orchestrator::Error::Persistence(
                    "synthetic failure before commit".into(),
                ))
            })
            .unwrap_err();
        let new_root = directory.path().join("new-project");
        fs::create_dir(&new_root).unwrap();
        git2::Repository::init(&new_root).unwrap();
        // Use native navigation so the new selection has the authenticated
        // catalogue and event receipts required by a new capture.
        let new_project_id = {
            use codeswitch_orchestrator::service::projects::{
                OpenProjectRequest, ProjectOpenOperation,
            };
            let guard = runtime.lock().unwrap();
            let catalog = guard
                .service
                .project_catalog(&guard.execution_session)
                .unwrap();
            guard
                .service
                .open_project_fixture(
                    &guard.execution_session,
                    &OpenProjectRequest {
                        command_id: "fixture-project-rebind".into(),
                        expected_project_id: catalog.selected_project_id,
                        expected_project_revision: catalog.project_revision,
                        expected_catalog_revision: catalog.revision,
                        operation: ProjectOpenOperation::Register {
                            name: "New capture project".into(),
                            root_path: new_root.to_string_lossy().into_owned(),
                        },
                    },
                )
                .unwrap()
                .project_id
                .to_string()
        };
        fs::remove_dir_all(directory.path().join("source")).unwrap();
        let error = ProjectCaptureJob::prepare(Arc::clone(&runtime), request)
            .unwrap()
            .run()
            .unwrap_err();
        assert!(error.contains("current project changed"));
        assert_eq!(
            ProjectCaptureJob::status(&runtime).unwrap().phase,
            CapturePhase::Idle
        );
        let next = CaptureProjectBaselineRequest {
            command_id: "capture-new-project".into(),
            expected_project_id: new_project_id.parse().unwrap(),
            expected_selection_revision: 0,
            selected_paths: vec![],
        };
        let view = ProjectCaptureJob::prepare(Arc::clone(&runtime), next)
            .unwrap()
            .run()
            .unwrap();
        assert_eq!(view.project_id.unwrap().to_string(), new_project_id);
        assert_eq!(view.selection_revision, 1);
    }

    fn reopen_fixture(directory: &std::path::Path) -> Arc<Mutex<DesktopRuntime>> {
        let application_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.join("application.lock"))
            .unwrap();
        application_lock.try_lock_exclusive().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.join("state.db"), &[83; 32]).unwrap(),
        ));
        let execution_session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let capture_state = CaptureState::restore(&service, &execution_session).unwrap();
        Arc::new(Mutex::new(DesktopRuntime {
            service,
            execution_session,
            blobs: Arc::new(BlobStore::open(directory.join("blobs"), &[83; 32]).unwrap()),
            capture_busy: Arc::new(AtomicBool::new(false)),
            capture_state: Arc::new(Mutex::new(capture_state)),
            recovery: crate::recovery::RecoveryJob::new(),
            _inbox_owner: None,
            application_directory: directory.to_owned(),
            workspace_root: directory.join("workspaces"),
            _application_ownership: None,
            _application_lock: application_lock.into(),
        }))
    }

    #[test]
    fn fresh_desktop_owner_restores_exact_publication_after_all_memory_and_source_are_gone() {
        for committed in [false, true] {
            let (directory, runtime, request) = fixture();
            let mut original = String::new();
            ProjectCaptureJob::prepare(Arc::clone(&runtime), request.clone())
                .unwrap()
                .run_with(|service, session, publication, request| {
                    original = publication.record().snapshot_id.clone();
                    if committed {
                        service.commit_project_baseline(
                            session,
                            publication,
                            request.expected_project_id,
                        )?;
                    }
                    Err(codeswitch_orchestrator::Error::Persistence(
                        "synthetic lost acknowledgment".into(),
                    ))
                })
                .unwrap_err();
            drop(runtime); // Store, job state and in-memory publication are genuinely destroyed.
            fs::remove_dir_all(directory.path().join("source")).unwrap();
            let reopened = reopen_fixture(directory.path());
            let status = ProjectCaptureJob::status(&reopened).unwrap();
            if committed {
                assert_eq!(status.phase, CapturePhase::Idle);
            } else {
                assert_eq!(status.phase, CapturePhase::RetryRequired);
                assert_eq!(status.request, Some(request.clone()));
                let guard = reopened.lock().unwrap();
                assert!(guard
                    .capture_state
                    .lock()
                    .unwrap()
                    .pending
                    .as_ref()
                    .unwrap()
                    .publication
                    .is_none());
                drop(guard);
                // Dropping a queued descriptor-only retry retains the same durable command.
                drop(ProjectCaptureJob::prepare(Arc::clone(&reopened), request.clone()).unwrap());
                assert_eq!(
                    ProjectCaptureJob::status(&reopened).unwrap().request,
                    Some(request.clone())
                );
            }
            let view = ProjectCaptureJob::prepare(Arc::clone(&reopened), request)
                .unwrap()
                .run()
                .unwrap();
            assert_eq!(view.selection_revision, 1);
            assert_eq!(view.selected.unwrap().snapshot_id, original);
            assert_eq!(
                ProjectCaptureJob::status(&reopened).unwrap().phase,
                CapturePhase::Idle
            );
            drop(reopened);
            let second = reopen_fixture(directory.path());
            assert_eq!(
                ProjectCaptureJob::status(&second).unwrap().phase,
                CapturePhase::Idle
            );
            assert_eq!(
                second
                    .lock()
                    .unwrap()
                    .service
                    .project_baseline_view()
                    .unwrap()
                    .selection_revision,
                1
            );
        }
    }

    #[test]
    fn restarted_unstaged_capture_has_a_usable_interrupted_outcome_and_new_command_path() {
        let (directory, runtime, request) = fixture();
        {
            let guard = runtime.lock().unwrap();
            drop(
                guard
                    .service
                    .prepare_project_baseline(&guard.execution_session, &request)
                    .unwrap(),
            );
        }
        drop(runtime);
        let reopened = reopen_fixture(directory.path());
        assert_eq!(
            ProjectCaptureJob::status(&reopened).unwrap().request,
            Some(request.clone())
        );
        assert!(
            ProjectCaptureJob::prepare(Arc::clone(&reopened), request.clone())
                .unwrap()
                .run()
                .unwrap_err()
                .contains("interrupted capture")
        );
        assert_eq!(
            ProjectCaptureJob::status(&reopened).unwrap().phase,
            CapturePhase::Idle
        );
        let mut fresh = request;
        fresh.command_id = "fresh-after-interruption".into();
        assert_eq!(
            ProjectCaptureJob::prepare(Arc::clone(&reopened), fresh)
                .unwrap()
                .run()
                .unwrap()
                .selection_revision,
            1
        );
    }

    #[test]
    fn surviving_encrypted_storage_prevents_automatic_key_replacement() {
        let directory = tempfile::tempdir().unwrap();
        assert!(crate::may_create_application_key(directory.path()).unwrap());
        fs::create_dir(directory.path().join("blobs")).unwrap();
        assert!(!crate::may_create_application_key(directory.path()).unwrap());
        fs::remove_dir(directory.path().join("blobs")).unwrap();
        fs::write(directory.path().join("projects.db"), b"encrypted fixture").unwrap();
        assert!(!crate::may_create_application_key(directory.path()).unwrap());
        #[cfg(unix)]
        {
            fs::remove_file(directory.path().join("projects.db")).unwrap();
            std::os::unix::fs::symlink("missing-storage", directory.path().join("blobs")).unwrap();
            assert!(!crate::may_create_application_key(directory.path()).unwrap());
        }
    }

    #[test]
    fn slot_is_exclusive_until_work_finishes_and_releases_after_error_or_unwind() {
        let busy = Arc::new(AtomicBool::new(false));
        let slot = CaptureSlot::acquire(&busy).unwrap();
        assert!(CaptureSlot::acquire(&busy).is_err());
        drop(slot);
        let result = std::panic::catch_unwind(|| {
            let _slot = CaptureSlot::acquire(&busy).unwrap();
            panic!("synthetic capture interruption");
        });
        assert!(result.is_err());
        let slot = CaptureSlot::acquire(&busy).unwrap();
        assert!(busy.load(Ordering::Acquire));
        drop(slot);
        assert!(!busy.load(Ordering::Acquire));
    }

    #[test]
    fn capture_errors_are_bounded_screened_and_control_free() {
        let error = safe_error(&format!("sk-{}\n{}", "x".repeat(48), "ü".repeat(2048)));
        assert!(error.contains("[REDACTED]"));
        assert!(!error.contains("sk-"));
        assert!(!error.chars().any(char::is_control));
        assert!(error.chars().count() <= 1024);
    }
}
