//! Real encrypted project/plan/capture/job and User policy records. No native
//! runtime, mount, qualification, provider, or worker launch is performed.
use super::*;
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use codeswitch_orchestrator::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, ProductionSelectionRequest,
        SaveProductionDraftRequest, UserAuthoredWorker,
    },
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
    workspace_jobs::{PrepareAssignmentWorkspaceRequest, WorkspacePreparationView},
    Actor, Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{BlobStore, RetainedApplicationLock, Store};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::mpsc, time::Duration};
use uuid::Uuid;

const KEY: [u8; 32] = [187; 32];
struct Fixture {
    _temp: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _blobs: Arc<BlobStore>,
    database: PathBuf,
    root: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
    application_lock: Option<File>,
    // Genuine metadata custody is separate from the legacy File lock under test.
    metadata_lock: crate::application_lock::ApplicationLockLease,
}
impl Fixture {
    fn new() -> Self {
        Self::with_worker_count(1)
    }
    fn with_worker_count(worker_count: usize) -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        // Match real unpublished startup before any project/plan/job writes.
        // This initializes empty metadata only: no account, policy or runtime grant.
        let application = temp.path().join("application");
        fs::create_dir(&application).unwrap();
        fs::set_permissions(&application, fs::Permissions::from_mode(0o700)).unwrap();
        let application = application.canonicalize().unwrap();
        let owner = RetainedApplicationLock::acquire(&application).unwrap();
        let metadata_lock = crate::application_lock::ApplicationLockLease::Retained {
            selected: None,
            base: owner.lease().unwrap(),
        };
        let database = application.join("projects.db");
        let store = Store::open(&database, &KEY).unwrap();
        let blobs = Arc::new(BlobStore::open(application.join("blobs"), &KEY).unwrap());
        let startup = crate::startup::provider_fixture_control();
        let creation = startup
            .retain_release_cohort_and_prepare_provider(&store, &metadata_lock, &blobs)
            .unwrap();
        let service = Arc::new(CoordinatorService::new(store));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        startup.initialize_provider_connections(
            &service,
            &session,
            &metadata_lock,
            Some(creation),
        );
        assert!(service
            .inspect_current_provider_connections(&session)
            .unwrap()
            .connections
            .is_empty());
        crate::startup::initialize_admission_fixture(&service, &session);
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        let snapshot = service
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Fixture".into(),
                    root_path: source.to_str().unwrap().into(),
                },
            })
            .unwrap();
        let project = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
        let created = service
            .create_production_team(
                &session,
                &CreateProductionTeamRequest {
                    command_id: "team".into(),
                    expected_project_id: project,
                    expected_selection_revision: 0,
                    objective: "Build bounded fixture".into(),
                    supervisor_provider: ProviderKind::Codex,
                },
            )
            .unwrap();
        let selection = created.selection.unwrap();
        let selected = ProductionSelectionRequest {
            expected_project_id: project,
            expected_selection_revision: selection.revision,
            expected_team_id: selection.team_id,
        };
        let team = created.team.unwrap();
        let workers = (0..worker_count)
            .map(|_| UserAuthoredWorker {
                provider: ProviderKind::Codex,
                title: "Worker review scope 雪".into(),
                scope: vec!["app.txt".into()],
                deliverables: vec!["Working implementation".into()],
                acceptance_checks: vec!["Pass fixture".into()],
                depends_on: vec![],
            })
            .collect();
        let drafted = service
            .save_production_draft(
                &session,
                &SaveProductionDraftRequest {
                    command_id: "draft".into(),
                    selection: selected.clone(),
                    expected_revision: team.revision,
                    expected_draft_revision: team.draft_revision,
                    workers,
                },
            )
            .unwrap()
            .team
            .unwrap();
        let draft = drafted.draft.unwrap();
        let approved = service
            .approve_production_plan(
                &session,
                &ApproveProductionPlanRequest {
                    command_id: "approve".into(),
                    selection: selected.clone(),
                    expected_revision: drafted.revision,
                    draft_revision: draft.revision,
                    content_hash: draft.content_hash,
                },
            )
            .unwrap()
            .team
            .unwrap()
            .approved
            .unwrap();
        let published = service
            .prepare_project_baseline(
                &session,
                &CaptureProjectBaselineRequest {
                    command_id: "capture".into(),
                    expected_project_id: project,
                    expected_selection_revision: 0,
                    selected_paths: vec!["app.txt".into()],
                },
            )
            .unwrap()
            .publish(&blobs)
            .unwrap();
        service
            .commit_project_baseline(&session, &published, project)
            .unwrap();
        let assignments: Vec<_> = approved.assignments.iter().collect();
        let requests = assignments
            .into_iter()
            .enumerate()
            .map(|(i, a)| PrepareAssignmentWorkspaceRequest {
                command_id: format!("job-{i}"),
                selection: selected.clone(),
                approved_plan_revision: approved.revision,
                approved_plan_hash: approved.content_hash.clone(),
                assignment_id: a.id,
                assignment_generation: a.generation,
                expected_capture_selection_revision: 1,
                expected_revision: 0,
            })
            .collect();
        let application_lock = File::create(temp.path().join("application.lock")).unwrap();
        application_lock.lock_exclusive().unwrap();
        Self {
            application_lock: Some(application_lock),
            metadata_lock,
            root: temp.path().join("volumes"),
            _temp: temp,
            service,
            session,
            _blobs: blobs,
            database,
            requests,
        }
    }
    fn warm_current_after_restart(&self) {
        // Existing originals only. No new enrollment or fresh creation is supplied.
        let startup = crate::startup::provider_fixture_control();
        startup.initialize_provider_connections(
            &self.service,
            &self.session,
            &self.metadata_lock,
            None,
        );
        assert!(self
            .service
            .inspect_current_provider_connections(&self.session)
            .unwrap()
            .connections
            .is_empty());
        crate::startup::initialize_admission_fixture(&self.service, &self.session);
    }
    fn create(&self, i: usize) -> WorkspacePreparationView {
        self.service
            .assignment_workspaces()
            .create(&self.session, &self.requests[i], &self.root)
            .unwrap()
    }
}

