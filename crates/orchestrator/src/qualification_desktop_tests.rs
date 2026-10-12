//! Synthetic saved-job fixtures; history reads invoke no provider or native volume helper.
use super::*;
use crate::{
    admission::{AdmissionService, AdmissionSetting, ProjectAdmissionPolicy},
    capture_desktop::CaptureProjectBaselineRequest,
    connections::{ConnectionCommand, ConnectionOperation},
    execution::ConnectionBinding,
    native_worker::WorkerLaunchConfiguration,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, ProductionSelectionRequest,
        SaveProductionDraftRequest, UserAuthoredWorker,
    },
    qualification::QualificationTarget,
    workspace_jobs::{PrepareAssignmentWorkspaceRequest, WorkspacePreparationView},
    Actor, Command, Operation,
};
use codeswitch_providers::{
    session::{SessionAccess, SessionProfile},
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};
use codeswitch_runner::{RunnerCommand, RunnerIoMode, RunnerPolicy};
use codeswitch_storage::BlobStore;
use std::{
    collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::PathBuf,
    process::Command as Process, time::Duration,
};
const KEY: [u8; 32] = [149; 32];
struct Fixture {
    _temp: tempfile::TempDir,
    _application_lock: codeswitch_storage::RetainedApplicationLock,
    service: CoordinatorService,
    session: CoreSession,
    _blobs: BlobStore,
    _source: PathBuf,
    root: PathBuf,
    _database: PathBuf,
    requests: Vec<PrepareAssignmentWorkspaceRequest>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        assert!(Process::new("git")
            .args(["init", "-q"])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        fs::write(source.join("app.txt"), "original captured bytes\n").unwrap();
        let database = temp.path().join("projects.db");
        let (mut service, session, application_lock) =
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
            root: temp.path().join("volumes"),
            _temp: temp,
            _application_lock: application_lock,
            service,
            session,
            _blobs: blobs,
            _source: source,
            _database: database,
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

fn request(job: &WorkspacePreparationView) -> WorkerQualificationRequest {
    WorkerQualificationRequest {
        job_id: job.job_id,
        expected_job_revision: job.revision,
        after: None,
        limit: 8,
    }
}

fn measure(f: &Fixture, job: &WorkspacePreparationView, id: Uuid, role: AdmissionRole) {
    let observation = ConnectionObservation {
        provider: ProviderKind::Codex,
        installed: true,
        version: Some("0.153.4".into()),
        authentication: AuthenticationState::Authenticated,
        auth_mode: ConnectionAuthMode::Subscription,
        account_fingerprint: Some("a".repeat(64)),
        account_label: None,
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Synthetic history fixture".into(),
    };
    let existing = f.service.connections().unwrap();
    let registry = if existing.connections.is_empty() {
        f.service
            .update_connection(
                &ConnectionCommand {
                    command_id: "qualification-fixture-connect".into(),
                    expected_revision: existing.revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: ProviderKind::Codex,
                        expected_fingerprint: "a".repeat(64),
                        expected_runtime_version: "0.153.4".into(),
                    },
                },
                Some(&observation),
            )
            .unwrap()
    } else {
        existing
    };
    let connection = &registry.connections[0];
    let profile_id = Uuid::new_v4();
    let admission = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let revision = admission
        .policies
        .get(&job.project_id)
        .map_or(1, |p| p.revision + 1);
    AdmissionService::new(&f.service.store)
        .update_setting(
            &f.session,
            &format!("policy-{id}"),
            admission.revision,
            &Actor::User,
            AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                project_id: job.project_id,
                revision,
                allowed_profiles: [profile_id].into(),
                allow_unattended: false,
                max_active_attempts: 1,
                max_total_attempts: 1,
            }),
        )
        .unwrap();
    let root = f._temp.path().canonicalize().unwrap();
    let runtime = root.join(format!("runtime-{id}"));
    let helper = root.join(format!("helper-{id}"));
    for path in [&runtime, &helper] {
        fs::write(path, b"#!/bin/sh\nexit 99\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let binding = ConnectionBinding {
        id: connection.id.parse().unwrap(),
        generation: connection.generation,
        provider: ProviderKind::Codex,
        account_fingerprint: connection.account_fingerprint.clone(),
        runtime_version: connection.version.clone(),
        configuration_digest: "b".repeat(64),
    };
    let launch = WorkerLaunchConfiguration {
        helper_path: helper,
        command: RunnerCommand {
            program: runtime,
            arguments: vec!["app-server".into()],
            working_directory: root.clone(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 5000,
            max_runtime_ms: 60_000,
            stop_grace_ms: 100,
            max_output_bytes: 8192,
            io_mode: RunnerIoMode::Duplex,
        },
        profile: SessionProfile::new(
            ProviderKind::Codex,
            "0.153.4".into(),
            "b".repeat(64),
            root,
            "fixture".into(),
            if role == AdmissionRole::Worker {
                SessionAccess::WorkspaceWrite
            } else {
                SessionAccess::ReadOnly
            },
        )
        .unwrap(),
        app_version: "0.1.0".into(),
        client_message_id: Uuid::new_v4(),
        handshake_timeout: Duration::from_secs(3),
    };
    let target = QualificationTarget {
        id,
        profile_id,
        job_id: job.job_id,
        project_id: job.project_id,
        policy_revision: revision,
        connection: binding,
        role,
        enabled_surfaces: Default::default(),
        valid_for_ms: 60_000,
    };
    let observed = f
        .service
        .qualification()
        .measure_launch(&f.session, &format!("measure-{id}"), &target, &launch)
        .unwrap();
    f.service
        .qualification()
        .record_measurement(&f.session, &observed)
        .unwrap();
}

#[test]
fn no_evidence_read_is_bounded_current_and_has_no_writes() {
    let f = Fixture::new();
    let job = f.create(0);
    let before = audit(&f, &job);
    let page = f
        .service
        .worker_qualification_history(&f.session, &request(&job))
        .unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.required_gates.len(), 17);
    assert_eq!(page.scanned_records, 0);
    assert!(page.next_cursor.is_none());
    assert!(page.read_only);
    assert!(!page.execution_available);
    assert_eq!(page.binding.assignment_id, job.request.assignment_id);
    assert_eq!(before, audit(&f, &job));
    let mut stale = request(&job);
    stale.expected_job_revision += 1;
    assert!(f
        .service
        .worker_qualification_history(&f.session, &stale)
        .is_err());
    stale = request(&job);
    stale.limit = 17;
    assert!(f
        .service
        .worker_qualification_history(&f.session, &stale)
        .is_err());
}

