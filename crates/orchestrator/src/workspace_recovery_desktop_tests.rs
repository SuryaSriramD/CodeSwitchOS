use super::*;
use crate::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, SaveProductionDraftRequest,
        UserAuthoredWorker,
    },
    workspace_lifecycle::{
        service_permit_for_command_with_target, LifecyclePermit, ServiceTargetContext,
    },
    Command, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::Store;
use std::{fs, os::unix::fs::PermissionsExt};
const KEY: [u8; 32] = [19; 32];
struct Fixture {
    _temp: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    root: PathBuf,
    database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        let database = temp.path().join("store.db");
        let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let blobs = BlobStore::open(temp.path().join("blobs"), &KEY).unwrap();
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
        let workers = [ProviderKind::Codex, ProviderKind::Claude]
            .into_iter()
            .map(|provider| UserAuthoredWorker {
                provider,
                title: "Prepare workspace".into(),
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
        let requests = approved
            .assignments
            .iter()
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
        Self {
            root: temp.path().join("volumes"),
            _temp: temp,
            service,
            session,
            database,
            requests,
        }
    }
    fn advance_generation(&mut self, generation: usize) {
        let selected = self.requests[0].selection.clone();
        let team = PlanRegistry::new(&self.service.store)
            .snapshot(selected.expected_team_id)
            .unwrap()
            .unwrap();
        let workers = [ProviderKind::Codex, ProviderKind::Claude]
            .into_iter()
            .map(|provider| UserAuthoredWorker {
                provider,
                title: format!("Prepare revised workspace {generation}"),
                scope: vec!["app.txt".into()],
                deliverables: vec!["Working implementation".into()],
                acceptance_checks: vec!["Pass fixture".into()],
                depends_on: vec![],
            })
            .collect();
        let drafted = self
            .service
            .save_production_draft(
                &self.session,
                &SaveProductionDraftRequest {
                    command_id: format!("revise-{generation}"),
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
        let approved = self
            .service
            .approve_production_plan(
                &self.session,
                &ApproveProductionPlanRequest {
                    command_id: format!("approve-{generation}"),
                    selection: selected,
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
        for request in &mut self.requests {
            request.approved_plan_revision = approved.revision;
            request.approved_plan_hash = approved.content_hash.clone();
            request.assignment_generation = approved
                .assignments
                .iter()
                .find(|a| a.id == request.assignment_id)
                .unwrap()
                .generation;
        }
    }
    fn create(&self, i: usize) -> WorkspacePreparationView {
        self.service
            .assignment_workspaces()
            .create(&self.session, &self.requests[i], &self.root)
            .unwrap()
    }
}

impl Fixture {
    fn request(&self) -> WorkspaceRecoveryRequest {
        WorkspaceRecoveryRequest {
            expected_project_id: self.requests[0].selection.expected_project_id,
            expected_project_revision: self.service.snapshot().unwrap().revision,
            cursor: None,
        }
    }
    fn list(&self) -> WorkspaceRecoveryPage {
        self.service
            .workspace_recovery(&self.session, &self.request())
            .unwrap()
    }
    fn intent(&self, job: Uuid) -> LifecyclePermit<'_> {
        let record = self.service.assignment_workspaces().required(job).unwrap();
        service_permit_for_command_with_target(
            &self.service.store,
            &self.session,
            LifecycleTarget::Volume {
                volume_id: record.view.volume_id,
            },
            LifecycleKind::Provision,
            &record.provision.command_id,
            &(&record.app_root, &record.provision),
            false,
            &ServiceTargetContext {
                volume_id: record.view.volume_id,
                volume_uuid: None,
                app_root: record.app_root.clone(),
            },
        )
        .unwrap()
    }
    fn cancel_request(&self) -> CancelUnstartedWorkspaceRequest {
        let page = self.list();
        let item = page.items.first().unwrap();
        CancelUnstartedWorkspaceRequest {
            scope: page.scope.unwrap(),
            job_id: item.job_id,
            job_revision: item.job_revision,
            assignment_id: item.assignment_id,
            assignment_generation: item.assignment_generation,
            operation_id: item.operation_id,
            operation_revision: item.operation_revision,
            lifecycle_revision: item.lifecycle_revision,
        }
    }
}
#[test]
fn original_intent_cancel_receipt_and_reopen_are_read_only_and_exact() {
    let f = Fixture::new();
    let job = f.create(0);
    drop(f.intent(job.job_id));
    let request = f.cancel_request();
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(f.list().items[0].cancel_available);
    let result = f
        .service
        .cancel_unstarted_workspace(&f.session, &request)
        .unwrap();
    let receipt = result.cancellation.unwrap();
    assert_eq!(receipt.original_revision, 1);
    assert_eq!(receipt.settled_revision, 2);
    assert!(!receipt.execution_available);
    assert_eq!(
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        value(&execution).unwrap()
    );
    let again = f
        .service
        .cancel_unstarted_workspace(&f.session, &request)
        .unwrap();
    assert_eq!(again.cancellation.unwrap().command_id, receipt.command_id);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    assert_eq!(
        reopened
            .workspace_recovery_receipt(&f.session, &request)
            .unwrap()
            .cancellation
            .unwrap()
            .origin_digest,
        receipt.origin_digest
    );
    let page = f.list();
    assert!(!page.items[0].cancel_available);
    assert!(page.items[0].cancellation.is_some());
    let json = serde_json::to_string(&page).unwrap();
    assert!(!json.contains(f.root.to_str().unwrap()));
    assert!(!json.contains("app_root"));
    let mut altered = request.clone();
    altered.lifecycle_revision += 1;
    assert!(f
        .service
        .cancel_unstarted_workspace(&f.session, &altered)
        .is_err());
    assert!(f
        .service
        .workspace_recovery_receipt(&f.session, &altered)
        .is_err());
    let snapshot = f.service.snapshot().unwrap();
    crate::simulation_commands::tests::execute_fixture(
        &f.service,
        &f.session,
        Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: snapshot.revision,
            actor: Actor::User,
            operation: Operation::ProposeDemoPlan {
                objective: "Advance project revision".into(),
                supervisor_provider: crate::Provider::Codex,
                worker_providers: [crate::Provider::Codex, crate::Provider::Claude],
            },
        },
    )
    .unwrap();
    assert!(f
        .service
        .cancel_unstarted_workspace(&f.session, &request)
        .is_err());
    assert!(f
        .service
        .workspace_recovery_receipt(&f.session, &request)
        .is_err());
    assert!(f.list().items[0].cancellation.is_some());
}
#[test]
fn active_started_and_recovered_intents_cannot_be_cancelled() {
    let f = Fixture::new();
    let job = f.create(0);
    let permit = f.intent(job.job_id);
    assert_eq!(f.list().items[0].state, LifecycleRecoveryState::OwnerActive);
    assert!(f
        .service
        .cancel_unstarted_workspace(&f.session, &f.cancel_request())
        .is_err());
    let result: Result<()> =
        permit.perform(|_| Err(Error::InvalidState("fixture interrupted".into())));
    assert!(result.is_err());
    assert_eq!(
        f.list().items[0].state,
        LifecycleRecoveryState::RequiresQuiescence
    );
    assert!(f
        .service
        .cancel_unstarted_workspace(&f.session, &f.cancel_request())
        .is_err());
    let permit = f.intent(job.job_id);
    drop(permit);
    assert!(f
        .service
        .cancel_unstarted_workspace(&f.session, &f.cancel_request())
        .is_err());
}
#[test]
fn scope_assignment_operation_and_revision_substitution_is_denied() {
    let f = Fixture::new();
    let first = f.create(0);
    let second = f.create(1);
    drop(f.intent(first.job_id));
    let request = f.cancel_request();
    let mut cases = vec![];
    let mut x = request.clone();
    x.scope.project_id = Uuid::new_v4();
    cases.push(x);
    let mut x = request.clone();
    x.scope.team_id = Uuid::new_v4();
    cases.push(x);
    let mut x = request.clone();
    x.scope.supervisor_generation += 1;
    cases.push(x);
    let mut x = request.clone();
    x.scope.selection_revision += 1;
    cases.push(x);
    let mut x = request.clone();
    x.scope.team_revision += 1;
    cases.push(x);
    let mut x = request.clone();
    x.scope.approved_plan_hash = "a".repeat(64);
    cases.push(x);
    let mut x = request.clone();
    x.job_revision += 1;
    cases.push(x);
    let mut x = request.clone();
    x.assignment_generation += 1;
    cases.push(x);
    let mut x = request.clone();
    x.assignment_id = second.request.assignment_id;
    cases.push(x);
    let mut x = request.clone();
    x.job_id = second.job_id;
    cases.push(x);
    let mut x = request.clone();
    x.operation_revision += 1;
    cases.push(x);
    let mut x = request.clone();
    x.lifecycle_revision += 1;
    cases.push(x);
    let mut x = request.clone();
    x.operation_id = Uuid::new_v4();
    cases.push(x);
    for invalid in cases {
        assert!(f
            .service
            .cancel_unstarted_workspace(&f.session, &invalid)
            .is_err());
    }
    assert!(f.list().items[0].cancel_available);
}
#[test]
fn old_scope_cannot_use_historical_fast_path_and_fresh_core_can_inspect() {
    let f = Fixture::new();
    let job = f.create(0);
    drop(f.intent(job.job_id));
    let request = f.cancel_request();
    f.service
        .cancel_unstarted_workspace(&f.session, &request)
        .unwrap();
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .workspace_recovery_receipt(&f.session, &request)
        .is_err());
    assert!(f
        .service
        .cancel_unstarted_workspace(&current, &request)
        .is_err());
    let page = f
        .service
        .workspace_recovery(&current, &f.request())
        .unwrap();
    assert!(page.items[0].cancellation.is_some());
    assert!(!page.items[0].cancel_available);
    let snapshot = f.service.snapshot().unwrap();
    crate::simulation_commands::tests::execute_fixture(
        &f.service,
        &f.session,
        Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: snapshot.revision,
            actor: Actor::User,
            operation: Operation::ProposeDemoPlan {
                objective: "advance selection revision".into(),
                supervisor_provider: crate::Provider::Codex,
                worker_providers: [crate::Provider::Claude, crate::Provider::Codex],
            },
        },
    )
    .unwrap();
    assert!(f
        .service
        .workspace_recovery(
            &current,
            &WorkspaceRecoveryRequest {
                expected_project_revision: request.scope.project_revision,
                ..f.request()
            }
        )
        .is_err());
}
#[test]
fn never_started_old_core_intent_can_be_cancelled_only_from_new_current_assessment() {
    let f = Fixture::new();
    let job = f.create(0);
    drop(f.intent(job.job_id));
    let old = f.cancel_request();
    let core = f.service.begin_execution_lifecycle().unwrap();
    let page = f.service.workspace_recovery(&core, &f.request()).unwrap();
    assert!(page.items[0].cancel_available);
    let mut new = old.clone();
    new.scope = page.scope.unwrap();
    assert!(f.service.cancel_unstarted_workspace(&core, &old).is_err());
    assert!(f
        .service
        .cancel_unstarted_workspace(&core, &new)
        .unwrap()
        .cancellation
        .is_some());
}
#[test]
fn empty_pages_missing_operations_and_cursor_scope_are_bounded() {
    let mut f = Fixture::new();
    for i in 0..18 {
        if i > 0 {
            f.advance_generation(i);
        }
        f.requests[0].command_id = format!("job-many-{i}");
        f.create(0);
    }
    let first = f.list();
    assert_eq!(first.scanned_jobs, 16);
    assert_eq!(first.total_jobs, 18);
    assert_eq!(first.omitted_jobs, 16);
    assert_eq!(first.missing_operations, 0);
    assert!(first.items.is_empty());
    let mut request = f.request();
    request.cursor = first.next_cursor.clone();
    let second = f.service.workspace_recovery(&f.session, &request).unwrap();
    assert_eq!(second.scanned_jobs, 2);
    assert_eq!(second.omitted_jobs, 1);
    assert_eq!(second.missing_operations, 1);
    assert!(second.next_cursor.is_none());
    let mut cursor = first.next_cursor.unwrap();
    cursor.scope_digest = "0".repeat(64);
    request.cursor = Some(cursor);
    assert!(f.service.workspace_recovery(&f.session, &request).is_err());
    request.cursor = second.next_cursor;
    f.requests[1].command_id = "another".into();
    f.create(1);
    // A previously issued cursor is fenced by the exact job-index revision.
    request.cursor = Some(WorkspaceRecoveryCursor {
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        scope_digest: digest(&first.scope.unwrap()).unwrap(),
        index_revision: first.index_revision,
        position: 16,
    });
    assert!(f.service.workspace_recovery(&f.session, &request).is_err());
}
#[test]
fn commit_guards_reject_scope_changes_even_after_preflight() {
    let f = Fixture::new();
    let job = f.create(0);
    drop(f.intent(job.job_id));
    let request = f.cancel_request();
    let jobs = f.service.assignment_workspaces();
    let (_, _, guards) = jobs.recovery_request(&f.session, &request).unwrap();
    let snapshot = f.service.snapshot().unwrap();
    crate::simulation_commands::tests::execute_fixture(
        &f.service,
        &f.session,
        Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: snapshot.revision,
            actor: Actor::User,
            operation: Operation::ProposeDemoPlan {
                objective: "advance selection".into(),
                supervisor_provider: crate::Provider::Codex,
                worker_providers: [crate::Provider::Claude, crate::Provider::Codex],
            },
        },
    )
    .unwrap();
    let result = WorkspaceLifecycleService::new(&f.service.store).cancel_unstarted_with_guards(
        &f.session,
        &CancelUnstartedLifecycleCommand {
            command_id: cancellation_command(request.job_id, request.operation_id),
            operation_id: request.operation_id,
            expected_operation_revision: request.operation_revision,
            expected_lifecycle_revision: request.lifecycle_revision,
        },
        &guards,
    );
    assert!(result.is_err());
    assert_eq!(
        WorkspaceLifecycleService::new(&f.service.store)
            .operation(request.operation_id)
            .unwrap()
            .unwrap()
            .phase,
        LifecyclePhase::Intent
    );
}