impl Fixture {
    fn held(&self) -> Held {
        Held {
            service: Arc::clone(&self.service),
            session: Arc::clone(&self.session),
            _application_lock: self
                .application_lock
                .as_ref()
                .unwrap()
                .try_clone()
                .unwrap()
                .into(),
        }
    }
    fn context(&self, job: &WorkspacePreparationView) -> WorkerToolScopeContext {
        self.service
            .worker_tool_scope()
            .context(
                &self.session,
                &WorkerToolScopeContextRequest {
                    job_id: job.job_id,
                    expected_job_revision: job.revision,
                },
            )
            .unwrap()
    }
    fn request(&self, job: &WorkspacePreparationView) -> SetWorkerToolScope {
        let context = self.context(job);
        serde_json::from_value(json!({"commandId":Uuid::new_v4().to_string(), "binding":context.binding.unwrap(),
            "expectedRevision":context.current.as_ref().map_or(0, |r|r.record.revision),
            "operation":{"kind":"set","rules":{"commands":{"maxCommandBytes":4096},
                "fileChanges":{"allowed":["add","update","delete"],"maxFiles":4,"maxTotalDiffBytes":8192}}}
        })).unwrap()
    }
    fn save(
        &self,
        broker: &Arc<WorkerToolScopeBroker>,
        request: SetWorkerToolScope,
    ) -> WorkerToolScopeReceipt {
        broker
            .begin(self.held(), request)
            .unwrap()
            .execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
            .unwrap()
    }
    fn lookup(
        &self,
        broker: &Arc<WorkerToolScopeBroker>,
        request: SetWorkerToolScope,
    ) -> ScopeLookup {
        broker
            .read_work(self.held(), true)
            .unwrap()
            .lookup(request)
            .unwrap()
    }
    fn probe(&self) -> File {
        File::open(self._temp.path().join("application.lock")).unwrap()
    }
}
fn invalid() -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidInput("private diagnostic details".into())
}

