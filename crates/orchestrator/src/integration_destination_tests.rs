//! Real encrypted baseline -> independent worker outputs -> frozen candidate ->
//! bounded original destination. These fixtures never fabricate source receipts.
use super::*;
use crate::integration_candidate::destination_hooks;

fn destination_request(receipt: &IntegrationCandidateReceipt) -> IntegrationDestinationRequest {
    IntegrationDestinationRequest {
        project_id: receipt.record.request.selection.expected_project_id,
        candidate_id: receipt.record.candidate_id,
        expected_revision: receipt.record.revision,
        expected_merge_digest: receipt.record.merge_digest.clone(),
    }
}
fn observe(
    f: &Fixture,
    receipt: &IntegrationCandidateReceipt,
    stop: &VolumeCancellation,
) -> AuthenticatedIntegrationDestination {
    f.service
        .integration_candidates()
        .observe_destination(&f.session, &destination_request(receipt), &f.blobs, stop)
        .unwrap()
}
fn summary(
    f: &Fixture,
    sample: &AuthenticatedIntegrationDestination,
) -> IntegrationDestinationSummary {
    f.service
        .integration_candidates()
        .destination_summary(&f.session, sample)
        .unwrap()
}
fn page(f: &Fixture, sample: &AuthenticatedIntegrationDestination) -> IntegrationDestinationPage {
    let summary = summary(f, sample);
    f.service
        .integration_candidates()
        .destination_page(&f.session, sample, &summary.observation_digest, 0, 64)
        .unwrap()
}
fn wire(
    kind: &str,
    receipt: &IntegrationCandidateReceipt,
    summary: &IntegrationDestinationSummary,
    pages: &[IntegrationDestinationPage],
) {
    if let Some(path) = std::env::var_os("CODESWITCH_DESTINATION_WIRE") {
        let path = PathBuf::from(path).with_extension(format!("{kind}.json"));
        fs::write(
            path,
            serde_json::to_vec_pretty(
                &serde_json::json!({"receipt":receipt,"summary":summary,"pages":pages}),
            )
            .unwrap(),
        )
        .unwrap();
    }
}
fn files(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, path: &Path, result: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
        for child in fs::read_dir(path).unwrap() {
            let child = child.unwrap().path();
            let metadata = fs::symlink_metadata(&child).unwrap();
            if metadata.is_dir() {
                visit(root, &child, result);
            } else if metadata.is_file() {
                result.insert(
                    child.strip_prefix(root).unwrap().into(),
                    fs::read(child).unwrap(),
                );
            }
        }
    }
    let mut result = std::collections::BTreeMap::new();
    visit(root, root, &mut result);
    result
}
struct AfterObservation;
impl AfterObservation {
    fn set(callback: impl FnOnce() + 'static) -> Self {
        destination_hooks::AFTER.replace(Some(Box::new(callback)));
        Self
    }
}
impl Drop for AfterObservation {
    fn drop(&mut self) {
        destination_hooks::AFTER.replace(None);
        api::hooks::PROJECTION.replace(None);
    }
}
#[test]
fn actual_candidate_preview_preserves_checkout_store_and_exact_pins() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let before = files(&f.source);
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
    let catalog = json(&f.service.project_catalog(&f.session).unwrap()).unwrap();
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let s = summary(&f, &sample);
    let p = page(&f, &sample);
    assert_eq!(files(&f.source), before);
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
        json(&f.service.project_catalog(&f.session).unwrap()).unwrap(),
        catalog
    );
    assert_eq!(s.request.expected_merge_digest, receipt.record.merge_digest);
    assert_eq!(
        json(&s.candidate_source).unwrap(),
        json(&receipt.source).unwrap()
    );
    assert_eq!(
        p.entries
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["app.txt", "right.bin"]
    );
    assert_eq!(p.entries[0].changed_since_capture, Some(false));
    assert_eq!(p.entries[0].destination, p.entries[0].baseline);
    assert_eq!(
        p.entries[0].issues,
        vec![IntegrationDestinationIssue::IndexDiffersFromBaseline]
    );
    assert!(!p.entries[1].captured_working_observed);
    assert_eq!(p.entries[1].candidate.as_ref().unwrap().bytes, 3);
    assert!(s.current_inputs_at_observation && s.preview_only);
    assert!(
        !s.atomic
            && !s.index_compared_to_capture
            && !s.execution_available
            && !s.application_available
    );
    assert!(s
        .blockers
        .contains(&IntegrationDestinationBlocker::CompleteChecksUnavailable));
    wire("candidate", &receipt, &s, &[p]);
}
#[test]
fn unchanged_candidate_has_complete_empty_destination_coverage_without_apply_permission() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [no_edit, no_edit]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let s = summary(&f, &sample);
    let p = page(&f, &sample);
    assert_eq!(s.total_paths, 0);
    assert_eq!(s.issue_paths, 0);
    assert!(p.entries.is_empty());
    assert_eq!(p.next_after, None);
    assert_eq!(
        s.blockers,
        vec![IntegrationDestinationBlocker::CompleteChecksUnavailable]
    );
    assert!(!s.application_available);
    wire("clean", &receipt, &s, &[p]);
}
#[test]
fn dirty_collision_and_real_head_index_changes_remain_read_only_evidence() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    fs::write(f.source.join("app.txt"), b"staged after capture\n").unwrap();
    fs::write(f.source.join("unrelated.txt"), b"unrelated staged\n").unwrap();
    let repo = git2::Repository::open(&f.source).unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let head = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "later original checkout",
            &tree,
            &[],
        )
        .unwrap();
    fs::write(f.source.join("app.txt"), b"local unsaved-for-integration\n").unwrap();
    fs::write(f.source.join("right.bin"), b"user-owned collision").unwrap();
    fs::write(f.source.join("unrelated.txt"), b"unrelated dirty\n").unwrap();
    let before = files(&f.source);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let s = summary(&f, &sample);
    let p = page(&f, &sample);
    assert_eq!(files(&f.source), before);
    assert!(s.head_changed);
    assert_eq!(s.source_head, None);
    assert_eq!(s.observed_head, Some(head.to_string()));
    assert!(s.index_hash.is_some());
    assert_eq!(s.index_entry_count, 2);
    assert_eq!(p.entries[0].changed_since_capture, Some(true));
    assert!(p.entries[0]
        .issues
        .contains(&IntegrationDestinationIssue::IndexDiffersFromBaseline));
    assert_eq!(
        p.entries[1].issues,
        vec![
            IntegrationDestinationIssue::WorkingDiffersFromBaseline,
            IntegrationDestinationIssue::PathCollision
        ]
    );
    assert_eq!(
        s.blockers,
        vec![
            IntegrationDestinationBlocker::HeadChanged,
            IntegrationDestinationBlocker::AffectedPathsNeedReview,
            IntegrationDestinationBlocker::CompleteChecksUnavailable
        ]
    );
    wire("dirty", &receipt, &s, &[p]);
}
#[test]
fn frozen_pages_never_reread_or_repair_later_deleted_destination() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let before = json(&page(&f, &sample)).unwrap();
    fs::remove_dir_all(&f.source).unwrap();
    assert_eq!(json(&page(&f, &sample)).unwrap(), before);
    assert!(f
        .service
        .integration_candidates()
        .observe_destination(
            &f.session,
            &destination_request(&receipt),
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_err());
    assert!(!f.source.exists());
}
#[test]
fn explicit_new_observation_binds_changed_destination_without_mutating_prior_sample() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let first = observe(&f, &receipt, &VolumeCancellation::default());
    let old = summary(&f, &first);
    fs::write(f.source.join("app.txt"), b"later editor\n").unwrap();
    let next = observe(&f, &receipt, &VolumeCancellation::default());
    assert_ne!(
        summary(&f, &next).observation_digest,
        old.observation_digest
    );
    assert_eq!(
        summary(&f, &first).observation_digest,
        old.observation_digest
    );
    assert_eq!(
        page(&f, &first).entries[0].changed_since_capture,
        Some(false)
    );
    assert_eq!(page(&f, &next).entries[0].changed_since_capture, Some(true));
}
#[test]
fn stopped_plan_retains_authentic_preview_with_current_inputs_unavailable() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let first = observe(&f, &receipt, &VolumeCancellation::default());
    assert!(summary(&f, &first).current_inputs_at_observation);
    stop_plan(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let s = summary(&f, &sample);
    let p = page(&f, &sample);
    assert!(!s.current_inputs_at_observation);
    assert_eq!(
        s.blockers[0],
        IntegrationDestinationBlocker::CurrentInputsUnavailable
    );
    assert!(summary(&f, &first).current_inputs_at_observation);
    assert!(!s.application_available);
    wire("stopped-plan", &receipt, &s, &[p]);
}
#[test]
fn final_current_eligibility_recheck_observes_plan_stop_during_destination_read() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let db = f.database.clone();
    let session = f.session.clone();
    let command = PlanCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: r.expected_team_revision,
        team_id: r.selection.expected_team_id,
        actor: PlanActor::User,
        operation: PlanOperation::Stop,
    };
    let _hook = AfterObservation::set(move || {
        let store = Store::open(&db, &KEY).unwrap();
        PlanRegistry::new(&store)
            .execute(&session, &command)
            .unwrap();
    });
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    assert!(!summary(&f, &sample).current_inputs_at_observation);
}
#[test]
fn cancelled_original_operation_cannot_return_or_read_retained_sample() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let api = f.service.integration_candidates();
    let stop = VolumeCancellation::default();
    let sample = observe(&f, &receipt, &stop);
    let s = summary(&f, &sample);
    stop.cancel();
    assert!(api.destination_summary(&f.session, &sample).is_err());
    assert!(api
        .destination_page(&f.session, &sample, &s.observation_digest, 0, 64)
        .is_err());
    assert!(api
        .observe_destination(&f.session, &destination_request(&receipt), &f.blobs, &stop)
        .is_err());
}
#[test]
fn cancellation_after_filesystem_observation_returns_no_core_sample() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let stop = VolumeCancellation::default();
    let cancel = stop.clone();
    let _hook = AfterObservation::set(move || cancel.cancel());
    assert!(f
        .service
        .integration_candidates()
        .observe_destination(&f.session, &destination_request(&receipt), &f.blobs, &stop)
        .is_err());
}
#[test]
fn malformed_foreign_and_stale_request_pins_are_rejected() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let original = destination_request(&receipt);
    for case in 0..6 {
        let mut request = original.clone();
        match case {
            0 => request.project_id = Uuid::nil(),
            1 => request.project_id = Uuid::new_v4(),
            2 => request.candidate_id = Uuid::new_v4(),
            3 => request.expected_revision = 2,
            4 => request.expected_merge_digest = "f".repeat(64),
            _ => request.expected_merge_digest = "x".repeat(8192),
        };
        assert!(
            f.service
                .integration_candidates()
                .observe_destination(
                    &f.session,
                    &request,
                    &f.blobs,
                    &VolumeCancellation::default()
                )
                .is_err(),
            "case {case}"
        );
    }
    let mut wire = json(&original).unwrap();
    wire["destinationPath"] = json!("/tmp/arbitrary");
    assert!(serde_json::from_value::<IntegrationDestinationRequest>(wire).is_err());
}
#[test]
fn missing_candidate_index_capture_or_saved_receipt_rejects_history_and_fresh_preview() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    for key in [
        record_key(&r),
        index_key(&r),
        format!(
            "workspace.capture.v1.{}",
            artifacts[0].source.job.capture_id
        ),
    ] {
        let _override = Override::set(key, None);
        let api = f.service.integration_candidates();
        assert!(api.destination_summary(&f.session, &sample).is_err());
        assert!(api
            .observe_destination(
                &f.session,
                &destination_request(&receipt),
                &f.blobs,
                &VolumeCancellation::default()
            )
            .is_err());
    }
}
#[test]
fn source_evidence_removed_during_observation_is_not_downgraded_to_ineligible_preview() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let key = record_key(&r);
    let _hook = AfterObservation::set(move || {
        api::hooks::PROJECTION.replace(Some((key, None)));
    });
    assert!(f
        .service
        .integration_candidates()
        .observe_destination(
            &f.session,
            &destination_request(&receipt),
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_err());
}
#[test]
fn changed_core_cannot_reuse_sample_but_current_core_can_make_explicit_fresh_observation() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let next = f.service.begin_execution_lifecycle().unwrap();
    let api = f.service.integration_candidates();
    assert!(api.destination_summary(&f.session, &sample).is_err());
    assert!(api.destination_summary(&next, &sample).is_err());
    let fresh = api
        .observe_destination(
            &next,
            &destination_request(&receipt),
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap();
    assert!(
        !api.destination_summary(&next, &fresh)
            .unwrap()
            .application_available
    );
}
#[test]
fn encrypted_frozen_blob_corruption_cannot_be_replaced_with_destination_claim() {
    let f = Fixture::new();
    let artifacts = outputs(&f, [left, right]);
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let path = f
        ._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", receipt.record.frozen_record.hash));
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(path, bytes).unwrap();
    assert!(f
        .service
        .integration_candidates()
        .observe_destination(
            &f.session,
            &destination_request(&receipt),
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_err());
}
#[test]
fn every_sorted_affected_path_is_paged_once_with_exact_sample_identity() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [
            |p| {
                for n in 0..70 {
                    fs::write(p.join(format!("entry-{n:03}.txt")), n.to_string()).unwrap();
                }
            },
            no_edit,
        ],
    );
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    let sample = observe(&f, &receipt, &VolumeCancellation::default());
    let s = summary(&f, &sample);
    let first = page(&f, &sample);
    let api = f.service.integration_candidates();
    let last = api
        .destination_page(&f.session, &sample, &s.observation_digest, 64, 64)
        .unwrap();
    assert_eq!(s.total_paths, 70);
    assert_eq!(s.issue_paths, 0);
    assert_eq!(first.entries.len(), 64);
    assert_eq!(first.next_after, Some(64));
    assert_eq!(last.entries.len(), 6);
    assert_eq!(last.entries[5].path, "entry-069.txt");
    assert_eq!(last.next_after, None);
    for (after, limit) in [(0, 0), (0, 65), (71, 1)] {
        assert!(api
            .destination_page(&f.session, &sample, &s.observation_digest, after, limit)
            .is_err());
    }
    assert!(api
        .destination_page(&f.session, &sample, &"0".repeat(64), 0, 64)
        .is_err());
    assert!(api
        .destination_page(&f.session, &sample, &s.observation_digest, 70, 64)
        .unwrap()
        .entries
        .is_empty());
    wire("pages", &receipt, &s, &[first, last]);
}
#[test]
fn conflicted_candidate_requires_conflict_inspection_and_cannot_produce_apply_preview() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [left, |p| {
            fs::write(p.join("app.txt"), b"conflicting right\n").unwrap()
        }],
    );
    let r = request(&f, &artifacts);
    let receipt = publish(&f, &r);
    assert_eq!(
        receipt.record.outcome,
        IntegrationCandidateOutcome::Conflicts
    );
    assert!(f
        .service
        .integration_candidates()
        .observe_destination(
            &f.session,
            &destination_request(&receipt),
            &f.blobs,
            &VolumeCancellation::default()
        )
        .is_err());
}
