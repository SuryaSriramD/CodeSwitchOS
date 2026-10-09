//! Real plan/capture/create joins with actual retained workspace threads. No
//! APFS/Keychain/provider operation is invoked by the fixture callback.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use crate::native_activity::{workspace_task::TaskStatus, Family, NativeActivity};
use codeswitch_orchestrator::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, ProductionSelectionRequest,
        SaveProductionDraftRequest, UserAuthoredWorker,
    },
    Actor, Command, Operation,
};
use codeswitch_providers::ProviderKind;
use std::sync::atomic::AtomicUsize;
use uuid::Uuid;

fn prepared_request(
    f: &Fixture,
) -> (
    Arc<Mutex<DesktopRuntime>>,
    PrepareAssignmentWorkspaceRequest,
) {
    let runtime = f.runtime();
    let source = runtime
        .lock()
        .unwrap()
        .application_directory
        .join("original-source");
    std::fs::create_dir(&source).unwrap();
    git2::Repository::init(&source).unwrap();
    std::fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
    let service = Arc::clone(&f.service);
    let session = Arc::clone(&f.session);
    let blobs = Arc::clone(&f.blobs);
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
    let workers = (0..1)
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
    let mut requests: Vec<PrepareAssignmentWorkspaceRequest> = assignments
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
    (runtime, requests.remove(0))
}

#[test]
fn original_committed_create_reaches_actual_task_once_and_keeps_queue_control_after_broker_loss() {
    let f = Fixture::new();
    let (runtime, request) = prepared_request(&f);
    let activity = NativeActivity::new();
    let executor = WorkspaceExecutor::with_activity(&activity);
    let (mut ticket, resources, inputs) = executor.original_inputs(&runtime, &request).unwrap();
    ticket.begin().unwrap();
    let WorkspaceCreationOutcome::Original(original) = inputs
        .service
        .create_original_assignment_workspace(&inputs.session, &request, &inputs.root)
        .unwrap()
    else {
        panic!("original expected")
    };
    let job = original.view().clone();
    let id = job.job_id.to_string();
    let starts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&starts);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    original
        .consume_for_launch(
            &inputs.service,
            &inputs.session,
            &request,
            &inputs.root,
            |_| {
                executor
                    .launch_original(
                        ticket,
                        resources,
                        job,
                        None,
                        move |owner, id, controls, receiver| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            owner.phase(&id, WorkspaceOwnerPhase::Ready)?;
                            entered.send(()).unwrap();
                            wait.recv_timeout(Duration::from_secs(3)).unwrap();
                            assert!(controls.turn.load(Ordering::Acquire));
                            assert!(matches!(
                                receiver.try_recv(),
                                Err(mpsc::TryRecvError::Empty)
                            ));
                            Ok(())
                        },
                    )
                    .map_err(codeswitch_orchestrator::Error::InvalidState)
            },
        )
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(
        inputs
            .service
            .create_original_assignment_workspace(&inputs.session, &request, &inputs.root)
            .unwrap(),
        WorkspaceCreationOutcome::Historical(_)
    ));
    let exact = executor.get(&id).unwrap();
    let retained = Arc::downgrade(&executor);
    let collection = activity.collect().unwrap();
    assert!(executor
        .submit(&id, Box::new(|_, _| panic!("closed collection queued")))
        .is_err());
    let running = collection.observe_workspace_tasks().unwrap();
    assert_eq!(running.tasks().next().unwrap().status, TaskStatus::Running);
    drop(executor);
    let retained = retained
        .upgrade()
        .expect("actual executor retained with task");
    retained
        .cancel(WorkspaceCancelInput {
            job_id: id,
            expected_revision: exact.revision,
            command_id: "original-stop".into(),
        })
        .unwrap();
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if collection.observe_workspace_tasks().is_ok_and(|v| {
            v.tasks()
                .all(|t| t.status == TaskStatus::JoinedRecoveryRequired)
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(activity.workspace_task_count().unwrap(), 1);
}

#[test]
fn actual_view_created_pending_never_starts_after_owner_restore() {
    let f = Fixture::new();
    let (runtime, request) = prepared_request(&f);
    let root = runtime.lock().unwrap().workspace_root.clone();
    let saved = f
        .service
        .assignment_workspaces()
        .create(&f.session, &request, &root)
        .unwrap();
    assert_eq!(saved.status, WorkspacePreparationStatus::Pending);
    let activity = NativeActivity::new();
    let executor = WorkspaceExecutor::with_activity(&activity);
    let view = executor.start(runtime, request).unwrap();
    assert_eq!(view.job.job_id, saved.job_id);
    assert!(!view.live);
    assert_eq!(view.phase, WorkspaceOwnerPhase::ReconciliationRequired);
    assert!(activity.workspace_task_count().unwrap() == 0);
    let collection = activity.collect().unwrap();
    assert!(collection.observe_workspace_tasks().is_err());
    assert!(collection
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|e| e.family == Family::WorkspacePreparation));
}

#[test]
fn collection_closes_before_runtime_extraction_and_database_create() {
    let f = Fixture::new();
    let (runtime, request) = prepared_request(&f);
    let activity = NativeActivity::new();
    let executor = WorkspaceExecutor::with_activity(&activity);
    let collection = activity.collect().unwrap();
    let locked = runtime.lock().unwrap();
    let (done, result) = mpsc::sync_channel(1);
    let runtime_copy = Arc::clone(&runtime);
    let task = thread::spawn(move || {
        done.send(executor.start(runtime_copy, request).is_err())
            .unwrap()
    });
    assert!(result.recv_timeout(Duration::from_secs(3)).unwrap());
    drop(locked);
    task.join().unwrap();
    assert!(collection
        .observe_workspace_tasks()
        .unwrap()
        .tasks()
        .next()
        .is_none());
    assert!(f
        .service
        .assignment_workspaces()
        .list(&f.session)
        .unwrap()
        .is_empty());
}

#[test]
fn collection_closing_after_original_commit_consumes_token_without_launch_or_replacement() {
    let f = Fixture::new();
    let (runtime, request) = prepared_request(&f);
    let activity = NativeActivity::new();
    let executor = WorkspaceExecutor::with_activity(&activity);
    let (mut ticket, resources, inputs) = executor.original_inputs(&runtime, &request).unwrap();
    ticket.begin().unwrap();
    let WorkspaceCreationOutcome::Original(original) = inputs
        .service
        .create_original_assignment_workspace(&inputs.session, &request, &inputs.root)
        .unwrap()
    else {
        panic!("original expected")
    };
    let job = original.view().clone();
    let collection = activity.collect().unwrap();
    assert!(original
        .consume_for_launch(
            &inputs.service,
            &inputs.session,
            &request,
            &inputs.root,
            |_| {
                executor
                    .launch_original(ticket, resources, job, None, |_, _, _, _| {
                        panic!("closed collection launched")
                    })
                    .map_err(codeswitch_orchestrator::Error::InvalidState)
            }
        )
        .is_err());
    assert!(activity.workspace_task_count().unwrap() == 0);
    assert!(collection.observe_workspace_tasks().is_err());
    assert!(matches!(
        inputs
            .service
            .create_original_assignment_workspace(&inputs.session, &request, &inputs.root)
            .unwrap(),
        WorkspaceCreationOutcome::Historical(_)
    ));
}