#[test]
fn native_wire_bounds_count_escaped_utf8_and_reject_unsafe_integer_tokens() {
    let value = json!({"text":"雪 \"1234567890123456789012345\" -2.5e90"});
    let bytes = serde_json::to_vec(&value).unwrap();
    checked(&value, bytes.len()).unwrap();
    assert_eq!(checked(&value, bytes.len() - 1).unwrap_err(), FAILED);
    checked(&json!({"revision":MAX_SAFE}), 128).unwrap();
    for value in [
        json!({"revision":MAX_SAFE+1}),
        json!({"revision":-1}),
        json!({"revision":1.5}),
    ] {
        assert_eq!(checked(&value, 128).unwrap_err(), FAILED);
    }
}

#[test]
fn renderer_cannot_supply_actor_qualification_or_executable_authority() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    for (key, value) in [
        ("actor", json!("user")),
        ("qualificationAvailable", json!(true)),
        ("launch", json!({"program":"/bin/sh"})),
        ("profileId", json!(Uuid::new_v4())),
    ] {
        let mut v = serde_json::to_value(&r).unwrap();
        v[key] = value;
        assert!(serde_json::from_value::<SetWorkerToolScope>(v).is_err());
    }
    let mut v = serde_json::to_value(&r).unwrap();
    v["operation"]["rules"]["commands"]["shellPrefix"] = json!("anything");
    assert!(serde_json::from_value::<SetWorkerToolScope>(v).is_err());
    for allowed in [json!(["add", "add"]), json!(["delete", "add"])] {
        let mut v = serde_json::to_value(&r).unwrap();
        v["operation"]["rules"]["fileChanges"]["allowed"] = allowed;
        assert!(serde_json::from_value::<SetWorkerToolScope>(v).is_err());
    }
    assert!(f
        .service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .unwrap()
        .is_none());
}

#[test]
fn abandoned_mutation_keeps_lock_and_permit_while_status_and_exact_lookup_remain_independent() {
    let mut f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.begin(f.held(), r.clone()).unwrap();
    let recovery = b.read_work(f.held(), true).unwrap();
    let probe = f.probe();
    f.application_lock.take();
    let (start_tx, start_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = work.execute(|s, c, r| {
            start_tx.send(()).unwrap();
            finish_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            s.worker_tool_scope().set_user(c, r)
        });
        let _ = reply_tx.send(result);
    });
    start_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(reply_rx);
    assert!(probe.try_lock_exclusive().is_err());
    assert!(Permit::acquire(&b.mutation).is_err());
    let status = b.status(&r).unwrap().operation.unwrap();
    assert!(status.in_flight);
    assert!(!status.verified_absent);
    let lookup = recovery.lookup(r.clone()).unwrap();
    assert!(lookup.in_flight);
    assert!(lookup.receipt.is_none());
    assert!(!b.status(&r).unwrap().operation.unwrap().verified_absent);
    finish_tx.send(()).unwrap();
    worker.join().unwrap();
    assert!(b.status(&r).unwrap().operation.unwrap().receipt.is_some());
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&b.mutation).unwrap();
}

#[test]
fn durable_ack_can_be_recovered_while_original_worker_still_retains_its_permit() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.begin(f.held(), r.clone()).unwrap();
    let (tx, rx) = mpsc::channel();
    let (finish, wait) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        work.execute(|s, c, r| {
            let receipt = s.worker_tool_scope().set_user(c, r)?;
            tx.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(receipt)
        })
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let recovered = f.lookup(&b, r.clone());
    assert!(recovered.in_flight);
    let receipt = recovered.receipt.unwrap();
    assert!(receipt.duplicate);
    assert!(same(&receipt.record.request, &r).unwrap());
    assert!(Permit::acquire(&b.mutation).is_err());
    assert!(b.status(&r).unwrap().operation.unwrap().in_flight);
    finish.send(()).unwrap();
    let original = worker.join().unwrap().unwrap();
    assert_eq!(original.digest, receipt.digest);
    assert!(same(&original.source, &receipt.source).unwrap());
}