#[test]
fn original_service_binding_cannot_substitute_a_different_wrapped_operation() {
    let f = Fixture::new();
    let job = f.create(0);
    let record = f
        .service
        .assignment_workspaces()
        .required(job.job_id)
        .unwrap();
    let mut different = record.provision.clone();
    different.operation = WorkspaceStorageOperation::Provision {
        volume_id: record.view.volume_id,
        size_mib: 256,
    };
    let permit = service_permit_for_command_with_target(
        &f.service.store,
        &f.session,
        LifecycleTarget::Volume {
            volume_id: record.view.volume_id,
        },
        LifecycleKind::Provision,
        &record.provision.command_id,
        &(&record.app_root, &different),
        false,
        &ServiceTargetContext {
            volume_id: record.view.volume_id,
            volume_uuid: None,
            app_root: record.app_root.clone(),
        },
    )
    .unwrap();
    drop(permit);
    assert!(f
        .service
        .workspace_recovery(&f.session, &f.request())
        .is_err());
}

#[test]
fn saved_cancellation_must_match_current_settlement_evidence() {
    let f = Fixture::new();
    let job = f.create(0);
    drop(f.intent(job.job_id));
    let request = f.cancel_request();
    f.service
        .cancel_unstarted_workspace(&f.session, &request)
        .unwrap();
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store);
    let command = cancellation_command(request.job_id, request.operation_id);
    let receipt = lifecycle
        .cancellation_history(&f.session, &command)
        .unwrap()
        .unwrap();
    let mut operation = lifecycle.operation(request.operation_id).unwrap().unwrap();
    // Hold every identity/revision fixed: a valid-looking hash is still not the
    // exact cancellation evidence, even alongside a real authenticated receipt.
    operation.evidence_digest = Some("f".repeat(64));
    assert!(cancellation_view(command, receipt, &operation).is_err());
    assert!(f.list().items[0].cancellation.is_some());
}
