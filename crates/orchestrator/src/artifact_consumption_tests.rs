//! Encrypted real A archives → explicit edge → original synthetic B owner →
//! normal worker setup/claim guards. No native storage/provider qualification.
use super::*;
use crate::artifact_dependencies::{self as dependencies, *};
use crate::managed_workspace::consumption::{self as consumption, *};
use crate::plans::PlanRegistry;
use crate::project_checks::artifact_requests::ArtifactCheckPin;
use crate::workspace_jobs::WorkspacePreparationStatus;
use codeswitch_workspace::VolumeCancellation;
use std::time::Duration;

#[path = "artifact_consumption_census_diagnostic.rs"]
mod census_diagnostic;

#[path = "artifact_dependencies_inventory_tests.rs"]
mod dependency_inventory;

fn producer(f: &Fixture, versions: usize) -> Vec<WorkerArtifactRecord> {
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    let mut records = vec![];
    f.service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            |workspace| {
                for i in 0..versions {
                    fs::write(
                        workspace.root().join("app.txt"),
                        format!("upstream version {i}\n"),
                    )
                    .unwrap();
                    fs::write(workspace.root().join("dependency.bin"), [0, 255, 17]).unwrap();
                    fs::set_permissions(
                        workspace.root().join("dependency.bin"),
                        fs::Permissions::from_mode(0o700),
                    )
                    .unwrap();
                    let command =
                        f.command(workspace, job.job_id, &format!("dependency-artifact-{i}"));
                    let mut owner = f.service.worker_artifacts().owner(
                        &f.session,
                        &command,
                        workspace,
                        &f.blobs,
                        &VolumeOperationOptions::default(),
                    )?;
                    records.push(finish(&mut owner).record);
                }
                Ok(())
            },
        )
        .unwrap();
    records
}
fn scope(f: &Fixture) -> DependencyScope {
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(f.requests[0].selection.expected_team_id)
        .unwrap()
        .unwrap();
    DependencyScope {
        selection: f.requests[0].selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: f.requests[0].approved_plan_revision,
        approved_plan_hash: f.requests[0].approved_plan_hash.clone(),
        producer_assignment_id: f.requests[0].assignment_id,
        producer_assignment_generation: f.requests[0].assignment_generation,
        consumer_assignment_id: f.requests[1].assignment_id,
        consumer_assignment_generation: f.requests[1].assignment_generation,
    }
}
fn select_command(f: &Fixture, record: &WorkerArtifactRecord) -> DependencyVersionCommand {
    DependencyVersionCommand {
        command_id: Uuid::new_v4(),
        scope: scope(f),
        expected_revision: 0,
        operation: DependencyVersionOperation::Select {
            artifact: ArtifactCheckPin::from_record(record),
        },
    }
}
fn select(f: &Fixture, record: &WorkerArtifactRecord) -> DependencyVersionReceipt {
    f.service
        .artifact_dependencies()
        .change_user(&f.session, &select_command(f, record))
        .unwrap()
}
fn change(
    f: &Fixture,
    selected: &DependencyVersionReceipt,
    invalidated: bool,
) -> DependencyVersionReceipt {
    let command = DependencyVersionCommand {
        command_id: Uuid::new_v4(),
        scope: scope(f),
        expected_revision: selected.record.revision,
        operation: if invalidated {
            DependencyVersionOperation::Invalidate {
                expected: selected.record.selection.clone(),
                reason: DependencyInvalidationReason::ContractChanged,
            }
        } else {
            DependencyVersionOperation::Withdraw {
                expected: selected.record.selection.clone(),
            }
        },
    };
    f.service
        .artifact_dependencies()
        .change_user(&f.session, &command)
        .unwrap()
}
fn dependent_job(f: &Fixture, receipt: &DependencyVersionReceipt) -> WorkspacePreparationView {
    f.service
        .assignment_workspaces()
        .create_with_dependency(
            &f.session,
            &f.requests[1],
            &f.root,
            &receipt.record.command.scope,
            &receipt.record.selection,
        )
        .unwrap()
}
fn with_dependent<R>(
    f: &Fixture,
    selected: &DependencyVersionReceipt,
    options: &VolumeOperationOptions,
    call: impl FnOnce(
        &mut DependencyWorkspaceOwner<
            '_,
            '_,
            crate::workspace_jobs::GuardedHeldMount<'_, '_, Mount>,
        >,
        &Fake,
    ) -> Result<R>,
) -> Result<R> {
    let job = dependent_job(f, selected);
    let fake = f.fake(job.job_id);
    let observer = fake.clone();
    f.service
        .assignment_workspaces()
        .with_dependency_owner_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            options,
            (fake.clone(), fake.clone(), fake),
            Arc::new(()),
            |owner| call(owner, &observer),
        )
}
fn complete(
    owner: &mut DependencyWorkspaceOwner<
        '_,
        '_,
        crate::workspace_jobs::GuardedHeldMount<'_, '_, Mount>,
    >,
) -> ArtifactConsumptionRecord {
    for _ in 0..6 {
        let p = owner.advance().unwrap();
        if p.record
            .as_ref()
            .is_some_and(|r| r.phase == ArtifactConsumptionPhase::Prepared)
            && owner.execution().is_ok()
        {
            return p.record.unwrap();
        }
    }
    panic!("bounded consume did not complete");
}
fn assert_selected(f: &Fixture, r: &DependencyVersionReceipt, selected: bool) {
    let view = f
        .service
        .artifact_dependencies()
        .status(&f.session, &r.record.command.scope)
        .unwrap();
    assert_eq!(view.selected_input_current, selected);
    assert!(!view.execution_available);
}
struct ProjectionOverride;
impl ProjectionOverride {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        dependencies::hooks::PROJECTION.replace(Some((key, value)));
        Self
    }
}
impl Drop for ProjectionOverride {
    fn drop(&mut self) {
        dependencies::hooks::PROJECTION.replace(None);
        dependencies::hooks::MISSING_RECEIPT.set(None);
        consumption::hooks::BEFORE_EFFECT.replace(None);
        consumption::hooks::MISSING_RECEIPT.set(None);
    }
}