#[test]
fn queued_shutdown_prevents_service_entry_and_keeps_exact_uncertain_status() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.begin(f.held(), r.clone()).unwrap();
    b.shutdown();
    let entered = AtomicBool::new(false);
    assert_eq!(
        work.execute(|_, _, _| {
            entered.store(true, Ordering::Release);
            Err(invalid())
        })
        .unwrap_err(),
        FAILED
    );
    assert!(!entered.load(Ordering::Acquire));
    let op = b.status(&r).unwrap().operation.unwrap();
    assert!(!op.in_flight);
    assert!(op.receipt.is_none());
    assert!(!op.verified_absent);
    assert!(f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}

#[test]
fn failed_worker_redacts_errors_and_requires_exact_absence_before_another_save() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let error = b
        .begin(f.held(), r.clone())
        .unwrap()
        .execute(|_, _, _| Err(invalid()))
        .unwrap_err();
    assert_eq!(error, FAILED);
    assert!(b.begin(f.held(), f.request(&job)).is_err());
    let before = b.status(&r).unwrap().operation.unwrap().revision;
    assert!(f.lookup(&b, r.clone()).receipt.is_none());
    let absent = b.status(&r).unwrap().operation.unwrap();
    assert!(absent.verified_absent);
    assert!(!absent.in_flight);
    assert!(absent.revision > before);
    let work = b.begin(f.held(), r.clone()).unwrap();
    let next = b.status(&r).unwrap().operation.unwrap();
    assert!(next.revision > absent.revision);
    assert!(!next.verified_absent);
    drop(work);
}

#[test]
fn panic_unwind_releases_original_lock_and_permit_without_claiming_absence() {
    let mut f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.begin(f.held(), r.clone()).unwrap();
    let probe = f.probe();
    f.application_lock.take();
    let worker =
        std::thread::spawn(move || work.execute(|_, _, _| panic!("synthetic scope worker panic")));
    assert!(worker.join().is_err());
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&b.mutation).unwrap();
    let op = b.status(&r).unwrap().operation.unwrap();
    assert!(!op.in_flight);
    assert!(op.receipt.is_none());
    assert!(!op.verified_absent);
}

#[test]
fn abandoned_read_retains_lock_and_read_permit_without_excluding_recovery() {
    let mut f = Fixture::new();
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.read_work(f.held(), false).unwrap();
    let probe = f.probe();
    f.application_lock.take();
    let (tx, rx) = mpsc::channel();
    let (finish, wait) = mpsc::channel();
    let (reply, discard) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = work.execute(|_, _| {
            tx.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(())
        });
        let _ = reply.send(result);
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(discard);
    assert!(probe.try_lock_exclusive().is_err());
    assert!(Permit::acquire(&b.read).is_err());
    let _lookup = Permit::acquire(&b.lookup).unwrap();
    let _mutation = Permit::acquire(&b.mutation).unwrap();
    finish.send(()).unwrap();
    worker.join().unwrap();
    probe.try_lock_exclusive().unwrap();
    assert!(Permit::acquire(&b.read).is_ok());
}

#[test]
fn absence_sampled_before_any_operation_cannot_settle_a_new_same_command_attempt() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let before = b.sample().unwrap();
    let absent = f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &r)
        .unwrap();
    assert!(absent.is_none());
    b.begin(f.held(), r.clone())
        .unwrap()
        .execute(|_, _, _| Err(invalid()))
        .unwrap_err();
    assert!(b.reconcile(r.clone(), before, absent, None).is_err());
    assert!(!b.status(&r).unwrap().operation.unwrap().verified_absent);
}

