//! Reuses the original synthetic artifact owner fixture. No native APFS, Keychain,
//! helper, provider or command execution occurs in these tests.
use super::*;
use crate::plans::{PlanActor, PlanCommand, PlanOperation, PlanRegistry};
use crate::project_checks::{artifact_requests::*, *};
use serde_json::json;

// Every fresh request uses the actual retained bounded namespace producer.
// This helper never supplies a proof or changes the original request/timeout.
pub(super) trait InspectedArtifactCheckRequest {
    fn request_inspected(
        &self,
        session: &CoreSession,
        request: &ArtifactCheckRequest,
    ) -> crate::Result<ArtifactCheckReceipt>;
}
impl InspectedArtifactCheckRequest for ArtifactCheckRequests<'_> {
    fn request_inspected(
        &self,
        session: &CoreSession,
        request: &ArtifactCheckRequest,
    ) -> crate::Result<ArtifactCheckReceipt> {
        let mut original = self.prepare_user(
            session,
            request,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )?;
        for _ in 0..16_384 {
            if original.progress().complete {
                return original.submit();
            }
            original.advance()?;
        }
        Err(crate::Error::InvalidState(
            "Bounded artifact-check fixture inspection did not complete".into(),
        ))
    }
}

pub(super) fn publish(f: &Fixture) -> WorkerArtifactRecord {
    let mut artifact = None;
    f.prepared(|workspace, job| {
        fs::write(
            workspace.root().join("app.txt"),
            b"exact output under test\n",
        )
        .unwrap();
        let command = f.command(workspace, job, "check-input");
        let service = f.service.worker_artifacts();
        let mut owner = service.owner(
            &f.session,
            &command,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        artifact = Some(finish(&mut owner).record);
        Ok(())
    });
    artifact.unwrap()
}
fn definition() -> CheckDefinition {
    CheckDefinition {
        title: "Fixture unit checks".into(),
        purpose: "A literal approved command definition".into(),
        kind: CheckKind::Test,
        program: "pnpm".into(),
        args: vec!["test".into(), "".into(), "literal spaces".into()],
        relative_cwd: ".".into(),
        timeout_ms: 10_000,
        target: CheckTarget::Worker,
        required_environment_names: vec!["CI".into()],
        network: CheckNetwork::Denied,
    }
}
fn catalog(f: &Fixture) -> ProjectCheckCatalogView {
    let project = f.service.project_catalog(&f.session).unwrap();
    f.service
        .project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.requests[0].selection.expected_project_id,
                expected_project_revision: project.project_revision,
            },
        )
        .unwrap()
}
pub(super) fn change(f: &Fixture, operation: ProjectCheckOperation) -> ProjectCheckReceipt {
    let c = catalog(f);
    f.service
        .change_project_check_catalog(
            &f.session,
            &ProjectCheckMutationRequest {
                command_id: Uuid::new_v4(),
                expected_project_id: c.project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.catalog_revision,
                operation,
            },
        )
        .unwrap()
}
pub(super) fn request(f: &Fixture, artifact: &WorkerArtifactRecord) -> ArtifactCheckRequest {
    let id = Uuid::new_v4();
    let proposed = change(
        f,
        ProjectCheckOperation::Propose {
            check_id: id,
            expected_definition_revision: 0,
            definition: definition(),
        },
    );
    let approved = change(
        f,
        ProjectCheckOperation::Approve {
            check_id: id,
            definition_revision: proposed.definition_revision,
            definition_hash: proposed.definition_hash,
        },
    );
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(artifact.source.job.team_id)
        .unwrap()
        .unwrap();
    let plan = team.approved.unwrap();
    ArtifactCheckRequest {
        command_id: Uuid::new_v4(),
        selection: artifact.source.job.request.selection.clone(),
        expected_project_revision: catalog(f).project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: plan.revision,
        approved_plan_hash: plan.content_hash,
        assignment_id: artifact.source.job.request.assignment_id,
        assignment_generation: artifact.source.job.request.assignment_generation,
        artifact: ArtifactCheckPin::from_record(artifact),
        check: ApprovedCheckPin {
            check_id: id,
            catalog_revision: approved.catalog_revision,
            definition_revision: approved.definition_revision,
            definition_hash: approved.definition_hash,
            authorization_generation: approved.authorization_generation,
        },
    }
}
pub(super) fn stop(f: &Fixture, request: &ArtifactCheckRequest) {
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(request.selection.expected_team_id)
        .unwrap()
        .unwrap();
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: team.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Stop,
            },
        )
        .unwrap();
}
fn index_key(r: &ArtifactCheckRequest) -> String {
    format!(
        "artifact.check.index.v1.{}",
        r.selection.expected_project_id
    )
}
fn intent_key(r: &ArtifactCheckRequest) -> String {
    format!("artifact.check.request.v1.{}", r.command_id)
}
struct Override;
impl Override {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        hooks::PROJECTION.replace(Some((key, value)));
        Self
    }
}
impl Drop for Override {
    fn drop(&mut self) {
        hooks::PROJECTION.replace(None);
    }
}