#[test]
fn encrypted_first_use_preserves_common_capture_and_actual_independent_input() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let baseline = CaptureArchiveService::new(&f.service.store)
        .selection(a.source.job.project_id)
        .unwrap();
    let mut workspace_id = Uuid::nil();
    let record = with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            assert!(owner.execution().is_err());
            let r = complete(owner);
            workspace_id = r.workspace_id;
            assert_eq!(r.original_capture_id, a.source.job.capture_id);
            assert_eq!(r.original_snapshot_id, a.source.job.snapshot_id);
            let execution = owner.execution()?;
            assert_eq!(execution.snapshot_id(), a.snapshot_id());
            assert_ne!(execution.snapshot_id(), r.original_snapshot_id);
            assert_eq!(
                fs::read(execution.root().join("app.txt")).unwrap(),
                b"upstream version 0\n"
            );
            assert_eq!(
                fs::read(execution.root().join("dependency.bin")).unwrap(),
                [0, 255, 17]
            );
            let repo = git2::Repository::open(execution.root()).unwrap();
            assert!(repo.statuses(None).unwrap().is_empty());
            assert_eq!(
                repo.index()
                    .unwrap()
                    .get_path(Path::new("dependency.bin"), 0)
                    .unwrap()
                    .mode,
                0o100755
            );
            assert_ne!(
                repo.path(),
                a.source
                    .allocation
                    .workspace_scope
                    .canonical_path
                    .join(".git")
            );
            assert_eq!(fake.state.lock().unwrap().held, 1);
            assert!(!r.execution_available);
            Ok(r)
        },
    )
    .unwrap();
    let history = f
        .service
        .artifact_consumption_history(&f.session, workspace_id)
        .unwrap()
        .unwrap();
    assert!(history.history_only && !history.execution_available);
    assert_eq!(
        serde_json::to_value(history.record).unwrap(),
        serde_json::to_value(record).unwrap()
    );
    assert_eq!(
        CaptureArchiveService::new(&f.service.store)
            .selection(a.source.job.project_id)
            .unwrap(),
        baseline
    );
}
fn dependent_output(
    f: &Fixture,
    a: &WorkerArtifactRecord,
    selected: &DependencyVersionReceipt,
) -> WorkerArtifactRecord {
    with_dependent(
        f,
        selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let consumed = complete(owner);
            let execution = owner.execution()?;
            fs::write(execution.root().join("dependent.txt"), b"B uses A\n").unwrap();
            let command = f.command(&execution, consumed.job_id, "dependent-output");
            let mut output = f.service.worker_artifacts().owner(
                &f.session,
                &command,
                &execution,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            let record = finish(&mut output).record;
            assert_eq!(
                record.source.consumption,
                Some(consumption::pin(&consumed)?)
            );
            assert_eq!(record.source.job.snapshot_id, a.source.job.snapshot_id);
            assert_eq!(record.source.allocation.snapshot_id, a.snapshot_id());
            Ok(record)
        },
    )
    .unwrap()
}
fn candidate_request(
    f: &Fixture,
    a: &WorkerArtifactRecord,
    b: &WorkerArtifactRecord,
) -> crate::integration_candidate::IntegrationCandidateRequest {
    use crate::integration_candidate::{IntegrationArtifactPin, IntegrationCandidateRequest};
    let s = scope(f);
    IntegrationCandidateRequest {
        command_id: Uuid::new_v4(),
        selection: s.selection,
        expected_project_revision: s.expected_project_revision,
        expected_team_revision: s.expected_team_revision,
        approved_plan_revision: s.approved_plan_revision,
        approved_plan_hash: s.approved_plan_hash,
        artifacts: [a, b].map(|r| IntegrationArtifactPin {
            assignment_id: r.source.job.request.assignment_id,
            assignment_generation: r.source.job.request.assignment_generation,
            artifact: ArtifactCheckPin::from_record(r),
        }),
    }
}
#[test]
fn dependent_output_and_exact_candidate_keep_both_lineages() {
    use crate::integration_candidate::*;
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let b = dependent_output(&f, &a, &selected);
    let request = candidate_request(&f, &a, &b);
    let IntegrationCandidatePreparation::Prepared(mut pending) = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &request, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("fresh candidate");
    };
    let frozen = pending.publish(&f.blobs).unwrap();
    assert_eq!(frozen.record.outcome, IntegrationCandidateOutcome::Clean);
    assert_eq!(
        frozen.record.inputs.baseline.capture_id,
        a.source.job.capture_id
    );
    let opened = f
        .service
        .integration_candidates()
        .open(
            &f.session,
            a.source.job.project_id,
            request.command_id,
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap();
    assert!(opened
        .merge()
        .candidate()
        .unwrap()
        .files()
        .any(|(p, b, _)| p == "dependent.txt" && b == b"B uses A\n"));
}
#[test]
fn no_live_source_tree_is_reopened_for_consumption() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    fs::remove_dir_all(&a.source.allocation.workspace_scope.canonical_path).unwrap();
    fs::remove_dir_all(&f.source).unwrap();
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            assert_eq!(
                fs::read(owner.execution().unwrap().root().join("app.txt")).unwrap(),
                b"upstream version 0\n"
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn plain_create_and_ordinary_callback_never_implicitly_pick_dependency() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    assert!(f
        .service
        .assignment_workspaces()
        .create(&f.session, &f.requests[1], &f.root)
        .is_err());
    let job = dependent_job(&f, &selected);
    let fake = f.fake(job.job_id);
    assert!(f
        .service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            |_| -> Result<()> { panic!("must not enter ordinary callback") }
        )
        .is_err());
}
#[test]
fn lost_selection_ack_retains_exact_command_and_changed_payload_is_rejected() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 2);
    let c = select_command(&f, &a[0]);
    dependencies::hooks::LOST_ACK.set(true);
    assert!(f
        .service
        .artifact_dependencies()
        .change_user(&f.session, &c)
        .is_err());
    let receipt = f
        .service
        .artifact_dependencies()
        .receipt(&f.session, &c)
        .unwrap()
        .unwrap();
    assert!(receipt.duplicate);
    assert_eq!(receipt.record.revision, 1);
    assert!(
        f.service
            .artifact_dependencies()
            .change_user(&f.session, &c)
            .unwrap()
            .duplicate
    );
    let mut changed = c;
    changed.operation = DependencyVersionOperation::Select {
        artifact: ArtifactCheckPin::from_record(&a[1]),
    };
    assert!(f
        .service
        .artifact_dependencies()
        .change_user(&f.session, &changed)
        .is_err());
}
#[test]
fn optional_new_publication_preserves_old_selection_and_exact_consumed_bytes() {
    let f = Fixture::with_dependency(true);
    let versions = producer(&f, 2);
    let selected = select(&f, &versions[0]);
    assert_selected(&f, &selected, true);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            assert_eq!(
                fs::read(owner.execution().unwrap().root().join("app.txt")).unwrap(),
                b"upstream version 0\n"
            );
            Ok(())
        },
    )
    .unwrap();
    assert_selected(&f, &selected, true);
}
#[test]
fn replacement_withdrawal_and_invalidation_block_original_pin() {
    for invalidated in [false, true] {
        let f = Fixture::with_dependency(true);
        let a = producer(&f, 1).remove(0);
        let selected = select(&f, &a);
        f.service
            .store
            .commit(
                "unrelated",
                0,
                "unrelated",
                &serde_json::json!({"value":1}),
                &[],
            )
            .unwrap();
        let changed = change(&f, &selected, invalidated);
        assert_eq!(changed.record.revision, 2);
        assert_selected(&f, &selected, false);
        assert!(f
            .service
            .assignment_workspaces()
            .create_with_dependency(
                &f.session,
                &f.requests[1],
                &f.root,
                &selected.record.command.scope,
                &selected.record.selection
            )
            .is_err());
        assert!(f
            .service
            .artifact_dependencies()
            .receipt(&f.session, &selected.record.command)
            .unwrap()
            .is_some());
    }
}
#[test]
fn missing_and_rolled_back_edge_heads_cannot_hide_original_receipts() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let key = dependencies::edge_key(selected.record.edge_id);
    let old = f.service.store.load_projection(&key).unwrap();
    change(&f, &selected, true);
    for value in [None, old] {
        let _override = ProjectionOverride::set(key.clone(), value);
        assert!(f
            .service
            .artifact_dependencies()
            .status(&f.session, &scope(&f))
            .is_err());
    }
}
#[test]
fn mismatched_plan_generation_and_fabricated_artifact_pin_fail_closed() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let c = select_command(&f, &a);
    for n in 0..4 {
        let mut bad = c.clone();
        match n {
            0 => bad.scope.consumer_assignment_generation += 1,
            1 => bad.scope.approved_plan_hash = "0".repeat(64),
            2 => bad.scope.producer_assignment_id = Uuid::new_v4(),
            _ => {
                if let DependencyVersionOperation::Select { artifact } = &mut bad.operation {
                    artifact.archive_digest = "0".repeat(64);
                }
            }
        };
        assert!(f
            .service
            .artifact_dependencies()
            .change_user(&f.session, &bad)
            .is_err());
    }
}
#[test]
fn old_core_cannot_mutate_but_new_core_can_read_original_receipt_history() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .artifact_dependencies()
        .receipt(&f.session, &selected.record.command)
        .is_err());
    let read = f
        .service
        .artifact_dependencies()
        .receipt(&fresh, &selected.record.command)
        .unwrap()
        .unwrap();
    assert_eq!(read.source, selected.source);
    assert!(f
        .service
        .artifact_dependencies()
        .change_user(&f.session, &selected.record.command)
        .is_err());
}
#[test]
fn exact_consumption_ack_retries_do_not_repeat_materialization() {
    for revision in 1..=5 {
        let f = Fixture::with_dependency(true);
        let a = producer(&f, 1).remove(0);
        let selected = select(&f, &a);
        with_dependent(
            &f,
            &selected,
            &VolumeOperationOptions::default(),
            |owner, fake| {
                consumption::hooks::LOST_ACK.set(revision);
                let mut lost = false;
                for _ in 0..8 {
                    if owner.advance().is_err() {
                        lost = true;
                        assert!(owner.progress().persistence_pending);
                        break;
                    }
                }
                assert!(lost);
                assert_eq!(fake.state.lock().unwrap().held, 1);
                if revision == 4 {
                    // Evidence ACK loss is inside an entered lifecycle; fail closed.
                    assert!(owner.advance().is_err());
                    assert!(owner.execution().is_err());
                    return Err(Error::InvalidState("expected retained uncertainty".into()));
                }
                complete(owner);
                assert_eq!(fake.state.lock().unwrap().creates, 1);
                assert_eq!(fake.state.lock().unwrap().unlocks, 1);
                Ok(())
            },
        )
        .map_or_else(|_| assert_eq!(revision, 4), |_| assert_ne!(revision, 4));
    }
}
#[test]
fn stop_before_preparation_is_sticky_and_retains_owner_for_error_inspection() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let result = with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            owner.request_stop();
            assert!(owner.advance().is_err());
            assert!(owner.execution().is_err());
            assert!(owner.progress().record.is_none());
            assert_eq!(fake.state.lock().unwrap().held, 1);
            assert!(owner.advance().is_err());
            Err::<(), _>(Error::InvalidState("explicit stopped owner".into()))
        },
    );
    assert!(result.is_err());
}
#[test]
fn completed_receipt_ack_after_stop_does_not_restore_execution() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    assert!(with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            owner.advance()?;
            owner.advance()?;
            consumption::hooks::LOST_ACK.set(5);
            assert!(owner.advance().is_err());
            owner.request_stop();
            assert!(owner.advance().is_err());
            assert_eq!(owner.progress().record.unwrap().revision, 5);
            assert!(!owner.progress().persistence_pending);
            assert!(owner.execution().is_err());
            Err::<(), _>(Error::InvalidState("stopped".into()))
        }
    )
    .is_err());
}
#[test]
fn original_deadline_is_not_restarted_on_an_explicit_retry() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(150),
        ..Default::default()
    };
    assert!(with_dependent(&f, &selected, &options, |owner, fake| {
        owner.advance()?;
        std::thread::sleep(Duration::from_millis(170));
        assert!(owner.advance().is_err());
        assert!(owner.advance().is_err());
        assert_eq!(fake.state.lock().unwrap().held, 1);
        Err::<(), _>(Error::InvalidState("expired".into()))
    })
    .is_err());
}
#[test]
fn missing_pre_effect_journal_rejects_before_any_filesystem_mutation() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let _clear = ProjectionOverride;
    assert!(with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            let r = owner.advance()?.record.unwrap();
            owner.advance()?;
            let key = consumption::key(r.workspace_id);
            consumption::hooks::BEFORE_EFFECT.replace(Some(Box::new(move || {
                dependencies::hooks::PROJECTION.replace(Some((key, None)));
            })));
            assert!(owner.advance().is_err());
            let p = owner.progress();
            assert!(p.reconciliation_required);
            assert!(!p.retention.unwrap().mutation_attempted);
            assert_eq!(fake.state.lock().unwrap().held, 1);
            Err::<(), _>(Error::InvalidState("corruption fence".into()))
        }
    )
    .is_err());
}
#[test]
fn callback_return_is_history_and_original_job_cannot_be_relaunched() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let job = dependent_job(&f, &selected);
    let fake = f.fake(job.job_id);
    let receipt = f
        .service
        .assignment_workspaces()
        .with_dependency_owner_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            Arc::new(()),
            |owner| Ok(complete(owner)),
        )
        .unwrap();
    assert_eq!(fake.state.lock().unwrap().held, 0);
    assert_eq!(
        f.service
            .assignment_workspaces()
            .get(&f.session, job.job_id)
            .unwrap()
            .status,
        WorkspacePreparationStatus::OwnerEnded
    );
    assert!(f
        .service
        .assignment_workspaces()
        .with_dependency_owner_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            Arc::new(()),
            |_| Ok(())
        )
        .is_err());
    assert!(
        f.service
            .artifact_consumption_history(&f.session, receipt.workspace_id)
            .unwrap()
            .unwrap()
            .history_only
    );
}