#[test]
fn stale_absence_cannot_settle_a_new_completed_exact_retry() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    b.begin(f.held(), r.clone())
        .unwrap()
        .execute(|_, _, _| Err(invalid()))
        .unwrap_err();
    f.lookup(&b, r.clone());
    let before = b.sample().unwrap();
    let absent = f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &r)
        .unwrap();
    b.begin(f.held(), r.clone())
        .unwrap()
        .execute(|_, _, _| Err(invalid()))
        .unwrap_err();
    assert!(b.reconcile(r.clone(), before, absent, None).is_err());
    let op = b.status(&r).unwrap().operation.unwrap();
    assert!(!op.in_flight);
    assert!(!op.verified_absent);
    assert!(op.revision > before);
}

#[test]
fn replaced_core_refuses_original_queued_mutation_without_a_scope_record() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let work = b.begin(f.held(), r.clone()).unwrap();
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        work.execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
            .unwrap_err(),
        FAILED
    );
    assert!(f
        .service
        .worker_tool_scope()
        .receipt(&fresh, &r)
        .unwrap()
        .is_none());
}

#[test]
fn receipt_from_different_original_request_is_refused_by_native_boundary() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let old = f.save(&b, r.clone());
    let next = f.request(&job);
    assert!(!same(&r, &next).unwrap());
    assert_eq!(
        b.begin(f.held(), next.clone())
            .unwrap()
            .execute(|_, _, _| Ok(old))
            .unwrap_err(),
        FAILED
    );
    assert!(f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &next)
        .unwrap()
        .is_none());
}

#[test]
fn oversized_read_response_is_refused_and_releases_its_original_permit() {
    let f = Fixture::new();
    let b = Arc::new(WorkerToolScopeBroker::default());
    assert_eq!(
        b.read_work(f.held(), false)
            .unwrap()
            .execute(|_, _| Ok("x".repeat(RESPONSE_BYTES)))
            .unwrap_err(),
        FAILED
    );
    assert!(Permit::acquire(&b.read).is_ok());
}

#[test]
fn same_command_changed_payload_cannot_recover_or_replace_original_scope() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let receipt = f.save(&b, r.clone());
    let mut changed = serde_json::to_value(&r).unwrap();
    changed["operation"]["rules"]["commands"]["maxCommandBytes"] = json!(1024);
    let changed: SetWorkerToolScope = serde_json::from_value(changed).unwrap();
    let conflict = b
        .read_work(f.held(), true)
        .unwrap()
        .lookup(changed.clone())
        .unwrap();
    assert!(conflict.receipt.is_none());
    assert_eq!(conflict.conflict.unwrap().digest, receipt.digest);
    assert!(b
        .begin(f.held(), changed.clone())
        .unwrap()
        .execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
        .is_err());
    let op = b.status(&changed).unwrap().operation.unwrap();
    assert!(!op.in_flight);
    assert!(!op.verified_absent);
    assert!(op.receipt.is_none());
    assert_eq!(op.conflict.unwrap().digest, receipt.digest);
    let recovered = f.lookup(&b, r.clone()).receipt.unwrap();
    assert_eq!(recovered.digest, receipt.digest);
    assert!(same(&recovered.record.request, &r).unwrap());
    assert_eq!(
        f.service
            .worker_tool_scope()
            .current(&f.session, job.job_id)
            .unwrap()
            .unwrap()
            .record
            .revision,
        1
    );
}

