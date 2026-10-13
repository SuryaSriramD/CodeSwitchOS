use super::*;
use crate::qualification::supervisor_tests::Fixture;
fn request(project: Uuid) -> PrepareSupervisorRequest {
    PrepareSupervisorRequest {
        command_id: "supervisor-user-request".into(),
        selection: ProductionSelectionRequest {
            expected_project_id: project,
            expected_selection_revision: 1,
            expected_team_id: Uuid::new_v4(),
        },
        expected_team_revision: 1,
        purpose: SupervisorPurpose::Planning {
            expected_objective_revision: 1,
            expected_draft_revision: 0,
        },
    }
}
#[test]
fn real_preparer_rejects_file_measurement_before_any_request_or_active_run() {
    let f = Fixture::new();
    let registration = f.unqualified_registration();
    let command = request(f.target.project_id);
    let before = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    assert!(f
        .service
        .prepare_supervisor_request(&f.session, &command, &registration, &AtomicBool::new(false))
        .is_err());
    assert_eq!(
        before,
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
    assert!(
        read_record(&f.service.store, id(&command.command_id, "request"))
            .unwrap()
            .is_none()
    );
}
#[test]
fn stopped_request_is_permanent_and_creates_no_intent() {
    let f = Fixture::new();
    let registration = f.unqualified_registration();
    let command = request(f.target.project_id);
    let stop = AtomicBool::new(true);
    assert!(f
        .service
        .prepare_supervisor_request(&f.session, &command, &registration, &stop)
        .is_err());
    assert!(stop.load(Ordering::Acquire));
    assert!(
        read_record(&f.service.store, id(&command.command_id, "request"))
            .unwrap()
            .is_none()
    );
}
#[test]
fn renderer_cannot_supply_actor_profile_or_run() {
    let mut value = serde_json::to_value(request(Uuid::new_v4())).unwrap();
    for key in ["actor", "profileId", "runId", "output", "recipient"] {
        value[key] = serde_json::json!("forged");
        assert!(serde_json::from_value::<PrepareSupervisorRequest>(value.clone()).is_err());
        value.as_object_mut().unwrap().remove(key);
    }
}
#[test]
fn deterministic_children_bind_parent_and_distinct_purpose() {
    assert_eq!(id("original", "run"), id("original", "run"));
    assert_ne!(id("original", "run"), id("changed", "run"));
    assert_ne!(id("original", "run"), id("original", "dispatch"));
    let mut command = request(Uuid::new_v4());
    command.command_id = "x".repeat(129);
    assert!(validate(&command).is_err());
}
/// The public entry still rejects these synthetic file measurements. These
/// encrypted fixtures enter the private post-qualification producer using the
/// pre-existing legacy profile test seam; they never create a native owner.
fn qualified_fixture() -> (
    Fixture,
    QualifiedSupervisorRegistration,
    PrepareSupervisorRequest,
) {
    use crate::{
        admission::{
            AdmissionSetting, NativeExecutionProfile, NativeProfileObservation,
            ProjectAdmissionPolicy,
        },
        plan_desktop::CreateProductionTeamRequest,
        Actor,
    };
    let mut f = Fixture::new();
    // The shared qualification fixture already creates this exact real project.
    // Reusing it preserves its ownership; a second CreateProject is invalid.
    let project = f.service.snapshot().unwrap().project.unwrap();
    assert_eq!(project.id.parse::<Uuid>().unwrap(), f.target.project_id);
    assert_eq!(
        project.root_path,
        f.launch.profile.cwd().display().to_string()
    );
    let admission = AdmissionService::new(&f.service.store);
    let policy_revision = admission.snapshot().unwrap().policies[&f.target.project_id].revision + 1;
    f.target.policy_revision = policy_revision;
    admission
        .update_setting(
            &f.session,
            "actual-project-policy",
            admission.snapshot().unwrap().revision,
            &Actor::User,
            AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                project_id: f.target.project_id,
                revision: policy_revision,
                allowed_profiles: [f.target.profile_id].into(),
                allow_unattended: false,
                max_active_attempts: 2,
                max_total_attempts: 2,
            }),
        )
        .unwrap();
    let profile = NativeExecutionProfile {
        id: f.target.profile_id,
        connection: f.target.connection.clone(),
        role: crate::admission::AdmissionRole::Supervisor,
        profile_hash: f.launch.profile.digest(),
        charge_exposure: codeswitch_providers::ChargeExposure::Unknown,
        expires_at_ms: chrono::Utc::now().timestamp_millis() as u64 + 60000,
        credential_precedence_evidence: Uuid::new_v4(),
        containment_evidence: Uuid::new_v4(),
        runtime_profile_evidence: Uuid::new_v4(),
        revoked: false,
    };
    admission
        .record_profile(
            &f.session,
            "synthetic-legacy-profile",
            admission.snapshot().unwrap().revision,
            NativeProfileObservation::observed_launch(
                profile,
                &f.launch.profile,
                &f.launch.command,
                &f.launch.policy,
            )
            .unwrap(),
        )
        .unwrap();
    let view = f
        .service
        .create_production_team(
            &f.session,
            &CreateProductionTeamRequest {
                command_id: "actual-team".into(),
                expected_project_id: f.target.project_id,
                expected_selection_revision: 0,
                objective: "Propose two test assignments".into(),
                supervisor_provider: codeswitch_providers::ProviderKind::Codex,
            },
        )
        .unwrap();
    let selection = view.selection.unwrap();
    let team = view.team.unwrap();
    let registration = f.unqualified_registration();
    let request = PrepareSupervisorRequest {
        command_id: "actual-supervisor-intent".into(),
        selection: ProductionSelectionRequest {
            expected_project_id: selection.project_id,
            expected_selection_revision: selection.revision,
            expected_team_id: selection.team_id,
        },
        expected_team_revision: team.revision,
        purpose: SupervisorPurpose::Planning {
            expected_objective_revision: team.objective_revision,
            expected_draft_revision: team.draft_revision,
        },
    };
    (f, registration, request)
}
#[test]
fn actual_planning_producer_seals_context_without_writer_or_model_dispatch() {
    let (f, registration, request) = qualified_fixture();
    let stop = AtomicBool::new(false);
    assert!(f
        .service
        .prepare_supervisor_request(&f.session, &request, &registration, &stop)
        .is_err());
    let prepared = f
        .service
        .prepare_supervisor_request_qualified(&f.session, &request, &registration, &stop)
        .unwrap();
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(state.runs.is_empty());
    assert_eq!(state.supervisor_runs.len(), 1);
    assert!(!prepared.view().execution_available);
    for stage in ["intent", "prepared"] {
        let primary = key(prepared.view().request_id);
        let original = child(prepared.view().request_id, stage);
        let proof = f
            .service
            .store
            .authenticated_command_projection(&primary, &original)
            .unwrap()
            .unwrap();
        let owner =
            codeswitch_storage::InventoryOwnership::project(prepared.view().project_id.to_string());
        assert_eq!(proof.ownership, owner);
        let receipt = f
            .service
            .store
            .load_command_evidence(&primary, &original)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.events.len(), 1);
        assert_eq!(
            f.service
                .store
                .event_ownership(receipt.events[0].sequence)
                .unwrap(),
            Some(owner)
        );
    }

    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .attempts
        .is_empty());
    let context = TeamContextService::new(&f.service.store)
        .supervisor_snapshot(prepared.view().run_id, prepared.view().action_id)
        .unwrap()
        .unwrap();
    assert!(context.recipient.is_none());
    assert!(context.package.manifest.binding.workspace_id.is_none());
    assert_eq!(
        context.package.manifest.content_hash,
        prepared.view().context_hash
    );
}