#[test]
fn check_intent_binds_real_published_bytes_and_exact_original_user_approval_without_execution() {
    let f = Fixture::new();
    let artifact = publish(&f);
    let r = request(&f, &artifact);
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap();
    let baseline = CaptureArchiveService::new(&f.service.store)
        .selection(r.selection.expected_project_id)
        .unwrap();
    // Neither the producer source nor the encrypted blobs are available to this
    // metadata-only request path. No source path is retained in the intent.
    fs::rename(&f.root, f._temp.path().join("unavailable-volumes")).unwrap();
    fs::rename(
        f._temp.path().join("blobs"),
        f._temp.path().join("unavailable-blobs"),
    )
    .unwrap();
    let service = f.service.artifact_check_requests();
    let saved = service.request_inspected(&f.session, &r).unwrap();
    assert_eq!(saved.record.state, ArtifactCheckState::PendingPrerequisites);
    assert_eq!(
        saved.record.workspace_requirement,
        CheckWorkspaceRequirement::SeparateValidationAllocation
    );
    assert_eq!(
        saved.record.request.artifact,
        ArtifactCheckPin::from_record(&artifact)
    );
    assert_eq!(
        saved.record.definition.definition.args,
        vec!["test", "", "literal spaces"]
    );
    assert_eq!(saved.record.requested_by.actor, CheckProvenanceActor::User);
    assert_eq!(
        saved.record.definition.approved_by.actor,
        CheckProvenanceActor::User
    );
    assert_eq!(
        saved.record.artifact_publication.command_id,
        format!("artifact:{}:4", artifact.artifact_id)
    );
    assert_eq!(saved.record.source_job_id, artifact.source.job.job_id);
    assert!(!saved.execution_available && !saved.record.execution_available && !saved.duplicate);
    let view = service.inspect(&f.session, r.command_id).unwrap();
    assert_eq!(
        view.blockers,
        vec![
            ArtifactCheckBlocker::SeparateValidationAllocationRequired,
            ArtifactCheckBlocker::NativeCheckAdmissionRequired
        ]
    );
    assert!(!view.execution_available);
    let text = serde_json::to_string(&saved).unwrap();
    assert!(!text.contains(f.root.to_str().unwrap()));
    assert_eq!(
        json!(execution),
        json!(ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap())
    );
    assert_eq!(
        json!(lifecycle),
        json!(WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()
            .unwrap())
    );
    assert_eq!(
        json!(baseline),
        json!(CaptureArchiveService::new(&f.service.store)
            .selection(r.selection.expected_project_id)
            .unwrap())
    );
}
#[test]
fn lost_ack_and_exact_retry_return_one_immutable_intent_even_after_stop() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let service = f.service.artifact_check_requests();
    hooks::LOST_ACK.replace(true);
    assert!(service.request_inspected(&f.session, &r).is_err());
    let original = service
        .receipt(&f.session, r.selection.expected_project_id, r.command_id)
        .unwrap()
        .unwrap();
    let events = f
        .service
        .store
        .replay(&format!("artifact-check-request:{}", r.command_id), 0, 10)
        .unwrap();
    stop(&f, &r);
    let retried = service.request_inspected(&f.session, &r).unwrap();
    assert!(retried.duplicate);
    assert_eq!(json!(original.record), json!(retried.record));
    assert_eq!(
        events,
        f.service
            .store
            .replay(&format!("artifact-check-request:{}", r.command_id), 0, 10)
            .unwrap()
    );
    assert!(service
        .inspect(&f.session, r.command_id)
        .unwrap()
        .blockers
        .contains(&ArtifactCheckBlocker::PlanOrAssignmentChanged));
    let mut altered = r.clone();
    altered.check.definition_hash = "1".repeat(64);
    assert!(service.request_inspected(&f.session, &altered).is_err());
}
#[test]
fn fresh_core_can_only_read_original_history_and_reports_origin_change() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let before = f
        .service
        .artifact_check_requests()
        .request_inspected(&f.session, &r)
        .unwrap();
    let store = Store::open(&f.database, &KEY).unwrap();
    let service = CoordinatorService::new(store);
    let current = service.begin_execution_lifecycle().unwrap();
    let checks = service.artifact_check_requests();
    assert!(checks
        .receipt(&f.session, r.selection.expected_project_id, r.command_id)
        .is_err());
    let after = checks
        .receipt(&current, r.selection.expected_project_id, r.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(json!(before.record), json!(after.record));
    let view = checks.inspect(&current, r.command_id).unwrap();
    assert!(view
        .blockers
        .contains(&ArtifactCheckBlocker::OriginatingCoreChanged));
    assert!(!view.execution_available);
}
#[test]
fn disabled_revoked_reapproved_and_new_definition_never_restore_old_request_eligibility() {
    for transition in ["disable", "revoke", "reapprove", "propose"] {
        let f = Fixture::new();
        let a = publish(&f);
        let r = request(&f, &a);
        let service = f.service.artifact_check_requests();
        service.request_inspected(&f.session, &r).unwrap();
        let operation = if transition == "propose" {
            ProjectCheckOperation::Propose {
                check_id: r.check.check_id,
                expected_definition_revision: r.check.definition_revision,
                definition: definition(),
            }
        } else if transition == "revoke" {
            ProjectCheckOperation::Revoke {
                check_id: r.check.check_id,
                definition_revision: r.check.definition_revision,
                definition_hash: r.check.definition_hash.clone(),
            }
        } else {
            ProjectCheckOperation::Disable {
                check_id: r.check.check_id,
                definition_revision: r.check.definition_revision,
                definition_hash: r.check.definition_hash.clone(),
            }
        };
        change(&f, operation);
        if transition == "reapprove" {
            change(
                &f,
                ProjectCheckOperation::Approve {
                    check_id: r.check.check_id,
                    definition_revision: r.check.definition_revision,
                    definition_hash: r.check.definition_hash.clone(),
                },
            );
        }
        assert!(
            service
                .inspect(&f.session, r.command_id)
                .unwrap()
                .blockers
                .contains(&ArtifactCheckBlocker::CheckApprovalChangedOrUnavailable),
            "{transition}"
        );
        let mut fresh = r.clone();
        fresh.command_id = Uuid::new_v4();
        assert!(service.request_inspected(&f.session, &fresh).is_err());
    }
}
#[test]
fn unapproved_integration_target_or_arbitrary_check_identity_cannot_create_intent() {
    let f = Fixture::new();
    let a = publish(&f);
    let mut r = request(&f, &a);
    let mut d = definition();
    d.target = CheckTarget::Integration;
    let proposed = change(
        &f,
        ProjectCheckOperation::Propose {
            check_id: r.check.check_id,
            expected_definition_revision: 1,
            definition: d,
        },
    );
    r.check.catalog_revision = proposed.catalog_revision;
    r.check.definition_revision = proposed.definition_revision;
    r.check.definition_hash = proposed.definition_hash.clone();
    r.check.authorization_generation = proposed.authorization_generation;
    assert!(f
        .service
        .artifact_check_requests()
        .request_inspected(&f.session, &r)
        .is_err());
    let approved = change(
        &f,
        ProjectCheckOperation::Approve {
            check_id: r.check.check_id,
            definition_revision: proposed.definition_revision,
            definition_hash: proposed.definition_hash,
        },
    );
    r.check.catalog_revision = approved.catalog_revision;
    r.check.authorization_generation = approved.authorization_generation;
    assert!(f
        .service
        .artifact_check_requests()
        .request_inspected(&f.session, &r)
        .is_err());
    r.check.check_id = Uuid::new_v4();
    assert!(f
        .service
        .artifact_check_requests()
        .request_inspected(&f.session, &r)
        .is_err());
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
}
#[test]
fn exact_current_assignment_plan_selection_and_artifact_pins_are_all_required() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let mut variants = Vec::new();
    let mut v = r.clone();
    v.assignment_generation += 1;
    variants.push(v);
    let mut v = r.clone();
    v.assignment_id = f.requests[1].assignment_id;
    variants.push(v);
    let mut v = r.clone();
    v.approved_plan_hash = "a".repeat(64);
    variants.push(v);
    let mut v = r.clone();
    v.expected_team_revision += 1;
    variants.push(v);
    let mut v = r.clone();
    v.selection.expected_team_id = Uuid::new_v4();
    variants.push(v);
    let mut v = r.clone();
    v.selection.expected_selection_revision += 1;
    variants.push(v);
    let mut v = r.clone();
    v.expected_project_revision += 1;
    variants.push(v);
    let mut v = r.clone();
    v.artifact.archive_digest = "a".repeat(64);
    variants.push(v);
    let mut v = r.clone();
    v.artifact.working_tree_digest = "b".repeat(64);
    variants.push(v);
    let mut v = r.clone();
    v.artifact.artifact_id = Uuid::new_v4();
    variants.push(v);
    let mut v = r.clone();
    v.check.authorization_generation += 1;
    variants.push(v);
    for wrong in variants {
        assert!(f
            .service
            .artifact_check_requests()
            .request_inspected(&f.session, &wrong)
            .is_err());
    }
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
}
#[test]
fn newly_required_dependency_cannot_reuse_pre_dependency_artifact_as_consumed_output() {
    let f = Fixture::new();
    let a = publish(&f);
    let mut r = request(&f, &a);
    let plans = PlanRegistry::new(&f.service.store);
    let team = plans
        .snapshot(r.selection.expected_team_id)
        .unwrap()
        .unwrap();
    let approved = team.approved.unwrap();
    let other = approved
        .assignments
        .iter()
        .find(|a| a.id != r.assignment_id)
        .unwrap()
        .id;
    let assignments = approved
        .assignments
        .iter()
        .map(|a| crate::plans::AssignmentProposal {
            id: a.id,
            worker_id: a.worker_id,
            provider: a.provider,
            title: a.title.clone(),
            scope: a.scope.clone(),
            deliverables: a.deliverables.clone(),
            acceptance_checks: a.acceptance_checks.clone(),
            depends_on: if a.id == r.assignment_id {
                vec![other]
            } else {
                vec![]
            },
        })
        .collect();
    let drafted = plans
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: team.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Propose {
                    expected_draft_revision: team.draft_revision,
                    assignments,
                },
            },
        )
        .unwrap()
        .snapshot;
    let draft = drafted.draft.unwrap();
    let current = plans
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: drafted.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Approve {
                    draft_revision: draft.revision,
                    content_hash: draft.content_hash,
                },
            },
        )
        .unwrap()
        .snapshot;
    let plan = current.approved.unwrap();
    r.expected_team_revision = current.revision;
    r.approved_plan_revision = plan.revision;
    r.approved_plan_hash = plan.content_hash;
    r.assignment_generation = plan
        .assignments
        .iter()
        .find(|a| a.id == r.assignment_id)
        .unwrap()
        .generation;
    let err = f
        .service
        .artifact_check_requests()
        .request_inspected(&f.session, &r)
        .unwrap_err();
    assert!(err.to_string().contains(
        "Check request requires authenticated settled output for the exact current assignment"
    ));
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
}
#[test]
fn optional_new_artifact_version_does_not_replace_or_invalidate_pinned_old_version() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let artifacts = f.service.worker_artifacts();
        let c = f.command(workspace, job, "optional-one");
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let first = finish(&mut owner).record;
        let r = request(&f, &first);
        let checks = f.service.artifact_check_requests();
        checks.request_inspected(&f.session, &r)?;
        fs::write(
            workspace.root().join("app.txt"),
            b"optional second output\n",
        )
        .unwrap();
        let c2 = f.command(workspace, job, "optional-two");
        let mut second = artifacts.owner(
            &f.session,
            &c2,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert_eq!(finish(&mut second).record.revision, 2);
        let view = checks.inspect(&f.session, r.command_id)?;
        assert_eq!(view.receipt.record.request.artifact.revision, 1);
        assert_eq!(view.blockers.len(), 2);
        Ok(())
    });
}
#[test]
fn committed_but_unsettled_artifact_and_rolled_back_publication_heads_are_rejected() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let artifacts = f.service.worker_artifacts();
        let c = f.command(workspace, job, "unsettled");
        let mut owner = artifacts.owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        while owner.progress().phase != ArtifactPhase::Committed {
            owner.advance()?;
        }
        let record = owner.progress().receipt.unwrap().record;
        let r = request(&f, &record);
        assert!(f
            .service
            .artifact_check_requests()
            .request_inspected(&f.session, &r)
            .is_err());
        finish(&mut owner);
        let head_key = head_key(workspace.binding().workspace_id);
        let _override = ProjectionOverride::set(head_key, None);
        assert!(f
            .service
            .artifact_check_requests()
            .request_inspected(&f.session, &r)
            .is_err());
        Ok(())
    });
}
#[test]
fn atomic_guards_reject_changes_between_authenticated_read_and_intent_commit() {
    for kind in [
        "project",
        "selection",
        "team",
        "core",
        "catalog",
        "definition",
        "artifact",
        "head",
    ] {
        let f = Fixture::new();
        let a = publish(&f);
        let r = request(&f, &a);
        let key = match kind {
            "project" => crate::service::PROJECTION_KEY.into(),
            "selection" => format!(
                "desktop.plan-selection.v1.{}",
                r.selection.expected_project_id
            ),
            "team" => crate::plans::projection_key(r.selection.expected_team_id),
            "core" => crate::execution::KEY.into(),
            "catalog" => format!(
                "project.check.catalog.v1.{}",
                r.selection.expected_project_id
            ),
            "definition" => format!(
                "project.check.definition.v1.{}.{}.{:03}",
                r.selection.expected_project_id, r.check.check_id, r.check.definition_revision
            ),
            "artifact" => format!("worker.artifact.journal.v1.{}", r.artifact.artifact_id),
            _ => format!("worker.artifact.head.v1.{}", a.source.job.workspace_id),
        };
        let prior = f
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .unwrap()
            .revision;
        hooks::DRIFT_KEY.replace(Some(key.clone()));
        assert!(
            f.service
                .artifact_check_requests()
                .request_inspected(&f.session, &r)
                .is_err(),
            "{kind}"
        );
        assert_eq!(
            f.service
                .store
                .load_projection(&key)
                .unwrap()
                .unwrap()
                .revision,
            prior + 1,
            "guard hook must actually mutate {kind}"
        );
        assert!(
            f.service
                .store
                .load_projection(&intent_key(&r))
                .unwrap()
                .is_none(),
            "{kind}"
        );
        assert!(
            f.service
                .store
                .load_projection(&index_key(&r))
                .unwrap()
                .is_none(),
            "{kind}"
        );
    }
}
#[test]
fn authenticated_receipts_reject_missing_changed_or_rolled_back_request_indexes() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    checks.request_inspected(&f.session, &r).unwrap();
    let original_index = f.service.store.load_projection(&index_key(&r)).unwrap();
    let mut second = r.clone();
    second.command_id = Uuid::new_v4();
    checks.request_inspected(&f.session, &second).unwrap();
    for (key, value) in [
        (index_key(&r), original_index),
        (index_key(&r), None),
        (intent_key(&r), None),
    ] {
        let _override = Override::set(key, value);
        assert!(checks
            .receipt(&f.session, r.selection.expected_project_id, r.command_id)
            .is_err());
        assert!(checks.request_inspected(&f.session, &r).is_err());
    }
    let mut projection = f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .unwrap();
    projection.value["record"]["definition"]["definition"]["args"] = json!(["unapproved"]);
    let _override = Override::set(intent_key(&r), Some(projection));
    assert!(checks.inspect(&f.session, r.command_id).is_err());
}
#[test]
fn request_limit_is_bounded_and_full_catalog_still_recovers_original_receipts() {
    let f = Fixture::new();
    let a = publish(&f);
    let mut r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    let first = r.clone();
    for _ in 0..MAX_REQUESTS_PER_PROJECT {
        checks.request_inspected(&f.session, &r).unwrap();
        r.command_id = Uuid::new_v4();
    }
    assert!(checks
        .request_inspected(&f.session, &r)
        .unwrap_err()
        .to_string()
        .contains("limit"));
    assert!(
        checks
            .request_inspected(&f.session, &first)
            .unwrap()
            .duplicate
    );
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
    assert_eq!(
        f.service
            .store
            .load_projection(&index_key(&r))
            .unwrap()
            .unwrap()
            .revision,
        MAX_REQUESTS_PER_PROJECT as u64
    );
}
#[test]
fn oversized_unknown_or_zero_identity_is_rejected_before_durable_intent() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    let mut bad = r.clone();
    bad.artifact.capture_digest = "a".repeat(40_000);
    assert!(checks.request_inspected(&f.session, &bad).is_err());
    let mut bad = r.clone();
    bad.command_id = Uuid::nil();
    assert!(checks.request_inspected(&f.session, &bad).is_err());
    let mut bad = r.clone();
    bad.expected_team_revision = 0;
    assert!(checks.request_inspected(&f.session, &bad).is_err());
    let mut value = json!(&r);
    value["program"] = json!("arbitrary shell");
    assert!(serde_json::from_value::<ArtifactCheckRequest>(value).is_err());
    assert!(checks
        .receipt(&f.session, r.selection.expected_project_id, r.command_id)
        .unwrap()
        .is_none());
}
#[test]
fn explicit_project_switch_preserves_original_receipt_without_current_eligibility() {
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    let original = checks.request_inspected(&f.session, &r).unwrap();
    let root = f._temp.path().join("different-project");
    fs::create_dir(&root).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    f.service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    let recovered = checks
        .receipt(&f.session, r.selection.expected_project_id, r.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(json!(original.record), json!(recovered.record));
    assert!(checks
        .inspect(&f.session, r.command_id)
        .unwrap()
        .blockers
        .contains(&ArtifactCheckBlocker::ProjectOrSelectionChanged));
    let mut new = r.clone();
    new.command_id = Uuid::new_v4();
    assert!(checks.request_inspected(&f.session, &new).is_err());
}

fn command_count(f: &Fixture) -> i64 {
    let c = rusqlite::Connection::open(&f.database).unwrap();
    c.pragma_update(
        None,
        "key",
        format!(
            "x'{}'",
            KEY.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ),
    )
    .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn native_request_inspection_is_required_and_stopped_original_cannot_publish() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    let before = command_count(&f);
    assert!(checks.request_user(&f.session, &r).is_err());
    assert_eq!(command_count(&f), before);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut original = checks.prepare_user(&f.session, &r, stop.clone()).unwrap();
    assert!(!original.progress().complete);
    original.advance().unwrap();
    stop.store(true, std::sync::atomic::Ordering::Release);
    assert!(original.advance().is_err());
    assert!(original.submit().is_err());
    assert!(original.progress().interrupted);
    assert_eq!(command_count(&f), before);
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
}
#[test]
fn original_ack_precedes_stop_and_project_deletion_fences_without_new_work() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let a = publish(&f);
        let r = request(&f, &a);
        let checks = f.service.artifact_check_requests();
        let original = checks.request_inspected(&f.session, &r).unwrap();
        let project = r.selection.expected_project_id;
        f.service
            .store
            .commit_with_inventory(
                &crate::project_lifecycle::project_lifecycle_key(project),
                0,
                &Uuid::new_v4().to_string(),
                &json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        assert!(crate::project_lifecycle::active_project_fence(&f.service.store, project).is_err());
        let before = command_count(&f);
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut historical = checks
            .prepare_user(&f.session, &r, stopped.clone())
            .unwrap();
        assert!(historical.progress().complete);
        let recovered = historical.submit().unwrap();
        assert!(recovered.duplicate);
        assert_eq!(json!(recovered.record), json!(original.record));
        let mut fresh = r.clone();
        fresh.command_id = Uuid::new_v4();
        assert!(checks.prepare_user(&f.session, &fresh, stopped).is_err());
        assert_eq!(command_count(&f), before);
    }
}
#[test]
fn native_request_inspection_rejects_core_drift_without_mutating_the_intent() {
    let f = Fixture::new();
    let a = publish(&f);
    let r = request(&f, &a);
    let checks = f.service.artifact_check_requests();
    let mut original = checks
        .prepare_user(
            &f.session,
            &r,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();
    original.advance().unwrap();
    f.service.begin_execution_lifecycle().unwrap();
    let before = command_count(&f);
    assert!(original.advance().is_err());
    assert!(original.submit().is_err());
    assert_eq!(command_count(&f), before);
    assert!(f
        .service
        .store
        .load_projection(&intent_key(&r))
        .unwrap()
        .is_none());
}