#[test]
fn encrypted_scope_journey_exports_actual_native_wire() {
    let mut f = Fixture::new();
    let job = f.create(0);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let context_request = WorkerToolScopeContextRequest {
        job_id: job.job_id,
        expected_job_revision: job.revision,
    };
    let initial = b
        .read_work(f.held(), false)
        .unwrap()
        .execute(|s, c| s.worker_tool_scope().context(c, &context_request))
        .unwrap();
    assert!(initial.current.is_none());
    assert!(initial.save_available);
    assert!(!initial.revoke_available);
    assert!(!initial.execution_available);
    assert!(!initial.qualification_available);
    let binding = initial.binding.as_ref().unwrap();
    assert!(binding.account_binding_id.is_none());
    assert!(binding.admission_policy_revision.is_none());
    let mut cases: Vec<Value> = vec![
        json!({"name":"initialContext","kind":"context","request":context_request,"response":initial}),
    ];
    let qualification_request =
        codeswitch_orchestrator::qualification_desktop::WorkerQualificationRequest {
            job_id: job.job_id,
            expected_job_revision: job.revision,
            after: None,
            limit: 16,
        };
    let qualification_before = f
        .service
        .worker_qualification_history(&f.session, &qualification_request)
        .unwrap();
    assert!(qualification_before.items.is_empty());
    assert!(!qualification_before.execution_available);
    let request = f.request(&job);
    let saved = f.save(&b, request.clone());
    let qualification_after = f
        .service
        .worker_qualification_history(&f.session, &qualification_request)
        .unwrap();
    assert!(qualification_after.items.is_empty());
    assert!(!qualification_after.execution_available);
    assert_eq!(
        qualification_after.required_gates,
        qualification_before.required_gates
    );
    assert!(!saved.duplicate);
    assert_eq!(saved.record.revision, 1);
    assert!(!saved.execution_available);
    assert_eq!(
        serde_json::to_value(&saved.record).unwrap()["state"],
        "active"
    );
    cases.push(json!({"name":"save","kind":"mutation","request":request,"response":saved}));
    let status = b.status(&request).unwrap();
    assert!(!status.operation.as_ref().unwrap().in_flight);
    assert!(status.operation.as_ref().unwrap().receipt.is_some());
    cases.push(json!({"name":"saveStatus","kind":"status","request":request,"response":status}));
    let context = f.context(&job);
    assert!(context.revoke_available);
    assert_eq!(context.current.as_ref().unwrap().record.revision, 1);
    assert!(!context.qualification_available);
    assert!(!context.execution_available);
    cases.push(json!({"name":"savedContext","kind":"context","request":context_request,"response":context}));
    let mut replace = serde_json::to_value(f.request(&job)).unwrap();
    replace["operation"]["rules"]["commands"]["maxCommandBytes"] = json!(512);
    replace["operation"]["rules"]["fileChanges"] = Value::Null;
    let replace: SetWorkerToolScope = serde_json::from_value(replace).unwrap();
    let replacement = f.save(&b, replace.clone());
    assert_eq!(replacement.record.revision, 2);
    assert_ne!(replacement.digest, saved.digest);
    cases
        .push(json!({"name":"replace","kind":"mutation","request":replace,"response":replacement}));
    let context = f.context(&job);
    assert_eq!(context.current.as_ref().unwrap().record.revision, 2);
    cases.push(json!({"name":"replacedContext","kind":"context","request":context_request,"response":context}));
    let second = f._temp.path().join("other-project");
    fs::create_dir(&second).unwrap();
    let current = f.service.project_catalog(&f.session).unwrap();
    let navigated = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: "navigate-other-project".into(),
                expected_project_id: current.selected_project_id,
                expected_project_revision: current.project_revision,
                expected_catalog_revision: current.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other project".into(),
                    root_path: second.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    assert_ne!(navigated.project_id, job.project_id);
    assert_eq!(
        f.service
            .project_catalog(&f.session)
            .unwrap()
            .selected_project_id,
        Some(navigated.project_id)
    );
    let context = f.context(&job);
    assert!(context.binding.is_none());
    assert!(!context.save_available);
    assert!(context.revoke_available);
    assert_eq!(context.identity.project_id, job.project_id);
    assert_eq!(context.current.as_ref().unwrap().digest, replacement.digest);
    cases.push(json!({"name":"ineligibleContext","kind":"context","request":context_request,"response":context}));
    let revoke: SetWorkerToolScope = serde_json::from_value(
        json!({"commandId":Uuid::new_v4().to_string(),"binding":replacement.record.request.binding,
        "expectedRevision":2,"operation":{"kind":"revoke"}}),
    )
    .unwrap();
    let revoked = f.save(&b, revoke.clone());
    assert_eq!(revoked.record.revision, 3);
    assert_eq!(
        serde_json::to_value(&revoked.record).unwrap()["state"],
        "revoked"
    );
    assert!(!revoked.execution_available);
    cases.push(json!({"name":"revoke","kind":"mutation","request":revoke,"response":revoked}));
    let context = f.context(&job);
    assert!(!context.save_available);
    assert!(!context.revoke_available);
    assert_eq!(context.current.as_ref().unwrap().record.revision, 3);
    cases.push(json!({"name":"revokedContext","kind":"context","request":context_request,"response":context}));
    let history_request = WorkerToolScopeHistoryRequest {
        job_id: job.job_id,
        after: None,
        limit: 2,
    };
    let page = b
        .read_work(f.held(), false)
        .unwrap()
        .execute(|s, c| s.worker_tool_scope().history(c, &history_request))
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.next_cursor.is_some());
    assert!(page.historical_data_only);
    assert!(!page.execution_available);
    let next_request = WorkerToolScopeHistoryRequest {
        job_id: job.job_id,
        after: page.next_cursor.clone(),
        limit: 2,
    };
    let next = b
        .read_work(f.held(), false)
        .unwrap()
        .execute(|s, c| s.worker_tool_scope().history(c, &next_request))
        .unwrap();
    assert_eq!(next.items.len(), 1);
    assert!(next.next_cursor.is_none());
    let mut revisions: Vec<_> = page
        .items
        .iter()
        .chain(next.items.iter())
        .map(|r| r.record.revision)
        .collect();
    revisions.sort();
    assert_eq!(revisions, vec![1, 2, 3]);
    cases.push(
        json!({"name":"historyFirst","kind":"history","request":history_request,"response":page}),
    );
    cases.push(
        json!({"name":"historySecond","kind":"history","request":next_request,"response":next}),
    );
    // Reopen only data and begin a fresh core. No managed worker, scope owner or
    // qualification capability is restored by the saved records.
    f.service = Arc::new(CoordinatorService::new(
        Store::open(&f.database, &KEY).unwrap(),
    ));
    f.session = Arc::new(f.service.begin_execution_lifecycle().unwrap());
    let restarted = Arc::new(WorkerToolScopeBroker::default());
    let recovered = f.lookup(&restarted, request.clone());
    assert!(!recovered.in_flight);
    let receipt = recovered.receipt.as_ref().unwrap();
    assert!(receipt.duplicate);
    assert_eq!(receipt.digest, saved.digest);
    assert!(same(&receipt.source, &saved.source).unwrap());
    assert!(same(&receipt.record, &saved.record).unwrap());
    assert_eq!(
        f.service
            .worker_tool_scope()
            .current(&f.session, job.job_id)
            .unwrap()
            .unwrap()
            .digest,
        revoked.digest
    );
    assert!(restarted.status(&request).unwrap().operation.is_none());
    cases.push(json!({"name":"historicalReceiptAfterRestart","kind":"lookup","request":request,"response":recovered}));
    let mut conflicting = serde_json::to_value(&request).unwrap();
    conflicting["operation"]["rules"]["commands"]["maxCommandBytes"] = json!(16);
    let conflicting: SetWorkerToolScope = serde_json::from_value(conflicting).unwrap();
    assert!(restarted
        .begin(f.held(), conflicting.clone())
        .unwrap()
        .execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
        .is_err());
    let conflict_lookup = f.lookup(&restarted, conflicting.clone());
    assert!(conflict_lookup.receipt.is_none());
    assert_eq!(
        conflict_lookup.conflict.as_ref().unwrap().digest,
        saved.digest
    );
    assert!(same(
        &conflict_lookup.conflict.as_ref().unwrap().record.request,
        &request
    )
    .unwrap());
    cases.push(json!({"name":"conflictingReceiptAfterRestart","kind":"lookup","request":conflicting,"response":conflict_lookup}));
    let conflict_status = restarted.status(&conflicting).unwrap();
    let op = conflict_status.operation.as_ref().unwrap();
    assert!(!op.in_flight);
    assert!(op.receipt.is_none());
    assert!(!op.verified_absent);
    assert!(op.conflict.is_some());
    cases.push(json!({"name":"conflictStatus","kind":"status","request":conflicting,"response":conflict_status}));
    let mut absent = request.clone();
    absent.command_id = Uuid::new_v4();
    let lookup = f.lookup(&restarted, absent.clone());
    assert!(lookup.receipt.is_none());
    assert!(!lookup.in_flight);
    cases.push(json!({"name":"absentReceipt","kind":"lookup","request":absent,"response":lookup}));
    let output = json!({"schemaVersion":1,"sourceTest":"worker_tool_scope::tests::encrypted_scope_journey_exports_actual_native_wire",
        "provenance":{"kind":"encrypted-core-native-tool-scope-test","productionQualified":false,"executionAvailable":false},"cases":cases});
    checked(&output, RESPONSE_BYTES).unwrap();
    if let Some(path) = std::env::var_os("CODESWITCH_WORKER_TOOL_SCOPE_WIRE") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&output).unwrap())
            .unwrap();
        file.write_all(b"\n").unwrap();
        file.sync_all().unwrap();
    }
}

