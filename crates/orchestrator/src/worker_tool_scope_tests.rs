use super::*;
use crate::{
    capture_desktop::CaptureProjectBaselineRequest,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, ProductionSelectionRequest,
        SaveProductionDraftRequest, UserAuthoredWorker,
    },
    workspace_jobs::{PrepareAssignmentWorkspaceRequest, WorkspacePreparationView},
    Actor, Command, Operation,
};
use codeswitch_storage::{BlobStore, InventoryDisposition, InventoryRecordKind};
use std::{cell::Cell, fs, os::unix::fs::PermissionsExt, path::PathBuf};
const KEY: [u8; 32] = [19; 32];
struct Fixture {
    service: CoordinatorService,
    session: CoreSession,
    root: PathBuf,
    database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    _temp: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        let database = temp.path().join("projects.db");
        let (mut service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(temp.path(), &KEY);
        service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
        crate::admission::initialization::initialize_fixture(&service, &session);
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
            _provider_lock: provider_lock,
            root: temp.path().join("volumes"),
            _temp: temp,
            service,
            session,
            database,
            requests,
        }
    }
    fn create(&self, i: usize) -> WorkspacePreparationView {
        self.service
            .assignment_workspaces()
            .create(&self.session, &self.requests[i], &self.root)
            .unwrap()
    }
}
thread_local! {
    static ORIGINAL_MODE:Cell<u8>=const{Cell::new(0)};
    static COMMIT_POINT:Cell<&'static str>=const{Cell::new("")};
}
pub(super) fn original_evidence(
    mut e: Option<codeswitch_storage::CommandEvidence>,
) -> Option<codeswitch_storage::CommandEvidence> {
    match ORIGINAL_MODE.get() {
        1 => None,
        2 => {
            if let Some(e) = &mut e {
                e.projection["record"]["coreInstance"] = Uuid::new_v4().to_string().into();
            }
            e
        }
        _ => e,
    }
}
pub(super) fn commit_point(point: &str) -> Result<()> {
    if COMMIT_POINT.get() == point {
        COMMIT_POINT.set("");
        return Err(Error::Persistence(
            "Injected original scope commit boundary".into(),
        ));
    }
    Ok(())
}
struct OriginalFault;
impl OriginalFault {
    fn new(mode: u8) -> Self {
        ORIGINAL_MODE.set(mode);
        Self
    }
}
impl Drop for OriginalFault {
    fn drop(&mut self) {
        ORIGINAL_MODE.set(0);
    }
}
fn rules() -> WorkerToolScopeRules {
    WorkerToolScopeRules {
        commands: Some(WorkspaceCommandCapability {
            max_command_bytes: 1024,
        }),
        file_changes: None,
    }
}
fn request(f: &Fixture, job: &WorkspacePreparationView) -> SetWorkerToolScope {
    let context = f
        .service
        .worker_tool_scope()
        .context(
            &f.session,
            &WorkerToolScopeContextRequest {
                job_id: job.job_id,
                expected_job_revision: job.revision,
            },
        )
        .unwrap();
    SetWorkerToolScope {
        command_id: Uuid::new_v4(),
        binding: context.binding.unwrap(),
        expected_revision: context.current.map_or(0, |r| r.record.revision),
        operation: WorkerToolScopeOperation::Set { rules: rules() },
    }
}
fn save(f: &Fixture, request: &SetWorkerToolScope) -> WorkerToolScopeReceipt {
    f.service
        .worker_tool_scope()
        .set_user(&f.session, request)
        .unwrap()
}
fn revoke(old: &WorkerToolScopeReceipt) -> SetWorkerToolScope {
    SetWorkerToolScope {
        command_id: Uuid::new_v4(),
        binding: old.record.request.binding.clone(),
        expected_revision: old.record.revision,
        operation: WorkerToolScopeOperation::Revoke,
    }
}