#[test]
fn measured_and_revoked_history_is_authenticated_sanitized_and_non_enrolling() {
    let f = Fixture::new();
    let job = f.create(0);
    let id = Uuid::new_v4();
    measure(&f, &job, id, AdmissionRole::Worker);
    f.service
        .qualification()
        .revoke(&f.session, id, 1, "revoke-for-history")
        .unwrap();
    let before = audit(&f, &job);
    let page = f
        .service
        .worker_qualification_history(&f.session, &request(&job))
        .unwrap();
    let item = &page.items[0];
    assert_eq!(item.id, id);
    assert_eq!(item.revision, 2);
    assert!(item.revoked);
    assert!(item.issues.contains(&QualificationIssue::Revoked));
    assert_eq!(item.observed_gates.len(), 2);
    assert_eq!(item.missing_gates.len(), 15);
    assert_eq!(item.sources.len(), 2);
    assert!(item
        .binding_issues
        .contains(&QualificationBindingIssue::WorkspaceUnavailable));
    let json = serde_json::to_string(&page).unwrap();
    for secret_field in [
        "accountFingerprint",
        "configurationDigest",
        "runtime-",
        "helper-",
        "arguments",
        "environment",
        "workingDirectory",
    ] {
        assert!(!json.contains(secret_field), "{secret_field}");
    }
    assert!(!page.execution_available);
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
    assert_eq!(before, audit(&f, &job));
}