#[test]
fn restart_conflict_is_authenticated_rejection_and_does_not_block_a_later_valid_save() {
    let mut f = Fixture::with_worker_count(2);
    let job = f.create(0);
    let request = f.request(&job);
    let saved = f.save(&Arc::new(WorkerToolScopeBroker::default()), request.clone());
    f.service = Arc::new(CoordinatorService::new(
        Store::open(&f.database, &KEY).unwrap(),
    ));
    f.session = Arc::new(f.service.begin_execution_lifecycle().unwrap());
    let b = Arc::new(WorkerToolScopeBroker::default());
    let mut changed = serde_json::to_value(&request).unwrap();
    changed["operation"]["rules"]["commands"]["maxCommandBytes"] = json!(2);
    let changed: SetWorkerToolScope = serde_json::from_value(changed).unwrap();
    assert!(b
        .begin(f.held(), changed.clone())
        .unwrap()
        .execute(|s, c, r| s.worker_tool_scope().set_user(c, r))
        .is_err());
    let status = b.status(&changed).unwrap().operation.unwrap();
    assert!(!status.in_flight);
    assert!(status.receipt.is_none());
    assert!(!status.verified_absent);
    assert_eq!(status.conflict.as_ref().unwrap().digest, saved.digest);
    assert!(same(&status.conflict.unwrap().record.request, &request).unwrap());
    let lookup = f.lookup(&b, changed);
    assert!(lookup.receipt.is_none());
    assert_eq!(lookup.conflict.unwrap().digest, saved.digest);
    // The old job remains data-only after core restart. Prepare the untouched
    // second approved assignment on the new core; no duplicate preparation of
    // the original assignment is permitted or needed to unblock this save.
    assert!(!f.context(&job).save_available);
    // Historical conflict recovery and old-job refusal above need no current proof.
    // Recollect actual current metadata only for the distinct new-Core assignment.
    f.warm_current_after_restart();
    let fresh_job = f.create(1);
    assert_ne!(fresh_job.request.assignment_id, job.request.assignment_id);
    assert_eq!(fresh_job.originating_core, f.session.instance());
    let valid = f.request(&fresh_job);
    let replacement = f.save(&b, valid);
    assert_eq!(replacement.record.revision, 1);
    assert_ne!(replacement.record.scope_id, saved.record.scope_id);
}

#[test]
fn malformed_scope_is_refused_before_native_mutation_retention() {
    let f = Fixture::new();
    let job = f.create(0);
    let request = f.request(&job);
    let b = Arc::new(WorkerToolScopeBroker::default());
    let mut malformed = serde_json::to_value(&request).unwrap();
    malformed["operation"]["rules"]["commands"]["maxCommandBytes"] = json!(0);
    let malformed: SetWorkerToolScope = serde_json::from_value(malformed).unwrap();
    assert!(b.begin(f.held(), malformed).is_err());
    assert_eq!(b.sample().unwrap(), 0);
    assert!(b.entries.lock().unwrap().operation.is_none());
    assert_eq!(f.save(&b, request).record.revision, 1);
}
