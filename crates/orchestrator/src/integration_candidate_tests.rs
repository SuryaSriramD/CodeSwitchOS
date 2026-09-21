//! Real encrypted captures, completed synthetic managed jobs, observations and
//! publication receipts. No artifact authority is fabricated for merge tests.
use super::*;
use crate::integration_candidate::{self as api, *};
use crate::plans::{AssignmentProposal, PlanActor, PlanCommand, PlanOperation, PlanRegistry};
use codeswitch_workspace::{SnapshotMergeConflictKind, VolumeCancellation};
use serde_json::json;

fn output_versions(f: &Fixture, i: usize, edits: &[fn(&Path)]) -> Vec<WorkerArtifactRecord> {
    let job = f.create(i);
    let fake = f.fake(job.job_id);
    let mut output = vec![];
    f.service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            |workspace| {
                for (version, edit) in edits.iter().enumerate() {
                    edit(workspace.root());
                    let command = f.command(
                        workspace,
                        job.job_id,
                        &format!("integration-input-{i}-{version}"),
                    );
                    let service = f.service.worker_artifacts();
                    let mut owner = service.owner(
                        &f.session,
                        &command,
                        workspace,
                        &f.blobs,
                        &VolumeOperationOptions::default(),
                    )?;
                    output.push(finish(&mut owner).record);
                }
                Ok(())
            },
        )
        .unwrap();
    output
}
fn outputs(f: &Fixture, edits: [fn(&Path); 2]) -> [WorkerArtifactRecord; 2] {
    std::array::from_fn(|i| output_versions(f, i, &[edits[i]]).remove(0))
}

fn left(root: &Path) {
    fs::write(root.join("app.txt"), b"left changes\n").unwrap();
}
fn right(root: &Path) {
    fs::write(root.join("right.bin"), [0, 255, 42]).unwrap();
}
fn no_edit(_: &Path) {}
fn request(f: &Fixture, artifacts: &[WorkerArtifactRecord; 2]) -> IntegrationCandidateRequest {
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(artifacts[0].source.job.team_id)
        .unwrap()
        .unwrap();
    let approved = team.approved.unwrap();
    IntegrationCandidateRequest {
        command_id: Uuid::new_v4(),
        selection: f.requests[0].selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash,
        artifacts: std::array::from_fn(|i| IntegrationArtifactPin {
            assignment_id: artifacts[i].source.job.request.assignment_id,
            assignment_generation: artifacts[i].source.job.request.assignment_generation,
            artifact: crate::project_checks::artifact_requests::ArtifactCheckPin::from_record(
                &artifacts[i],
            ),
        }),
    }
}
fn prepare<'a>(
    f: &'a Fixture,
    r: &IntegrationCandidateRequest,
    stop: &VolumeCancellation,
) -> Box<PreparedIntegrationCandidate<'a>> {
    match f
        .service
        .integration_candidates()
        .prepare_user(&f.session, r, stop)
        .unwrap()
    {
        IntegrationCandidatePreparation::Prepared(value) => value,
        _ => panic!("expected fresh prepared result"),
    }
}
fn publish(f: &Fixture, r: &IntegrationCandidateRequest) -> IntegrationCandidateReceipt {
    prepare(f, r, &VolumeCancellation::default())
        .publish(&f.blobs)
        .unwrap()
}
fn open(f: &Fixture, r: &IntegrationCandidateRequest) -> AuthenticatedIntegrationCandidate {
    f.service
        .integration_candidates()
        .open(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap()
}
fn stop_plan(f: &Fixture, r: &IntegrationCandidateRequest) {
    PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: r.expected_team_revision,
                team_id: r.selection.expected_team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Stop,
            },
        )
        .unwrap();
}
struct Override;
impl Override {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        api::hooks::PROJECTION.replace(Some((key, value)));
        Self
    }
}
impl Drop for Override {
    fn drop(&mut self) {
        api::hooks::PROJECTION.replace(None);
    }
}
fn index_key(r: &IntegrationCandidateRequest) -> String {
    format!(
        "integration.candidate.index.v1.{}",
        r.selection.expected_project_id
    )
}
fn record_key(r: &IntegrationCandidateRequest) -> String {
    format!(
        "integration.candidate.v1.{}.{}",
        r.selection.expected_project_id, r.command_id
    )
}