#[test]
fn journaled_user_scope_is_conditional_and_does_not_enroll_or_qualify() {
    let f = Fixture::new();
    let job = f.create(0);
    let request = request(&f, &job);
    assert!(request.binding.account_binding_id.is_none());
    assert!(request.binding.admission_policy_revision.is_none());
    let execution = json(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let admission = json(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap();
    let first = save(&f, &request);
    assert_eq!(first.record.revision, 1);
    assert!(!first.execution_available);
    let context = f
        .service
        .worker_tool_scope()
        .context(
            &f.session,
            &WorkerToolScopeContextRequest {
                job_id: job.job_id,
                expected_job_revision: 1,
            },
        )
        .unwrap();
    assert!(context.save_available && context.revoke_available);
    assert!(!context.qualification_available && !context.execution_available);
    assert_eq!(context.assignment_title, "Prepare workspace");
    assert_eq!(
        execution,
        json(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        admission,
        json(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap()
    );
    assert!(f
        .service
        .store
        .projection_keys_page("native.qualification.v1.", None, None, 64)
        .unwrap()
        .keys
        .is_empty());
}
#[test]
fn saved_scope_record_version_command_and_event_are_atomically_project_owned() {
    let f = Fixture::new();
    let job = f.create(0);
    let before = f
        .service
        .store
        .project_deletion_inventory(&job.project_id.to_string())
        .unwrap();
    let first = save(&f, &request(&f, &job));
    let after = f
        .service
        .store
        .project_deletion_inventory(&job.project_id.to_string())
        .unwrap();
    assert_eq!(before.resources, after.resources);
    for (kind, id) in [
        (InventoryRecordKind::Projection, key(job.workspace_id)),
        (
            InventoryRecordKind::Projection,
            version_key(job.workspace_id, 1),
        ),
        (InventoryRecordKind::Command, first.source.command_id),
        (
            InventoryRecordKind::Event,
            first.source.event_sequence.to_string(),
        ),
    ] {
        let row = after
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        let owner = row.ownership.as_ref().unwrap();
        assert!(!owner.application);
        assert_eq!(owner.projects, vec![job.project_id.to_string()]);
    }
}
#[test]
fn replace_identical_rules_advances_identity_and_old_exact_ack_stays_original() {
    let f = Fixture::new();
    let job = f.create(0);
    let first_request = request(&f, &job);
    let first = save(&f, &first_request);
    let second = save(&f, &request(&f, &job));
    assert_eq!(second.record.revision, 2);
    assert_ne!(first.digest, second.digest);
    let old = save(&f, &first_request);
    assert!(old.duplicate);
    assert_eq!(old.digest, first.digest);
    assert_eq!(old.source, first.source);
    assert_eq!(
        f.service
            .worker_tool_scope()
            .current(&f.session, job.job_id)
            .unwrap()
            .unwrap()
            .digest,
        second.digest
    );
}
#[test]
fn exact_ack_reopens_after_core_replacement_without_restoring_editability() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = request(&f, &job);
    let first = save(&f, &r);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let old = reopened
        .worker_tool_scope()
        .receipt(&session, &r)
        .unwrap()
        .unwrap();
    assert_eq!(old.digest, first.digest);
    let context = reopened
        .worker_tool_scope()
        .context(
            &session,
            &WorkerToolScopeContextRequest {
                job_id: job.job_id,
                expected_job_revision: job.revision,
            },
        )
        .unwrap();
    assert!(!context.save_available && context.revoke_available);
    assert!(context.binding.is_none());
    let stopped = reopened
        .worker_tool_scope()
        .set_user(&session, &revoke(&first))
        .unwrap();
    assert_eq!(stopped.record.state, WorkerToolScopeState::Revoked);
}
#[test]
fn revoke_survives_original_plan_eligibility_loss_and_exact_saved_ack_is_historical() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = request(&f, &job);
    let first = save(&f, &r);
    let plan = PlanRegistry::new(&f.service.store)
        .snapshot(job.team_id)
        .unwrap()
        .unwrap();
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &crate::plans::PlanCommand {
                command_id: "stop".into(),
                expected_revision: plan.revision,
                team_id: job.team_id,
                actor: crate::plans::PlanActor::User,
                operation: crate::plans::PlanOperation::Stop,
            },
        )
        .unwrap();
    let context = f
        .service
        .worker_tool_scope()
        .context(
            &f.session,
            &WorkerToolScopeContextRequest {
                job_id: job.job_id,
                expected_job_revision: 1,
            },
        )
        .unwrap();
    assert!(!context.save_available && context.revoke_available);
    assert_eq!(context.current.unwrap().digest, first.digest);
    let stopped = save(&f, &revoke(&first));
    assert_eq!(stopped.record.state, WorkerToolScopeState::Revoked);
    assert_eq!(save(&f, &r).digest, first.digest);
}
#[test]
fn captured_absence_cas_rejects_second_fresh_user_command_without_partial_inventory() {
    let f = Fixture::new();
    let job = f.create(0);
    let a = request(&f, &job);
    let b = request(&f, &job);
    let other = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let first = save(&f, &a);
    let before = json(
        &f.service
            .store
            .project_deletion_inventory(&job.project_id.to_string())
            .unwrap(),
    )
    .unwrap();
    assert!(other.worker_tool_scope().set_user(&f.session, &b).is_err());
    assert_eq!(
        before,
        json(
            &f.service
                .store
                .project_deletion_inventory(&job.project_id.to_string())
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        other
            .worker_tool_scope()
            .current(&f.session, job.job_id)
            .unwrap()
            .unwrap()
            .digest,
        first.digest
    );
}
#[test]
fn fault_before_commit_is_absent_and_lost_ack_is_exact_original_without_second_event() {
    for point in ["before", "after"] {
        let f = Fixture::new();
        let job = f.create(0);
        let r = request(&f, &job);
        COMMIT_POINT.set(point);
        assert!(f
            .service
            .worker_tool_scope()
            .set_user(&f.session, &r)
            .is_err());
        let found = f
            .service
            .worker_tool_scope()
            .receipt(&f.session, &r)
            .unwrap();
        assert_eq!(found.is_some(), point == "after");
        let result = save(&f, &r);
        assert_eq!(result.duplicate, point == "after");
        assert_eq!(
            f.service
                .store
                .replay(&key(job.workspace_id), 0, 8)
                .unwrap()
                .len(),
            1
        );
    }
}
#[test]
fn original_command_conflict_is_typed_but_corrupted_or_missing_proof_is_not_conflict_or_absence() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = request(&f, &job);
    let first = save(&f, &r);
    let mut different = r.clone();
    different.operation = WorkerToolScopeOperation::Set {
        rules: WorkerToolScopeRules {
            commands: Some(WorkspaceCommandCapability {
                max_command_bytes: 512,
            }),
            file_changes: None,
        },
    };
    match f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &different)
        .unwrap_err()
    {
        Error::WorkerToolScopeConflict { original } => assert_eq!(original.digest, first.digest),
        e => panic!("wrong conflict: {e}"),
    }
    for mode in [1, 2] {
        let _fault = OriginalFault::new(mode);
        assert!(matches!(
            f.service
                .worker_tool_scope()
                .receipt(&f.session, &different),
            Err(Error::Persistence(_))
        ));
    }
    assert_eq!(save(&f, &r).digest, first.digest);
}
#[test]
fn absent_lookup_requires_original_job_identity_and_authentic_current_scope_head() {
    let f = Fixture::new();
    let job = f.create(0);
    let mut r = request(&f, &job);
    assert!(f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
    r.binding.identity.original_job_digest = "0".repeat(64);
    r.binding.digest = binding_digest(&r.binding).unwrap();
    assert!(f
        .service
        .worker_tool_scope()
        .receipt(&f.session, &r)
        .is_err());
}
#[test]
fn valid_shaped_head_rollback_cannot_override_latest_original_scope() {
    let f = Fixture::new();
    let job = f.create(0);
    let first = save(&f, &request(&f, &job));
    let old = f
        .service
        .store
        .load_projection(&key(job.workspace_id))
        .unwrap()
        .unwrap()
        .value;
    save(&f, &request(&f, &job));
    f.service
        .store
        .commit(&key(job.workspace_id), 2, "forged-rollback", &old, &[])
        .unwrap();
    assert!(f
        .service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .is_err());
    assert_eq!(
        f.service
            .worker_tool_scope()
            .receipt(&f.session, &first.record.request)
            .unwrap()
            .unwrap()
            .digest,
        first.digest
    );
}
#[test]
fn history_cursor_pins_original_upper_head_across_new_replacements_and_other_jobs() {
    let f = Fixture::new();
    let job = f.create(0);
    let other = f.create(1);
    let first = save(&f, &request(&f, &job));
    let second = save(&f, &request(&f, &job));
    let page = f
        .service
        .worker_tool_scope()
        .history(
            &f.session,
            &WorkerToolScopeHistoryRequest {
                job_id: job.job_id,
                after: None,
                limit: 1,
            },
        )
        .unwrap();
    assert_eq!(page.items[0].digest, first.digest);
    let cursor = page.next_cursor.unwrap();
    save(&f, &request(&f, &job));
    let page = f
        .service
        .worker_tool_scope()
        .history(
            &f.session,
            &WorkerToolScopeHistoryRequest {
                job_id: job.job_id,
                after: Some(cursor.clone()),
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].digest, second.digest);
    assert!(page.next_cursor.is_none());
    assert!(f
        .service
        .worker_tool_scope()
        .history(
            &f.session,
            &WorkerToolScopeHistoryRequest {
                job_id: other.job_id,
                after: Some(cursor),
                limit: 16
            }
        )
        .is_err());
}
#[test]
fn raw_rule_parser_rejects_duplicate_noncanonical_unknown_and_missing_fields() {
    let f = Fixture::new();
    let job = f.create(0);
    let r = request(&f, &job);
    let mut raw = json(&r).unwrap();
    for allowed in [
        serde_json::json!(["add", "add"]),
        serde_json::json!(["delete", "add"]),
        serde_json::json!([]),
    ] {
        raw["operation"]["rules"]["fileChanges"] =
            serde_json::json!({"allowed":allowed,"maxFiles":1,"maxTotalDiffBytes":1024});
        assert!(serde_json::from_value::<SetWorkerToolScope>(raw.clone()).is_err());
    }
    raw["operation"]["rules"]["fileChanges"] = serde_json::json!({"allowed":["add","update","delete"],"maxFiles":32,"maxTotalDiffBytes":32768});
    let decoded: SetWorkerToolScope = serde_json::from_value(raw.clone()).unwrap();
    decoded.validate_shape().unwrap();
    let mut missing = raw.clone();
    missing.as_object_mut().unwrap().remove("expectedRevision");
    assert!(serde_json::from_value::<SetWorkerToolScope>(missing).is_err());
    raw["operation"]["rules"]["fileChanges"]["extra"] = true.into();
    assert!(serde_json::from_value::<SetWorkerToolScope>(raw).is_err());
}
#[test]
fn forged_binding_and_empty_or_oversized_rules_never_commit_scope() {
    let f = Fixture::new();
    let job = f.create(0);
    let base = request(&f, &job);
    for kind in ["hash", "identity", "empty", "zero", "oversize"] {
        let mut r = base.clone();
        match kind {
            "hash" => r.binding.digest = "f".repeat(64),
            "identity" => {
                r.binding.identity.capture_id = Uuid::new_v4();
                r.binding.digest = binding_digest(&r.binding).unwrap();
            }
            "empty" => {
                r.operation = WorkerToolScopeOperation::Set {
                    rules: WorkerToolScopeRules {
                        commands: None,
                        file_changes: None,
                    },
                }
            }
            _ => {
                r.operation = WorkerToolScopeOperation::Set {
                    rules: WorkerToolScopeRules {
                        commands: Some(WorkspaceCommandCapability {
                            max_command_bytes: if kind == "zero" { 0 } else { 32769 },
                        }),
                        file_changes: None,
                    },
                }
            }
        }
        assert!(f
            .service
            .worker_tool_scope()
            .set_user(&f.session, &r)
            .is_err());
    }
    assert!(f
        .service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .unwrap()
        .is_none());
}
#[test]
fn history_paging_has_no_sixty_four_mutation_limit_and_final_safe_step_is_only_revoke() {
    let f = Fixture::new();
    let job = f.create(0);
    for revision in 1..=65 {
        let r = save(&f, &request(&f, &job));
        assert_eq!(r.record.revision, revision);
    }
    let head = f
        .service
        .worker_tool_scope()
        .current(&f.session, job.job_id)
        .unwrap()
        .unwrap();
    let mut final_step = head.record.request.clone();
    final_step.command_id = Uuid::new_v4();
    final_step.expected_revision = MAX_REV - 1;
    assert!(final_step.validate_shape().is_err());
    final_step.operation = WorkerToolScopeOperation::Revoke;
    final_step.validate_shape().unwrap();
    let stopped = save(&f, &revoke(&head));
    assert_eq!(stopped.record.revision, 66);
    let mut next = None;
    let mut revisions = Vec::new();
    loop {
        let page = f
            .service
            .worker_tool_scope()
            .history(
                &f.session,
                &WorkerToolScopeHistoryRequest {
                    job_id: job.job_id,
                    after: next,
                    limit: 16,
                },
            )
            .unwrap();
        assert!(page.items.len() <= 16);
        revisions.extend(page.items.iter().map(|i| i.record.revision));
        next = page.next_cursor;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(revisions, (1..=66).collect::<Vec<_>>());
}

#[test]
fn returning_to_original_conversation_binds_current_selection_for_fresh_save_and_replace() {
    use crate::conversations::*;
    let f = Fixture::new();
    let job = f.create(0);
    let first_request = request(&f, &job);
    let original_identity = first_request.binding.identity.clone();
    // Exercise both first save and replacement after genuine navigation.
    for iteration in 0..2 {
        let project = f.service.project_catalog(&f.session).unwrap();
        let catalog = f
            .service
            .conversation_catalog(
                &f.session,
                &ConversationListRequest {
                    expected_project_id: job.project_id,
                    expected_project_revision: project.project_revision,
                },
            )
            .unwrap();
        f.service
            .change_conversation(
                &f.session,
                &ConversationRequest {
                    command_id: format!("other-conversation-{iteration}"),
                    expected_project_id: job.project_id,
                    expected_project_revision: project.project_revision,
                    expected_catalog_revision: catalog.revision,
                    expected_selection_revision: catalog.selection_revision,
                    expected_conversation_id: Some(original_identity.conversation_id),
                    operation: ConversationOperation::Create {
                        title: "Temporary selection".into(),
                        objective: "Other conversation".into(),
                        supervisor_provider: ProviderKind::Codex,
                    },
                },
            )
            .unwrap();
        let away = f
            .service
            .worker_tool_scope()
            .context(
                &f.session,
                &WorkerToolScopeContextRequest {
                    job_id: job.job_id,
                    expected_job_revision: job.revision,
                },
            )
            .unwrap();
        assert!(!away.save_available && away.binding.is_none());
        let catalog = f
            .service
            .conversation_catalog(
                &f.session,
                &ConversationListRequest {
                    expected_project_id: job.project_id,
                    expected_project_revision: project.project_revision,
                },
            )
            .unwrap();
        f.service
            .change_conversation(
                &f.session,
                &ConversationRequest {
                    command_id: format!("return-original-{iteration}"),
                    expected_project_id: job.project_id,
                    expected_project_revision: project.project_revision,
                    expected_catalog_revision: catalog.revision,
                    expected_selection_revision: catalog.selection_revision,
                    expected_conversation_id: catalog.selected_conversation_id,
                    operation: ConversationOperation::Select {
                        conversation_id: original_identity.conversation_id,
                    },
                },
            )
            .unwrap();
        let next = request(&f, &job);
        assert_eq!(next.binding.identity, original_identity);
        assert!(next.binding.selection_revision > first_request.binding.selection_revision);
        assert!(f
            .service
            .worker_tool_scope()
            .set_user(&f.session, &first_request)
            .is_err());
        let saved = save(&f, &next);
        assert_eq!(saved.record.revision, iteration + 1);
        assert_eq!(
            saved.record.request.binding.selection_revision,
            next.binding.selection_revision
        );
        assert!(!saved.execution_available);
    }
}