#[test]
fn context_declares_reads_only_for_explicit_profile_and_preserves_legacy_input_bytes() {
    let (f, registration, request) = qualified_fixture();
    let prepared = f
        .service
        .prepare_supervisor_request_qualified(
            &f.session,
            &request,
            &registration,
            &AtomicBool::new(false),
        )
        .unwrap();
    let record = read_record(&f.service.store, prepared.view().request_id)
        .unwrap()
        .unwrap();
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(request.selection.expected_team_id)
        .unwrap()
        .unwrap();
    let old = context_input(&team, &record);
    let unchanged = context_input_with_reads(&team, &record, false);
    let options = ContextOptions {
        max_bytes: 64 * 1024,
        excluded_event_ids: Default::default(),
    };
    let original_package = crate::context::compile(old, &options).unwrap();
    assert_eq!(
        serde_json::to_vec(&original_package).unwrap(),
        serde_json::to_vec(&crate::context::compile(unchanged, &options).unwrap()).unwrap()
    );
    let enabled = context_input_with_reads(&team, &record, true);
    let text = serde_json::to_string(&enabled.authority).unwrap();
    for required in [
        "codeswitch_team_snapshot",
        "codeswitch_evidence_read",
        "32 calls",
        "1024 argument bytes",
        "65536 result bytes",
        "1048576 total reply wire bytes",
        "untrusted data",
    ] {
        assert!(text.contains(required), "{required}");
    }
    assert!(!text.contains("No dynamic tools are available"));
    assert_eq!(enabled.binding, original_package.manifest.binding);
    assert!(enabled.evidence.is_empty());
    assert!(!prepared.view().execution_available);
}
#[test]
fn exact_prepared_retry_keeps_original_ids_and_changed_duplicate_cannot_rebind() {
    let (f, registration, request) = qualified_fixture();
    let stop = AtomicBool::new(false);
    let first = f
        .service
        .prepare_supervisor_request_qualified(&f.session, &request, &registration, &stop)
        .unwrap();
    let before = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let retry = f
        .service
        .prepare_supervisor_request_qualified(&f.session, &request, &registration, &stop)
        .unwrap();
    assert_eq!(value(first.view()).unwrap(), value(retry.view()).unwrap());
    assert_eq!(
        before,
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
    let mut changed = request;
    changed.purpose = SupervisorPurpose::Planning {
        expected_objective_revision: 1,
        expected_draft_revision: 99,
    };
    assert!(f
        .service
        .prepare_supervisor_request_qualified(&f.session, &changed, &registration, &stop)
        .is_err());
}
#[test]
fn saved_request_cannot_cross_a_core_restart_or_start_a_second_team_run() {
    let (f, registration, request) = qualified_fixture();
    let stop = AtomicBool::new(false);
    f.service
        .prepare_supervisor_request_qualified(&f.session, &request, &registration, &stop)
        .unwrap();
    let mut second = request.clone();
    second.command_id = "second-request".into();
    assert!(f
        .service
        .prepare_supervisor_request_qualified(&f.session, &second, &registration, &stop)
        .is_err());
    let authority = ExecutionAuthority::new(&f.service.store);
    let next = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap();
    assert!(f
        .service
        .prepare_supervisor_request_qualified(&next.session, &request, &registration, &stop)
        .is_err());
    assert_eq!(authority.snapshot().unwrap().supervisor_runs.len(), 1);
}

#[test]
fn exact_qualification_reference_is_pinned_even_when_launch_and_profile_are_identical() {
    let (f, registration, request) = qualified_fixture();
    let stop = AtomicBool::new(false);
    f.service
        .prepare_supervisor_request_qualified(&f.session, &request, &registration, &stop)
        .unwrap();
    let original = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    for change_id in [true, false] {
        let changed =
            crate::qualification::supervisor_tests::changed_reference(&registration, change_id);
        assert!(f
            .service
            .prepare_supervisor_request_qualified(&f.session, &request, &changed, &stop)
            .is_err());
        assert!(f
            .service
            .qualification()
            .validate_supervisor_registration(&f.session, &changed)
            .is_err());
        assert_eq!(
            original,
            value(
                &ExecutionAuthority::new(&f.service.store)
                    .snapshot()
                    .unwrap()
            )
            .unwrap()
        );
    }
}

fn current_supervisor_recipient(
    f: &crate::supervisor_instructions::tests::Fixture,
) -> InboxRecipient {
    TeamInboxService::new(&f.store)
        .recipients(&f.session, f.team)
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
}
#[test]
fn review_recipient_fence_rejects_prior_approved_plan_before_any_run_registration() {
    use crate::plans::PlanOperation;
    let f = crate::supervisor_instructions::tests::Fixture::new(
        codeswitch_providers::ChargeExposure::SubscriptionOnly,
        4,
    );
    let old_team = f.approved();
    let old_recipient = current_supervisor_recipient(&f);
    require_current_review_recipient(&f.store, &f.session, &old_team, &old_recipient).unwrap();
    f.plan(PlanOperation::UpdateObjective {
        objective: "Revised actual approved plan".into(),
    });
    let new_team = f.approved();
    let current = current_supervisor_recipient(&f);
    assert_ne!(
        old_recipient.approved_plan_revision,
        current.approved_plan_revision
    );
    assert!(
        require_current_review_recipient(&f.store, &f.session, &new_team, &old_recipient).is_err()
    );
    assert!(require_current_review_recipient(&f.store, &f.session, &old_team, &current).is_err());
    require_current_review_recipient(&f.store, &f.session, &new_team, &current).unwrap();
    assert!(ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .supervisor_runs
        .is_empty());
}
#[test]
fn review_recipient_fence_rejects_prior_generation_even_for_same_supervisor_id() {
    use crate::plans::PlanOperation;
    let f = crate::supervisor_instructions::tests::Fixture::new(
        codeswitch_providers::ChargeExposure::SubscriptionOnly,
        4,
    );
    f.approved();
    let old_recipient = current_supervisor_recipient(&f);
    f.plan(PlanOperation::ReplaceSupervisor {
        supervisor_id: f.supervisor,
        provider: codeswitch_providers::ProviderKind::Codex,
    });
    let new_team = f.approved();
    let current = current_supervisor_recipient(&f);
    assert_eq!(old_recipient.agent_id, current.agent_id);
    assert_ne!(old_recipient.generation, current.generation);
    assert!(
        require_current_review_recipient(&f.store, &f.session, &new_team, &old_recipient).is_err()
    );
    require_current_review_recipient(&f.store, &f.session, &new_team, &current).unwrap();
    assert!(ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .supervisor_runs
        .is_empty());
}