#[test]
fn history_filters_worker_job_and_authenticates_cursor_bounds_scope_and_core() {
    let f = Fixture::new();
    let first = f.create(0);
    let second = f.create(1);
    measure(&f, &first, Uuid::from_u128(10), AdmissionRole::Supervisor);
    measure(&f, &second, Uuid::from_u128(20), AdmissionRole::Worker);
    measure(&f, &first, Uuid::from_u128(30), AdmissionRole::Worker);
    measure(&f, &first, Uuid::from_u128(40), AdmissionRole::Worker);
    let mut query = request(&first);
    query.limit = 1;
    let page = f
        .service
        .worker_qualification_history(&f.session, &query)
        .unwrap();
    assert_eq!(page.items[0].id, Uuid::from_u128(30));
    assert_eq!(page.scanned_records, 3);
    query.after = page.next_cursor.clone();
    let final_page = f
        .service
        .worker_qualification_history(&f.session, &query)
        .unwrap();
    assert_eq!(final_page.items[0].id, Uuid::from_u128(40));
    assert!(final_page.next_cursor.is_none());
    let mut wrong = query.clone();
    wrong.job_id = second.job_id;
    assert!(f
        .service
        .worker_qualification_history(&f.session, &wrong)
        .is_err());
    let mut cursor: serde_json::Value =
        serde_json::from_str(query.after.as_ref().unwrap()).unwrap();
    cursor["upper"] = format!("{PREFIX}{}", Uuid::from_u128(99)).into();
    wrong = query.clone();
    wrong.after = Some(cursor.to_string());
    assert!(f
        .service
        .worker_qualification_history(&f.session, &wrong)
        .is_err());
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .worker_qualification_history(&restarted, &query)
        .is_err());
    assert!(f
        .service
        .worker_qualification_history(&f.session, &request(&first))
        .is_err());
}

#[test]
fn forged_projection_does_not_become_history() {
    let f = Fixture::new();
    let job = f.create(0);
    let id = Uuid::new_v4();
    measure(&f, &job, id, AdmissionRole::Worker);
    let key = format!("{PREFIX}{id}");
    let mut projection = f
        .service
        .store
        .load_projection(&key)
        .unwrap()
        .unwrap()
        .value;
    projection["revision"] = 2.into();
    projection["revoked"] = true.into();
    projection["revocationCommand"] = "forged".into();
    f.service
        .store
        .commit(&key, 1, "forged", &projection, &[])
        .unwrap();
    assert!(f
        .service
        .worker_qualification_history(&f.session, &request(&job))
        .is_err());
}

#[test]
fn empty_partial_scan_retains_a_cursor_and_finds_later_worker_evidence() {
    let f = Fixture::new();
    let job = f.create(0);
    for n in 1..=64 {
        measure(&f, &job, Uuid::from_u128(n), AdmissionRole::Supervisor);
    }
    measure(&f, &job, Uuid::from_u128(65), AdmissionRole::Worker);
    let mut query = request(&job);
    let first = f
        .service
        .worker_qualification_history(&f.session, &query)
        .unwrap();
    assert!(first.items.is_empty());
    assert_eq!(first.scanned_records, 64);
    query.after = Some(first.next_cursor.unwrap());
    let second = f
        .service
        .worker_qualification_history(&f.session, &query)
        .unwrap();
    assert_eq!(second.items[0].id, Uuid::from_u128(65));
    assert_eq!(second.scanned_records, 1);
    assert!(second.next_cursor.is_none());
}

#[test]
fn stopped_team_cannot_be_read_as_the_current_worker_selection() {
    use crate::plans::{PlanActor, PlanCommand, PlanOperation};
    let f = Fixture::new();
    let job = f.create(0);
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(job.team_id)
        .unwrap()
        .unwrap();
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: "stop-before-history".into(),
                expected_revision: team.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Stop,
            },
        )
        .unwrap();
    assert!(f
        .service
        .worker_qualification_history(&f.session, &request(&job))
        .is_err());
}

#[test]
fn renderer_request_rejects_measurement_or_enrollment_fields() {
    let value = serde_json::json!({"jobId": Uuid::new_v4(), "expectedJobRevision": 1,
        "after": null, "limit": 8, "measure": true, "executionAvailable": true});
    assert!(serde_json::from_value::<WorkerQualificationRequest>(value).is_err());
}

fn audit(f: &Fixture, job: &WorkspacePreparationView) -> (usize, usize, u64) {
    (
        f.service
            .store
            .replay("application:native-qualification", 0, 1000)
            .unwrap()
            .len(),
        f.service
            .store
            .replay(&job.project_id.to_string(), 0, 1000)
            .unwrap()
            .len(),
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
    )
}