#[test]
fn freezes_exact_clean_two_assignment_tree_without_execution_or_baseline_mutation() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let execution = json(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let lifecycle = json(
        &WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let baseline = CaptureArchiveService::new(&f.service.store)
        .selection(r.selection.expected_project_id)
        .unwrap();
    let receipt = publish(&f, &r);
    let reopened = open(&f, &r);
    assert_eq!(receipt.record.outcome, IntegrationCandidateOutcome::Clean);
    assert_eq!(receipt.record.conflict_count, 0);
    assert!(!receipt.record.execution_available);
    let files = reopened
        .merge()
        .candidate()
        .unwrap()
        .files()
        .map(|(p, b, x)| (p.to_string(), b.to_vec(), x))
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec![
            ("app.txt".into(), b"left changes\n".to_vec(), false),
            ("right.bin".into(), vec![0, 255, 42], false)
        ]
    );
    assert_eq!(receipt.record.merge_digest, reopened.merge().digest());
    assert_eq!(
        receipt.record.inputs.baseline.capture_id,
        artifacts[0].source.job.capture_id
    );
    assert_eq!(
        json(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        execution
    );
    assert_eq!(
        json(
            &WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        lifecycle
    );
    assert_eq!(
        CaptureArchiveService::new(&f.service.store)
            .selection(r.selection.expected_project_id)
            .unwrap(),
        baseline
    );
}
#[test]
fn freezes_complete_conflicts_and_never_exposes_partial_candidate() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [left, |p| {
            fs::write(p.join("app.txt"), b"different right").unwrap();
        }],
    );
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    let value = open(&f, &r);
    assert_eq!(saved.record.outcome, IntegrationCandidateOutcome::Conflicts);
    assert_eq!(saved.record.conflict_count, 1);
    assert!(value.merge().candidate().is_none());
    assert_eq!(value.merge().record().conflicts[0].path, "app.txt");
    assert_eq!(
        value.merge().record().conflicts[0].reasons,
        vec![SnapshotMergeConflictKind::Content]
    );
}
#[test]
fn deletion_untracked_binary_and_executable_bytes_survive_publication_reopen() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [
            |p| {
                fs::remove_file(p.join("app.txt")).unwrap();
            },
            |p| {
                fs::write(p.join("new.bin"), [0, 255]).unwrap();
                fs::set_permissions(p.join("new.bin"), fs::Permissions::from_mode(0o755)).unwrap();
            },
        ],
    );
    let r = request(&f, &artifacts);
    publish(&f, &r);
    let value = open(&f, &r);
    let files = value
        .merge()
        .candidate()
        .unwrap()
        .files()
        .collect::<Vec<_>>();
    assert_eq!(files, vec![("new.bin", &[0, 255][..], true)]);
}
#[test]
fn ordered_inputs_change_provenance_without_changing_clean_content() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let a = publish(&f, &r);
    let mut swapped = r.clone();
    swapped.command_id = Uuid::new_v4();
    swapped.artifacts.swap(0, 1);
    let b = publish(&f, &swapped);
    assert_ne!(a.record.merge_digest, b.record.merge_digest);
    assert_eq!(a.record.candidate, b.record.candidate);
}
#[test]
fn pinned_older_artifact_is_preserved_after_an_optional_new_version() {
    let f = Fixture::new();
    let left_versions = output_versions(
        &f,
        0,
        &[left, |p| {
            fs::write(p.join("app.txt"), b"newer optional output").unwrap()
        }],
    );
    let right = output_versions(&f, 1, &[right]).remove(0);
    assert_eq!(left_versions[1].revision, 2);
    let artifacts = [left_versions[0].clone(), right];
    let r = request(&f, &artifacts);
    publish(&f, &r);
    let reopened = open(&f, &r);
    let files = reopened
        .merge()
        .candidate()
        .unwrap()
        .files()
        .collect::<Vec<_>>();
    assert_eq!(files[0].1, b"left changes\n");
    assert_eq!(
        reopened.receipt().record.request.artifacts[0]
            .artifact
            .revision,
        1
    );
}
#[test]
fn changed_live_trees_are_never_read_by_prepare_publish_or_open() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    fs::remove_dir_all(&f.source).unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    publish(&f, &r);
    assert_eq!(
        open(&f, &r)
            .merge()
            .candidate()
            .unwrap()
            .record()
            .file_count,
        2
    );
}
#[test]
fn exact_lost_ack_retry_returns_same_receipt_without_recomputation() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    let mut pending = prepare(&f, &r, &stop);
    api::hooks::LOST_ACK.replace(true);
    assert!(matches!(
        pending.publish(&f.blobs),
        Err(Error::Persistence(_))
    ));
    let saved = f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    stop.cancel();
    stop_plan(&f, &r);
    let acknowledged = pending.publish(&f.blobs).unwrap();
    assert!(acknowledged.duplicate);
    assert_eq!(
        json(&saved.record).unwrap(),
        json(&acknowledged.record).unwrap()
    );
    assert!(matches!(
        f.service
            .integration_candidates()
            .prepare_user(&f.session, &r, &stop)
            .unwrap(),
        IntegrationCandidatePreparation::Existing(_)
    ));
}
#[test]
fn original_stop_cannot_be_rearmed_by_an_unrelated_new_token() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    let mut pending = prepare(&f, &r, &stop);
    stop.cancel();
    let fresh = VolumeCancellation::default();
    assert!(!fresh.is_cancelled());
    // publish intentionally accepts no replacement cancellation argument.
    assert!(pending.publish(&f.blobs).is_err());
    assert!(pending.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn prestart_cancellation_returns_no_preparation_or_persistence() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    stop.cancel();
    assert!(f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &stop)
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn stop_after_encrypted_staging_never_commits_on_retained_retry() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let stop = VolumeCancellation::default();
    let mut prepared = prepare(&f, &r, &stop);
    api::hooks::STOP_AFTER_BLOB.replace(true);
    assert!(prepared.publish(&f.blobs).is_err());
    assert!(stop.is_cancelled());
    let unrelated = VolumeCancellation::default();
    assert!(!unrelated.is_cancelled());
    assert!(prepared.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn concurrent_same_command_produces_one_immutable_receipt() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let a = prepare(&f, &r, &VolumeCancellation::default());
    let b = prepare(&f, &r, &VolumeCancellation::default());
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let worker = |mut prepared: Box<PreparedIntegrationCandidate<'_>>| {
            barrier.wait();
            prepared.publish(&f.blobs).unwrap()
        };
        let first = scope.spawn(move || worker(a));
        let second = scope.spawn(move || worker(b));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(json(&one.record).unwrap(), json(&two.record).unwrap());
    assert_ne!(one.duplicate, two.duplicate);
}
#[test]
fn same_command_changed_payload_is_rejected_after_commit() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let mut r = request(&f, &artifacts);
    publish(&f, &r);
    r.artifacts.swap(0, 1);
    assert!(f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .is_err());
}
#[test]
fn competing_retained_preparations_commit_one_exact_result() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut a = prepare(&f, &r, &VolumeCancellation::default());
    let mut b = prepare(&f, &r, &VolumeCancellation::default());
    let a = a.publish(&f.blobs).unwrap();
    let b = b.publish(&f.blobs).unwrap();
    assert!(!a.duplicate && b.duplicate);
    assert_eq!(json(&a.record).unwrap(), json(&b.record).unwrap());
    assert_eq!(
        f.service
            .integration_candidates()
            .list(&f.session, r.selection.expected_project_id, None, 0, 16)
            .unwrap()
            .items
            .len(),
        1
    );
}
#[test]
fn plan_stop_between_prepare_and_publication_blocks_fresh_commit() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut pending = prepare(&f, &r, &VolumeCancellation::default());
    stop_plan(&f, &r);
    assert!(pending.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .is_none());
}
#[test]
fn changed_core_fences_original_preparation_but_fresh_core_reads_history() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let saved = request(&f, &artifacts);
    publish(&f, &saved);
    let fresh = request(&f, &artifacts);
    let mut pending = prepare(&f, &fresh, &VolumeCancellation::default());
    let current = f.service.begin_execution_lifecycle().unwrap();
    assert!(pending.publish(&f.blobs).is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &saved)
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .receipt(&current, &saved)
        .unwrap()
        .is_some());
    let data = f
        .service
        .integration_candidates()
        .open(
            &current,
            saved.selection.expected_project_id,
            saved.command_id,
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap();
    assert!(data.merge().candidate().is_some());
}
#[test]
fn reopen_store_authenticates_exact_historical_inputs_without_execution_revival() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    let service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = service.begin_execution_lifecycle().unwrap();
    let reopened = service
        .integration_candidates()
        .open(
            &core,
            r.selection.expected_project_id,
            r.command_id,
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap();
    assert_eq!(
        json(&saved.record).unwrap(),
        json(&reopened.receipt().record).unwrap()
    );
    assert!(!reopened.receipt().record.execution_available);
}
#[test]
fn malformed_foreign_duplicate_or_stale_pins_fail_before_preparation() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let original = request(&f, &artifacts);
    for case in 0..8 {
        let mut r = original.clone();
        match case {
            0 => r.artifacts[1] = r.artifacts[0].clone(),
            1 => r.expected_project_revision += 1,
            2 => r.expected_team_revision += 1,
            3 => r.artifacts[0].assignment_generation += 1,
            4 => r.artifacts[0].artifact.archive_digest = "0".repeat(64),
            5 => r.selection.expected_project_id = Uuid::new_v4(),
            6 => r.selection.expected_team_id = Uuid::new_v4(),
            _ => r.approved_plan_hash = "x".repeat(9000),
        }
        assert!(
            f.service
                .integration_candidates()
                .prepare_user(&f.session, &r, &VolumeCancellation::default())
                .is_err(),
            "case {case}"
        );
    }
}
#[test]
fn exact_team_baseline_pin_and_original_capture_receipt_are_required() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    for key in [
        format!(
            "workspace.team-baseline.v1.{}.{}",
            r.selection.expected_team_id, r.approved_plan_hash
        ),
        format!(
            "workspace.capture.v1.{}",
            artifacts[0].source.job.capture_id
        ),
    ] {
        let mut value = f.service.store.load_projection(&key).unwrap().unwrap();
        value.value["snapshot_id"] = json!("0".repeat(64));
        let _override = Override::set(key, Some(value));
        assert!(f
            .service
            .integration_candidates()
            .prepare_user(&f.session, &r, &VolumeCancellation::default())
            .is_err());
    }
}
#[test]
fn preserved_receipt_detects_missing_or_tampered_candidate_projection() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    publish(&f, &r);
    {
        let _override = Override::set(record_key(&r), None);
        assert!(f
            .service
            .integration_candidates()
            .receipt(&f.session, &r)
            .is_err());
    }
    let mut p = f
        .service
        .store
        .load_projection(&record_key(&r))
        .unwrap()
        .unwrap();
    p.value["mergeDigest"] = json!("0".repeat(64));
    let _override = Override::set(record_key(&r), Some(p));
    assert!(f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .is_err());
}
#[test]
fn preserved_later_receipt_rejects_intact_older_index_and_absent_index() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let a = request(&f, &artifacts);
    publish(&f, &a);
    let old = f.service.store.load_projection(&index_key(&a)).unwrap();
    let b = request(&f, &artifacts);
    publish(&f, &b);
    for value in [old, None] {
        let _override = Override::set(index_key(&a), value);
        assert!(f
            .service
            .integration_candidates()
            .list(&f.session, a.selection.expected_project_id, None, 0, 16)
            .is_err());
    }
}
#[test]
fn frozen_blob_corruption_is_not_replaced_by_a_new_merge_claim() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    // The original encrypted blob file is found only inside this synthetic store.
    let blob = f.blobs.get(&saved.record.frozen_record).unwrap();
    assert!(!blob.is_empty());
    let wrong = BlobStore::open(f._temp.path().join("empty-blobs"), &KEY).unwrap();
    assert!(f
        .service
        .integration_candidates()
        .open(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            &wrong,
            &VolumeCancellation::default()
        )
        .is_err());
    let path = f
        ._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", saved.record.frozen_record.hash));
    let mut ciphertext = fs::read(&path).unwrap();
    *ciphertext.last_mut().unwrap() ^= 1;
    fs::write(path, ciphertext).unwrap();
    assert!(f
        .service
        .integration_candidates()
        .open(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_err());
    assert_eq!(
        json(
            &f.service
                .integration_candidates()
                .receipt(&f.session, &r)
                .unwrap()
                .unwrap()
                .record
        )
        .unwrap(),
        json(&saved.record).unwrap()
    );
}
#[test]
fn original_prepared_result_retries_blob_failure_with_exact_inputs() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let mut prepared = prepare(&f, &r, &VolumeCancellation::default());
    api::hooks::COMPUTES.replace(0);
    api::hooks::FAIL_BEFORE_BLOB.replace(true);
    assert!(prepared.publish(&f.blobs).is_err());
    assert_eq!(api::hooks::COMPUTES.with_borrow(|n| *n), 1);
    fs::remove_dir_all(&f.source).unwrap();
    fs::remove_dir_all(&f.root).unwrap();
    let saved = prepared.publish(&f.blobs).unwrap();
    assert_eq!(api::hooks::COMPUTES.with_borrow(|n| *n), 1);
    assert_eq!(
        saved.record.inputs.artifacts[0].job_id,
        artifacts[0].source.job.job_id
    );
}
#[test]
fn approved_dependency_dag_cannot_create_ordinary_workspace_without_consumption() {
    let mut f = Fixture::new();
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(f.requests[0].selection.expected_team_id)
        .unwrap()
        .unwrap();
    let plan = team.approved.clone().unwrap();
    let first = plan.assignments[0].id;
    let assignments = plan
        .assignments
        .into_iter()
        .enumerate()
        .map(|(i, a)| AssignmentProposal {
            id: a.id,
            worker_id: a.worker_id,
            provider: a.provider,
            title: a.title,
            scope: a.scope,
            deliverables: a.deliverables,
            acceptance_checks: a.acceptance_checks,
            depends_on: if i == 0 { vec![] } else { vec![first] },
        })
        .collect();
    let draft = PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: "dependency-draft".into(),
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
    let d = draft.draft.unwrap();
    let approved = PlanRegistry::new(&f.service.store)
        .execute(
            &f.session,
            &PlanCommand {
                command_id: "dependency-approve".into(),
                expected_revision: draft.revision,
                team_id: team.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Approve {
                    draft_revision: d.revision,
                    content_hash: d.content_hash,
                },
            },
        )
        .unwrap()
        .snapshot
        .approved
        .unwrap();
    for request in &mut f.requests {
        let assignment = approved
            .assignments
            .iter()
            .find(|a| a.id == request.assignment_id)
            .unwrap();
        request.assignment_generation = assignment.generation;
        request.approved_plan_revision = approved.revision;
        request.approved_plan_hash = approved.content_hash.clone();
    }
    let dependent = f
        .requests
        .iter()
        .find(|request| {
            approved
                .assignments
                .iter()
                .find(|assignment| assignment.id == request.assignment_id)
                .unwrap()
                .depends_on
                .len()
                == 1
        })
        .unwrap();
    // This real path now denies earlier: no dependent repository/output can be
    // manufactured from the common capture before exact input consumption.
    let before = serde_json::to_value(
        WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let error = f
        .service
        .assignment_workspaces()
        .create(&f.session, dependent, &f.root)
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("explicit exact dependency input and original consumption owner"));
    assert_eq!(
        before,
        serde_json::to_value(
            WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn candidate_history_capacity_and_paging_are_explicit_and_bounded() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [no_edit, no_edit]);
    let mut requests = vec![];
    for _ in 0..MAX_INTEGRATION_CANDIDATES {
        let r = request(&f, &artifacts);
        publish(&f, &r);
        requests.push(r);
    }
    let service = f.service.integration_candidates();
    let project = requests[0].selection.expected_project_id;
    let page = service.list(&f.session, project, None, 0, 16).unwrap();
    assert_eq!(page.items.len(), 16);
    assert_eq!(page.next_after, Some(16));
    assert_eq!(
        service
            .list(&f.session, project, Some(64), 48, 16)
            .unwrap()
            .next_after,
        None
    );
    assert!(service.list(&f.session, project, Some(63), 16, 16).is_err());
    assert!(service.list(&f.session, project, None, 16, 16).is_err());
    assert!(service.list(&f.session, project, None, 0, 17).is_err());
    assert!(service
        .prepare_user(
            &f.session,
            &request(&f, &artifacts),
            &VolumeCancellation::default()
        )
        .is_err());
    assert!(matches!(
        service
            .prepare_user(&f.session, &requests[0], &VolumeCancellation::default())
            .unwrap(),
        IntegrationCandidatePreparation::Existing(_)
    ));
}

#[path = "integration_workspace_tests.rs"]
mod integration_workspace;

#[path = "integration_candidate_inspection_tests.rs"]
mod inspection_tests;

#[path = "integration_destination_tests.rs"]
mod destination_tests;

#[path = "integration_candidate_inventory_tests.rs"]
mod inventory_tests;