fn prepared_worker(
    f: &Fixture,
    owner: &DependencyWorkspaceOwner<
        '_,
        '_,
        crate::workspace_jobs::GuardedHeldMount<'_, '_, Mount>,
    >,
) -> (
    crate::worker_request::PreparedAssignmentWorker,
    crate::worker_request::TrustedWorkerConfiguration,
) {
    let workspace = owner.execution().unwrap();
    let config = crate::worker_request::tests::synthetic_configuration_for(
        &f.service,
        &f.session,
        f._temp.path(),
        &workspace,
    );
    let job = owner.progress().record.unwrap().job_id;
    let request = crate::worker_request::PrepareAssignmentWorkerRequest {
        command_id: "dependent-worker".into(),
        job_id: job,
        expected_job_revision: f
            .service
            .assignment_workspaces()
            .get(&f.session, job)
            .unwrap()
            .revision,
    };
    let prepared = f
        .service
        .prepare_assignment_worker(
            &f.session,
            &request,
            &workspace,
            &config,
            &VolumeOperationOptions::default(),
        )
        .unwrap();
    (prepared, config)
}
fn frame_and_ack(
    f: &Fixture,
    prepared: &crate::worker_request::PreparedAssignmentWorker,
    config: &crate::worker_request::TrustedWorkerConfiguration,
    managed: &crate::admission::ManagedWorkerAdmission<'_, '_>,
) -> (
    crate::admission::AdmitRequest,
    codeswitch_providers::session::OutboundFrame,
) {
    use crate::admission::{AdmissionSetting, DirectedTurnAcknowledgment};
    use codeswitch_providers::session::{CodexSession, TurnIntent};
    let mut request = prepared.request().clone();
    let turn = managed.prepare_turn(&f.session, &request).unwrap();
    let mut protocol = CodexSession::new(config.launch.profile.clone()).unwrap();
    protocol.initialize("0.1.0").unwrap();
    protocol
        .receive(br#"{"id":0,"result":{"userAgent":"synthetic codex"}}"#)
        .unwrap();
    protocol.initialized_notification().unwrap();
    let open = protocol.open_session(None).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(open.bytes()).unwrap();
    protocol.receive(&serde_json::to_vec(&serde_json::json!({"id":1,"result":{"thread":{"id":"11111111-1111-4111-8111-111111111111"},"cwd":wire["params"]["cwd"],"model":"synthetic-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}})).unwrap()).unwrap();
    let message = turn.binding.action_id.clone();
    let frame = protocol
        .start_turn(
            TurnIntent::new(turn.binding, &config.launch.profile, turn.input, message).unwrap(),
        )
        .unwrap();
    let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
    let snapshot = admission.snapshot().unwrap();
    let ack = DirectedTurnAcknowledgment {
        id: Uuid::new_v4(),
        subject: request.subject.clone(),
        project_id: prepared.view().project_id,
        profile_id: request.profile_id,
        policy_revision: snapshot.policies[&prepared.view().project_id].revision,
        request_hash: frame.digest(),
        expires_at_ms: chrono::Utc::now().timestamp_millis() as u64 + 60_000,
        consumed_by: None,
    };
    admission
        .update_setting(
            &f.session,
            &Uuid::new_v4().to_string(),
            snapshot.revision,
            &Actor::User,
            AdmissionSetting::Acknowledge(ack.clone()),
        )
        .unwrap();
    request.acknowledgment_id = Some(ack.id);
    request.expected_revision = admission.snapshot().unwrap().revision;
    (request, frame)
}
#[test]
fn real_worker_setup_pins_consumption_context_without_inference() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let consumed = complete(owner);
            let (worker, _) = prepared_worker(&f, owner);
            let context = crate::context_delivery::ContextDeliveryService::new(&f.service.store)
                .snapshot(worker.view().run_id, worker.view().action_id)?
                .unwrap();
            let input: serde_json::Value =
                serde_json::from_str(&context.record.package.provider_input).unwrap();
            assert_eq!(
                input["authority"]["artifactPins"],
                serde_json::to_value(crate::worker_request::dependency_context_pins(Some(
                    &consumed
                ))?)
                .unwrap()
            );
            assert!(
                crate::runtime_policy::tests::fixture_admission(&f.service.store)
                    .snapshot()?
                    .attempts
                    .is_empty()
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn invalidation_after_setup_denies_new_admission_and_keeps_writer_unreleased() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            let (worker, config) = prepared_worker(&f, owner);
            let workspace = owner.execution()?;
            let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
            let managed = admission.managed_worker(workspace, VolumeOperationOptions::default())?;
            let (request, frame) = frame_and_ack(&f, &worker, &config, &managed);
            change(&f, &selected, true);
            assert!(managed.admit(&f.session, &request, &frame).is_err());
            assert!(admission.snapshot()?.attempts.is_empty());
            assert_eq!(
                ExecutionAuthority::new(&f.service.store).snapshot()?.runs[&worker.view().run_id]
                    .lease
                    .state,
                crate::execution::LeaseState::Held
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn invalidation_after_reservation_prevents_the_exact_transport_claim() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            let (worker, config) = prepared_worker(&f, owner);
            let workspace = owner.execution()?;
            let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
            let managed = admission.managed_worker(workspace, VolumeOperationOptions::default())?;
            let (request, frame) = frame_and_ack(&f, &worker, &config, &managed);
            let admitted = managed.admit(&f.session, &request, &frame)?;
            change(&f, &selected, true);
            let called = std::cell::Cell::new(false);
            assert!(managed
                .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| {
                    called.set(true);
                    Ok(())
                })
                .is_err());
            assert!(!called.get());
            assert_eq!(
                ExecutionAuthority::new(&f.service.store).snapshot()?.runs[&worker.view().run_id]
                    .lease
                    .state,
                crate::execution::LeaseState::Held
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn active_turn_input_and_tool_guard_detects_invalidation_even_without_new_input() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            let (worker, config) = prepared_worker(&f, owner);
            let workspace = owner.execution()?;
            let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
            let managed = admission.managed_worker(workspace, VolumeOperationOptions::default())?;
            let (request, frame) = frame_and_ack(&f, &worker, &config, &managed);
            let admitted = managed.admit(&f.session, &request, &frame)?;
            managed.submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| Ok(()))?;
            drop(managed.claimed_write_guard(&f.session, request.dispatch_id)?);
            change(&f, &selected, true);
            // This is the same unconditional tick guard used by NativeDispatch and
            // each tool reply/write boundary. Failure requests drain, never release.
            assert!(managed
                .claimed_write_guard(&f.session, request.dispatch_id)
                .is_err());
            let execution = ExecutionAuthority::new(&f.service.store).snapshot()?;
            assert_eq!(
                execution.runs[&worker.view().run_id].lease.state,
                crate::execution::LeaseState::Held
            );
            assert_eq!(
                admission.snapshot()?.attempts[&request.dispatch_id].state,
                crate::admission::AdmissionState::Claimed
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn missing_consumption_projection_does_not_fall_back_to_common_capture() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let consumed = complete(owner);
            let allocation = WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()?
                .allocations[&consumed.workspace_id]
                .clone();
            let _override = ProjectionOverride::set(consumption::key(consumed.workspace_id), None);
            assert!(crate::worker_repository_input::authenticate(
                &f.service.store,
                &allocation,
                None
            )
            .is_err());
            assert!(owner.execution().is_err());
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn silent_synthetic_provider_is_stopped_and_drained_after_dependency_invalidation() {
    use crate::{
        admission::{AdmissionSetting, DirectedTurnAcknowledgment},
        approval_desktop::ApprovalRegistry,
        native_dispatch::UserApprovalOptions,
        native_worker::PreparedNativeWorkerTurn,
    };
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            let consumed = complete(owner);
            let workspace = owner.execution()?;
            let config = crate::worker_request::tests::synthetic_configuration_for_scenario(
                &f.service,
                &f.session,
                f._temp.path(),
                &workspace,
                "hang",
            );
            let command = crate::worker_request::PrepareAssignmentWorkerRequest {
                command_id: "dependent-silent-worker".into(),
                job_id: consumed.job_id,
                expected_job_revision: f
                    .service
                    .assignment_workspaces()
                    .get(&f.session, consumed.job_id)?
                    .revision,
            };
            let prepared = f.service.prepare_assignment_worker(
                &f.session,
                &command,
                &workspace,
                &config,
                &VolumeOperationOptions::default(),
            )?;
            let mut launch = config.launch.clone();
            launch.client_message_id = prepared.view().client_message_id;
            let counts = Arc::new(Mutex::new([0_usize; 4]));
            let observed = Arc::clone(&counts);
            let probe = HandshakeHook::install(move |store, point, _, complete| {
                use crate::native_worker::handshake_hooks::Point;
                let mut counts = observed.lock().unwrap();
                match point {
                    Point::BeforePoll => {
                        drop(store.dispatch_guard().unwrap());
                        counts[0] += 1;
                    }
                    Point::AfterPoll => {
                        drop(store.dispatch_guard().unwrap());
                    }
                    Point::AfterGuard => {
                        counts[1] += 1;
                        counts[3] += usize::from(complete);
                    }
                    Point::BeforeWrite => counts[2] += 1,
                }
            });
            let native = PreparedNativeWorkerTurn::prepare_with_admission(
                crate::runtime_policy::tests::fixture_admission(&f.service.store),
                &f.session,
                &workspace,
                prepared.request().clone(),
                launch,
                VolumeOperationOptions::default(),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            )?;
            drop(probe);
            let counts = *counts.lock().unwrap();
            assert_eq!(
                counts[0], counts[1],
                "silence and completion each receive a fresh guard"
            );
            assert_eq!(counts[2], 3, "each fixed control frame is sent once");
            assert_eq!(counts[3], 3, "all completed stages remain freshly guarded");
            let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
            let state = admission.snapshot()?;
            let acknowledgment = DirectedTurnAcknowledgment {
                id: Uuid::new_v4(),
                subject: prepared.request().subject.clone(),
                project_id: prepared.view().project_id,
                profile_id: config.profile_id,
                policy_revision: state.policies[&prepared.view().project_id].revision,
                request_hash: native.frame_digest(),
                expires_at_ms: chrono::Utc::now().timestamp_millis() as u64 + 60_000,
                consumed_by: None,
            };
            admission.update_setting(
                &f.session,
                "dependent-silent-ack",
                state.revision,
                &Actor::User,
                AdmissionSetting::Acknowledge(acknowledgment.clone()),
            )?;
            let revision = admission.snapshot()?.revision;
            let mutation = DependencyVersionCommand {
                command_id: Uuid::new_v4(),
                scope: scope(&f),
                expected_revision: selected.record.revision,
                operation: DependencyVersionOperation::Invalidate {
                    expected: selected.record.selection.clone(),
                    reason: DependencyInvalidationReason::ContractChanged,
                },
            };
            let marker = f._temp.path().join("native-turns");
            let database = f.database.clone();
            let session = f.session.clone();
            std::thread::scope(|threads| {
                let invalidator = threads.spawn(move || {
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    while !marker.exists() {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "synthetic provider never received the original input"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let service = CoordinatorService::new(Store::open(database, &KEY).unwrap());
                    service
                        .artifact_dependencies()
                        .change_user(&session, &mutation)
                        .unwrap();
                });
                let _outcome = native.drive(
                    revision,
                    Some(acknowledgment.id),
                    UserApprovalOptions::bounded(Duration::from_secs(2)).unwrap(),
                    &ApprovalRegistry::default(),
                );
                invalidator.join().unwrap();
            });
            let record = crate::native_dispatch::snapshot(
                &f.service.store,
                prepared.view().run_id,
                prepared.view().action_id,
            )?
            .unwrap();
            assert!(record.stop_requested);
            assert!(record.terminal.is_some());
            assert!(!record.provider_accepted);
            assert_ne!(record.effects, "validated");
            let execution = ExecutionAuthority::new(&f.service.store).snapshot()?;
            assert_ne!(
                execution.runs[&prepared.view().run_id].lease.state,
                crate::execution::LeaseState::Released
            );
            assert_eq!(
                fs::read_to_string(f._temp.path().join("native-turns"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn consumption_history_authenticates_original_selection_and_publication_after_withdrawal() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let record = with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| Ok(complete(owner)),
    )
    .unwrap();
    change(&f, &selected, false);
    assert!(f
        .service
        .artifact_consumption_history(&f.session, record.workspace_id)
        .unwrap()
        .is_some());
    {
        let _reset = ProjectionOverride;
        dependencies::hooks::MISSING_RECEIPT.set(Some(selected.record.command.command_id));
        assert!(f
            .service
            .artifact_consumption_history(&f.session, record.workspace_id)
            .is_err());
    }
    {
        let _missing = super::ProjectionOverride::set(ledger::journal_key(a.artifact_id), None);
        assert!(f
            .service
            .artifact_consumption_history(&f.session, record.workspace_id)
            .is_err());
    }
    assert!(f
        .service
        .artifact_consumption_history(&f.session, record.workspace_id)
        .unwrap()
        .is_some());
}

#[test]
fn withdrawal_after_earlier_current_check_blocks_execution_and_fresh_admission() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            let (worker, config) = prepared_worker(&f, owner);
            let workspace = owner.execution()?;
            let admission = crate::runtime_policy::tests::fixture_admission(&f.service.store);
            let managed = admission.managed_worker(workspace, VolumeOperationOptions::default())?;
            let (request, frame) = frame_and_ack(&f, &worker, &config, &managed);
            change(&f, &selected, false);
            assert!(managed.admit(&f.session, &request, &frame).is_err());
            assert!(owner.execution().is_err());
            assert!(admission.snapshot()?.attempts.is_empty());
            Ok(())
        },
    )
    .unwrap();
}

struct HandshakeHook;
impl HandshakeHook {
    fn install(
        hook: impl FnMut(
                &Store,
                crate::native_worker::handshake_hooks::Point,
                codeswitch_providers::session::OutboundOperation,
                bool,
            ) + 'static,
    ) -> Self {
        crate::native_worker::handshake_hooks::HOOK.with_borrow_mut(|slot| {
            assert!(slot.is_none());
            *slot = Some(Box::new(hook));
        });
        Self
    }
}
impl Drop for HandshakeHook {
    fn drop(&mut self) {
        crate::native_worker::handshake_hooks::HOOK.replace(None);
    }
}
#[derive(Clone, Copy)]
enum SetupInterruption {
    ObservationStop,
    ObservationInvalidation,
    GuardStop,
    GuardDeadline,
    ObservationDeadline,
    CompletionDeadline,
}
fn interrupted_setup(case: SetupInterruption) {
    use crate::native_worker::{handshake_hooks::Point, PreparedNativeWorkerTurn};
    use codeswitch_providers::session::OutboundOperation;
    use std::sync::atomic::{AtomicBool, Ordering};
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, _| {
            complete(owner);
            let (worker, config) = prepared_worker(&f, owner);
            let workspace = owner.execution()?;
            let mut launch = config.launch.clone();
            launch.client_message_id = worker.view().client_message_id;
            if matches!(
                case,
                SetupInterruption::GuardDeadline | SetupInterruption::ObservationDeadline
            ) {
                launch.handshake_timeout = Duration::from_millis(100);
            }
            let stop = Arc::new(AtomicBool::new(false));
            let hook_stop = Arc::clone(&stop);
            let triggered = Arc::new(AtomicBool::new(false));
            let hook_triggered = Arc::clone(&triggered);
            let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let hook_writes = Arc::clone(&writes);
            let guards = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let hook_guards = Arc::clone(&guards);
            let mutation = DependencyVersionCommand {
                command_id: Uuid::new_v4(),
                scope: scope(&f),
                expected_revision: selected.record.revision,
                operation: DependencyVersionOperation::Invalidate {
                    expected: selected.record.selection.clone(),
                    reason: DependencyInvalidationReason::ContractChanged,
                },
            };
            let database = f.database.clone();
            let session = f.session.clone();
            let _probe = HandshakeHook::install(move |store, point, operation, complete| {
                if matches!(point, Point::BeforePoll | Point::AfterPoll) {
                    drop(store.dispatch_guard().unwrap());
                }
                if point == Point::BeforeWrite {
                    hook_writes.fetch_add(1, Ordering::SeqCst);
                }
                if point == Point::AfterGuard {
                    hook_guards.fetch_add(1, Ordering::SeqCst);
                }
                let target = match case {
                    SetupInterruption::ObservationStop | SetupInterruption::ObservationDeadline => {
                        point == Point::AfterPoll
                    }
                    SetupInterruption::ObservationInvalidation => {
                        point == Point::AfterPoll
                            && complete
                            && operation == OutboundOperation::Initialize
                    }
                    SetupInterruption::GuardStop | SetupInterruption::GuardDeadline => {
                        point == Point::AfterGuard
                    }
                    SetupInterruption::CompletionDeadline => {
                        point == Point::AfterGuard
                            && complete
                            && operation == OutboundOperation::Initialize
                    }
                };
                if target && !hook_triggered.swap(true, Ordering::SeqCst) {
                    match case {
                        SetupInterruption::ObservationStop | SetupInterruption::GuardStop => {
                            hook_stop.store(true, Ordering::Release)
                        }
                        SetupInterruption::ObservationInvalidation => {
                            let service =
                                CoordinatorService::new(Store::open(&database, &KEY).unwrap());
                            service
                                .artifact_dependencies()
                                .change_user(&session, &mutation)
                                .unwrap();
                        }
                        SetupInterruption::GuardDeadline
                        | SetupInterruption::ObservationDeadline => {
                            std::thread::sleep(Duration::from_millis(125))
                        }
                        SetupInterruption::CompletionDeadline => {
                            std::thread::sleep(Duration::from_millis(3_125))
                        }
                    }
                }
            });
            let result = PreparedNativeWorkerTurn::prepare_with_admission(
                crate::runtime_policy::tests::fixture_admission(&f.service.store),
                &f.session,
                &workspace,
                worker.request().clone(),
                launch,
                VolumeOperationOptions::default(),
                stop,
            );
            assert!(result.is_err());
            assert!(triggered.load(Ordering::Acquire));
            assert_eq!(
                writes.load(Ordering::Acquire),
                usize::from(matches!(
                    case,
                    SetupInterruption::ObservationInvalidation
                        | SetupInterruption::CompletionDeadline
                ))
            );
            match case {
                SetupInterruption::ObservationDeadline | SetupInterruption::ObservationStop => {
                    assert_eq!(guards.load(Ordering::Acquire), 0);
                }
                SetupInterruption::GuardDeadline | SetupInterruption::GuardStop => {
                    assert_eq!(guards.load(Ordering::Acquire), 1);
                }
                _ => {}
            }
            assert!(!f._temp.path().join("native-turns").exists());
            let setup = crate::native_worker::setup_snapshot(
                &f.service.store,
                worker.view().run_id,
                worker.view().action_id,
            )?
            .unwrap();
            assert_eq!(setup.stage, crate::native_worker::WorkerSetupStage::Intent);
            if matches!(case, SetupInterruption::ObservationInvalidation) {
                // The real independent Store mutation invalidated this Store's
                // private current proof. Inspect only after the outbound refusal
                // and original one-write/no-turn/Intent assertions above.
                let store = &f.service.store;
                assert!(matches!(
                    store.read_native_namespace_current(
                        codeswitch_storage::NativeNamespaceSelection::Admission,
                    ),
                    Err(codeswitch_storage::Error::RequestClaimArchiveUnavailable),
                ));
                let gate = store.dispatch_guard().unwrap();
                let mut inspection = store
                    .prepare_native_namespace_current_with_dispatch(
                        &gate,
                        codeswitch_storage::NativeNamespaceSelection::Admission,
                    )
                    .unwrap()
                    .unwrap();
                for _ in 0..4096 {
                    if inspection.progress().complete {
                        break;
                    }
                    let before = inspection.progress();
                    if let Err(error) = store
                        .advance_native_namespace_current_with_dispatch(&gate, &mut inspection)
                    {
                        // Read-only fixture metadata locates the failed page;
                        // it cannot replace the real inspection or its error.
                        panic!(
                            "Admission reinspection failed: {error:?}; before={before:?}; after={:?}; rawDiagnostic={}",
                            inspection.progress(),
                            census_diagnostic::describe(&f.database, &before),
                        );
                    }
                }
                assert!(inspection.progress().complete);
                assert!(!inspection.progress().interrupted);
            }
            assert!(
                crate::runtime_policy::tests::fixture_admission(&f.service.store)
                    .snapshot()?
                    .attempts
                    .is_empty()
            );
            assert_ne!(
                ExecutionAuthority::new(&f.service.store).snapshot()?.runs[&worker.view().run_id]
                    .lease
                    .state,
                crate::execution::LeaseState::Released
            );
            Ok(())
        },
    )
    .unwrap();
}
#[test]
fn initialization_observation_stop_prevents_first_write_without_poll_lease() {
    interrupted_setup(SetupInterruption::ObservationStop);
}
#[test]
fn initialization_reply_invalidation_prevents_next_write_without_poll_lease() {
    interrupted_setup(SetupInterruption::ObservationInvalidation);
}
#[test]
fn initialization_stop_during_fresh_guard_prevents_write() {
    interrupted_setup(SetupInterruption::GuardStop);
}
#[test]
fn initialization_deadline_crossing_fresh_guard_prevents_write() {
    interrupted_setup(SetupInterruption::GuardDeadline);
}
#[test]
fn initialization_deadline_crossing_observation_prevents_new_guard_or_write() {
    interrupted_setup(SetupInterruption::ObservationDeadline);
}

#[test]
fn initialization_completion_after_expired_guard_cannot_publish_ready() {
    interrupted_setup(SetupInterruption::CompletionDeadline);
}

#[test]
fn candidate_prepare_and_reopen_reject_missing_original_consumption_receipt() {
    use crate::integration_candidate::*;
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let b = dependent_output(&f, &a, &selected);
    let request = candidate_request(&f, &a, &b);
    let IntegrationCandidatePreparation::Prepared(mut pending) = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &request, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("fresh candidate");
    };
    pending.publish(&f.blobs).unwrap();
    {
        let _reset = ProjectionOverride;
        consumption::hooks::MISSING_RECEIPT.set(Some((b.source.job.workspace_id, 5)));
        let fresh = candidate_request(&f, &a, &b);
        assert!(f
            .service
            .integration_candidates()
            .prepare_user(&f.session, &fresh, &VolumeCancellation::default())
            .is_err());
        assert!(f
            .service
            .integration_candidates()
            .open(
                &f.session,
                a.source.job.project_id,
                request.command_id,
                &f.blobs,
                &VolumeCancellation::default()
            )
            .is_err());
        assert!(f
            .service
            .integration_candidates()
            .receipt(&f.session, &fresh)
            .unwrap()
            .is_none());
    }
    assert!(f
        .service
        .integration_candidates()
        .open(
            &f.session,
            a.source.job.project_id,
            request.command_id,
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_ok());
}
#[test]
fn candidate_pending_commit_rechecks_withdrawal_but_prior_history_keeps_exact_proof() {
    use crate::integration_candidate::*;
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let b = dependent_output(&f, &a, &selected);
    let history = candidate_request(&f, &a, &b);
    let IntegrationCandidatePreparation::Prepared(mut original) = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &history, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("fresh candidate");
    };
    original.publish(&f.blobs).unwrap();
    let fresh = candidate_request(&f, &a, &b);
    let IntegrationCandidatePreparation::Prepared(mut pending) = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &fresh, &VolumeCancellation::default())
        .unwrap()
    else {
        panic!("fresh candidate");
    };
    change(&f, &selected, false);
    assert!(pending.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &fresh)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .integration_candidates()
        .open(
            &f.session,
            a.source.job.project_id,
            history.command_id,
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_ok());
}
#[test]
fn candidate_rejects_newer_producer_version_that_dependent_did_not_consume() {
    let f = Fixture::with_dependency(true);
    let versions = producer(&f, 2);
    let selected = select(&f, &versions[0]);
    let b = dependent_output(&f, &versions[0], &selected);
    let wrong = candidate_request(&f, &versions[1], &b);
    let error = f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &wrong, &VolumeCancellation::default())
        .err()
        .unwrap();
    assert!(error
        .to_string()
        .contains("exact producer version actually consumed"));
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &wrong)
        .unwrap()
        .is_none());
    assert_selected(&f, &selected, true);
    assert!(f
        .service
        .integration_candidates()
        .prepare_user(
            &f.session,
            &candidate_request(&f, &versions[0], &b),
            &VolumeCancellation::default()
        )
        .is_ok());
}

#[path = "team_dependency_inbox_tests.rs"]
mod dependency_inbox;

#[test]
fn nonexecuting_retention_keeps_original_completed_resources_after_invalidation() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            assert!(owner.retain_nonexecuting().is_err());
            let record = complete(owner);
            let root = owner.execution()?.root().to_path_buf();
            let held = owner.retain_nonexecuting()?;
            assert_eq!(held.job_id(), record.job_id);
            assert_eq!(held.workspace_id(), record.workspace_id);
            let before = std::fs::metadata(&root).unwrap();
            change(&f, &selected, true);
            assert!(owner.execution().is_err());
            assert!(root.exists());
            use std::os::unix::fs::MetadataExt;
            let after = std::fs::metadata(&root).unwrap();
            assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
            assert!(owner.progress().retention.is_some());
            assert_eq!(fake.state.lock().unwrap().held, 1);
            assert_eq!(held.workspace_id(), record.workspace_id);
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn stopped_original_retention_does_not_rearm_execution_or_recreate_history_owner() {
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let options = VolumeOperationOptions::default();
    with_dependent(&f, &selected, &options, |owner, fake| {
        let record = complete(owner);
        owner.request_stop();
        {
            let retained = owner.retain_nonexecuting()?;
            assert_eq!(retained.workspace_id(), record.workspace_id);
            assert!(options.cancellation.is_cancelled());
            assert!(owner.execution().is_err());
            let history = f
                .service
                .artifact_consumption_history(&f.session, record.workspace_id)?
                .unwrap();
            assert!(history.history_only && !history.execution_available);
            assert!(options.cancellation.is_cancelled());
        }
        assert!(owner.progress().retention.is_some());
        assert_eq!(fake.state.lock().unwrap().held, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn actual_consumption_originals_own_exact_project_and_final_repository_without_physical_claim() {
    use codeswitch_storage::{InventoryDisposition, InventoryRecordKind, InventoryResourceKind};
    let f = Fixture::with_dependency(true);
    let a = producer(&f, 1).remove(0);
    let selected = select(&f, &a);
    let record = with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            let record = complete(owner);
            let c = rusqlite::Connection::open(&f.database).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
                .unwrap();
            let count = || {
                c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                    .unwrap()
            };
            let before = count();
            owner.advance()?;
            assert_eq!(count(), before);
            assert_eq!(fake.state.lock().unwrap().creates, 1);
            assert_eq!(fake.state.lock().unwrap().unlocks, 1);
            Ok(record)
        },
    )
    .unwrap();
    let project = f.requests[1].selection.expected_project_id.to_string();
    let store = &f.service.store;
    let chain = store
        .read_native_artifact_consumption_originals(record.workspace_id)
        .unwrap();
    let inventory = store.project_deletion_inventory(&project).unwrap();
    for (offset, original) in chain.iter().enumerate() {
        let original = original.as_ref().unwrap();
        let revision = offset as u64 + 1;
        assert_eq!(
            original.projection["inventoryVersion"],
            serde_json::json!(1)
        );
        let command = format!("artifact-consumption:{}:{revision}", record.workspace_id);
        let proof = store
            .authenticated_command_projection(&consumption::key(record.workspace_id), &command)
            .unwrap()
            .unwrap();
        assert_eq!(proof.projection, original.projection);
        assert_eq!(
            proof.ownership,
            codeswitch_storage::InventoryOwnership::project(project.clone())
        );
        for (kind, id) in [
            (InventoryRecordKind::Command, command),
            (
                InventoryRecordKind::Event,
                original.events[0].sequence.to_string(),
            ),
        ] {
            let row = inventory
                .records
                .iter()
                .find(|r| r.kind == kind && r.id == id)
                .unwrap();
            assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
            assert_eq!(
                row.ownership.as_ref(),
                Some(&codeswitch_storage::InventoryOwnership::project(
                    project.clone()
                ))
            );
        }
    }
    let repo = format!("workspace.managed.repository.v1:{}", record.workspace_id);
    let final_command = format!("artifact-consumption:{}:5", record.workspace_id);
    let gate = store.dispatch_guard().unwrap();
    let companion = store
        .authenticated_projection_from_original_primary(
            &gate,
            &consumption::key(record.workspace_id),
            &final_command,
            &repo,
        )
        .unwrap();
    assert_eq!(
        companion.projection().value["snapshot"],
        serde_json::to_value(record.repository.as_ref().unwrap()).unwrap()
    );
    drop(gate);
    for identity in [
        format!("worker.artifact.journal.v1.{}", a.artifact_id),
        format!(
            "workspace.managed.repository.v1:{}",
            a.source.job.workspace_id
        ),
        repo,
        format!(
            "workspace.storage.volume.v1:{}",
            record.destination.volume_id
        ),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|r| r.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource.referenced_by_projects.contains(&project));
        assert!(!resource.physical_state_verified);
    }
    let cold = Store::open(&f.database, &KEY).unwrap();
    assert_eq!(
        cold.read_native_artifact_consumption_originals(record.workspace_id)
            .unwrap(),
        chain
    );
    assert!(!inventory.confirmation_available);
}

#[test]
fn original_consumption_ack_cannot_cross_missing_public_or_declared_inventory() {
    for remove_public in [false, true] {
        let f = Fixture::with_dependency(true);
        let a = producer(&f, 1).remove(0);
        let selected = select(&f, &a);
        let result = with_dependent(
            &f,
            &selected,
            &VolumeOperationOptions::default(),
            |owner, fake| {
                consumption::hooks::LOST_ACK.set(1);
                assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
                assert!(owner.progress().persistence_pending);
                let c = rusqlite::Connection::open(&f.database).unwrap();
                c.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
                    .unwrap();
                c.pragma_update(None, "foreign_keys", false).unwrap();
                let command:String=c.query_row("SELECT command_id FROM commands WHERE command_id LIKE 'artifact-consumption:%:1'",[],|r|r.get(0)).unwrap();
                if remove_public {
                    assert_eq!(
                        c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                            .unwrap(),
                        1
                    );
                } else {
                    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();
                    c.execute(
                        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
                        [&command],
                    )
                    .unwrap();
                    assert_eq!(
                        c.execute(
                            "DELETE FROM data_inventory_commits WHERE command_id=?1",
                            [&command]
                        )
                        .unwrap(),
                        1
                    );
                }
                let before = c
                    .query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                    .unwrap();
                let counts = {
                    let state = fake.state.lock().unwrap();
                    (state.creates, state.unlocks, state.held)
                };
                assert!(owner.advance().is_err());
                assert!(owner.progress().persistence_pending);
                assert!(owner.execution().is_err());
                assert_eq!(
                    c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                        .unwrap(),
                    before
                );
                let state = fake.state.lock().unwrap();
                assert_eq!((state.creates, state.unlocks, state.held), counts);
                Err::<(), _>(Error::InvalidState(
                    "original consumption remains fenced".into(),
                ))
            },
        );
        assert!(result.is_err());
    }
}

#[test]
fn actual_consumption_history_survives_later_repository_metadata_without_reviving_live_input() {
    use codeswitch_storage::{
        CommitInventory, InventoryAttribution, InventoryResource, InventoryResourceKind,
        ProjectionGuard,
    };
    let f = Fixture::with_dependency(true);
    let artifact = producer(&f, 1).remove(0);
    let selected = select(&f, &artifact);
    with_dependent(
        &f,
        &selected,
        &VolumeOperationOptions::default(),
        |owner, fake| {
            let record = complete(owner);
            let store = &f.service.store;
            let key = format!("workspace.managed.repository.v1:{}", record.workspace_id);
            let expected = store.load_projection(&key).unwrap().unwrap().value;
            let original = store
                .read_native_artifact_consumption_original(record.workspace_id, 5)
                .unwrap()
                .unwrap();
            let mut later = expected.clone();
            later["snapshot"]["revision"] = serde_json::json!(2);
            let mut attribution = InventoryAttribution::project(
                record.input.scope.selection.expected_project_id.to_string(),
            );
            attribution.resources = [
                key.clone(),
                format!("workspace.storage.volume.v1:{}", record.destination.volume_id),
            ]
            .into_iter()
            .map(|identity| InventoryResource {
                kind: InventoryResourceKind::ManagedResource,
                identity,
                bytes: None,
            })
            .collect();
            let core = ExecutionAuthority::new(store).snapshot()?;
            store
                .commit_with_inventory(
                    &key,
                    1,
                    "later-consumption-repository-observation",
                    &later,
                    &[codeswitch_storage::NewEvent::new(
                        "application:managed-workspaces",
                        "workspace.repository.observed",
                        serde_json::json!({"workspaceRecord": key, "revision": 2, "executionEligible": false}),
                    )],
                    &[],
                    &[ProjectionGuard {
                        key: "execution.authority.v1".into(),
                        expected_revision: core.revision,
                    }],
                    &CommitInventory {
                        primary: attribution.clone(),
                        command: attribution.clone(),
                        events: vec![attribution],
                        companions: Default::default(),
                    },
                )
                .unwrap();
            let c = rusqlite::Connection::open(&f.database).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
                .unwrap();
            let commands = || {
                c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                    .unwrap()
            };
            let before = commands();
            let counts = {
                let state = fake.state.lock().unwrap();
                (state.creates, state.unlocks, state.held)
            };
            let cold = Store::open(&f.database, &KEY).unwrap();
            assert_eq!(
                cold.read_native_artifact_consumption_original(record.workspace_id, 5)
                    .unwrap(),
                Some(original),
            );
            cold.authenticate_native_artifact_consumption_repository_original(
                record.workspace_id,
                &expected,
            )
            .unwrap();
            let history = f.service
                .artifact_consumption_history(&f.session, record.workspace_id)?
                .unwrap();
            assert!(history.history_only && !history.execution_available);
            assert_eq!(
                serde_json::to_value(history.record).unwrap(),
                serde_json::to_value(&record).unwrap(),
            );
            let mut wrong = expected.clone();
            wrong["digest"] = serde_json::json!("0".repeat(64));
            assert!(cold
                .authenticate_native_artifact_consumption_repository_original(
                    record.workspace_id,
                    &wrong,
                )
                .is_err());
            assert!(consumption::authenticate(store, record.workspace_id).is_err());
            assert!(owner.execution().is_err());
            assert_eq!(store.load_projection(&key).unwrap().unwrap().revision, 2);
            assert_eq!(commands(), before);
            let state = fake.state.lock().unwrap();
            assert_eq!((state.creates, state.unlocks, state.held), counts);
            Ok(())
        },
    )
    .unwrap();
}
