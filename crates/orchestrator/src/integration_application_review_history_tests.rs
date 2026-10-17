use super::*;

fn save(
    f: &Fixture,
    source: &ApplicationReviewRequest,
    id: u128,
    phase: ApplicationReviewPhase,
) -> ApplicationReviewRequest {
    let mut r = source.clone();
    r.command_id = Uuid::from_u128(id);
    let mut i = inputs(f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    match phase {
        ApplicationReviewPhase::Intent => {}
        ApplicationReviewPhase::Planned => {
            assert_eq!(p.advance(&f.blobs).unwrap().phase, phase);
        }
        ApplicationReviewPhase::Ready => {
            assert_eq!(ready(&mut p, &f.blobs).phase, phase);
        }
    }
    r
}

fn page(
    f: &Fixture,
    project: Uuid,
    cursor: Option<&ApplicationReviewHistoryCursor>,
    limit: usize,
) -> ApplicationReviewHistoryPage {
    f.service
        .integration_candidates()
        .list_application_reviews(
            &f.session,
            project,
            cursor,
            limit,
            &VolumeOperationOptions::default(),
        )
        .unwrap()
}

#[test]
fn history_discovers_all_phases_without_original_requests_or_writes() {
    let f = Fixture::new();
    let r = candidate(&f);
    let requests = [
        save(&f, &r, 10, ApplicationReviewPhase::Intent),
        save(&f, &r, 30, ApplicationReviewPhase::Planned),
        save(&f, &r, 50, ApplicationReviewPhase::Ready),
    ];
    let before: Vec<_> = requests
        .iter()
        .map(|r| {
            f.service
                .store
                .load_projection(&ledger::key(r))
                .unwrap()
                .unwrap()
        })
        .collect();
    let source_bytes = fs::read(f.source.join("app.txt")).unwrap();
    let head = fs::read(f.source.join(".git/HEAD")).unwrap();
    let index = fs::read(f.source.join(".git/index")).ok();
    let first = page(&f, r.project_id, None, 2);
    assert_eq!(first.scanned_keys, 2);
    assert_eq!(
        first.entries[0].receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Intent
    );
    assert_eq!(
        first.entries[1].receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    let last = page(&f, r.project_id, first.next_cursor.as_ref(), 2);
    assert_eq!(last.scanned_keys, 1);
    assert!(last.next_cursor.is_none());
    assert_eq!(
        last.entries[0].receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Ready
    );
    for (i, entry) in first.entries.iter().chain(&last.entries).enumerate() {
        assert_eq!(entry.command_id, Some(requests[i].command_id));
        let receipt = entry.receipt.as_ref().unwrap();
        assert_eq!(receipt.request, requests[i]);
        assert!(receipt.duplicate);
        assert!(!receipt.application_available);
        assert!(entry.issue.is_none());
        let after = f
            .service
            .store
            .load_projection(&ledger::key(&requests[i]))
            .unwrap()
            .unwrap();
        assert_eq!(after.revision, before[i].revision);
        assert_eq!(after.value, before[i].value);
    }
    assert_eq!(fs::read(f.source.join("app.txt")).unwrap(), source_bytes);
    assert_eq!(fs::read(f.source.join(".git/HEAD")).unwrap(), head);
    assert_eq!(fs::read(f.source.join(".git/index")).ok(), index);
}

#[test]
fn history_pages_have_fixed_high_key_but_are_not_a_snapshot() {
    let f = Fixture::new();
    let r = candidate(&f);
    save(&f, &r, 20, ApplicationReviewPhase::Intent);
    save(&f, &r, 60, ApplicationReviewPhase::Intent);
    let first = page(&f, r.project_id, None, 1);
    for id in [10, 40, 80] {
        save(&f, &r, id, ApplicationReviewPhase::Intent);
    }
    let second = page(&f, r.project_id, first.next_cursor.as_ref(), 16);
    assert_eq!(
        second
            .entries
            .iter()
            .map(|e| e.command_id.unwrap().as_u128())
            .collect::<Vec<_>>(),
        [40, 60]
    );
    assert!(second.next_cursor.is_none());
    assert_eq!(page(&f, r.project_id, None, 16).scanned_keys, 5);
}

#[test]
fn history_restart_discovers_receipts_and_rejects_prior_cursor_and_session() {
    let f = Fixture::new();
    let r = candidate(&f);
    save(&f, &r, 10, ApplicationReviewPhase::Intent);
    save(&f, &r, 20, ApplicationReviewPhase::Ready);
    let first = page(&f, r.project_id, None, 1);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = reopened.begin_execution_lifecycle().unwrap();
    let history = reopened.integration_candidates();
    let options = VolumeOperationOptions::default();
    assert!(history
        .list_application_reviews(
            &core,
            r.project_id,
            first.next_cursor.as_ref(),
            16,
            &options
        )
        .is_err());
    assert!(history
        .list_application_reviews(&f.session, r.project_id, None, 16, &options)
        .is_err());
    let fresh = history
        .list_application_reviews(&core, r.project_id, None, 16, &options)
        .unwrap();
    assert_eq!(fresh.entries.len(), 2);
    assert_eq!(
        fresh.entries[1].receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Ready
    );
    assert!(fresh
        .entries
        .iter()
        .all(|e| !e.receipt.as_ref().unwrap().application_available));
}

#[test]
fn history_reports_missing_rolled_back_and_replaced_heads_as_issues() {
    let _reset = HookReset;
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = inputs(&f, &r, &VolumeOperationOptions::default());
    let mut p = sample(&mut i);
    let intent = f.service.store.load_projection(&ledger::key(&r)).unwrap();
    ready(&mut p, &f.blobs);
    drop(p);
    drop(i);
    for projection in [None, intent] {
        ledger::PROJECTION.replace(Some((ledger::key(&r), projection)));
        let row = page(&f, r.project_id, None, 16).entries.remove(0);
        assert_eq!(row.command_id, Some(r.command_id));
        assert!(row.receipt.is_none());
        assert_eq!(
            row.issue,
            Some(ApplicationReviewHistoryIssue::UnverifiableRecord)
        );
    }
    ledger::PROJECTION.replace(None);
    f.service
        .store
        .commit(
            &ledger::key(&r),
            3,
            "replace-review-head",
            &serde_json::json!({"invalid": true}),
            &[],
        )
        .unwrap();
    let row = page(&f, r.project_id, None, 16).entries.remove(0);
    assert!(row.receipt.is_none());
    assert_eq!(
        row.issue,
        Some(ApplicationReviewHistoryIssue::UnverifiableRecord)
    );
}

#[test]
fn history_bad_key_and_untrusted_request_do_not_hide_later_valid_review() {
    let f = Fixture::new();
    let r = candidate(&f);
    let good = save(&f, &r, 20, ApplicationReviewPhase::Intent);
    let prefix = format!("integration.application.review.v1.{}.", r.project_id);
    f.service
        .store
        .commit(
            &format!("{prefix}000-invalid"),
            0,
            "bad-key",
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    let invented = Uuid::from_u128(10);
    let original = f
        .service
        .store
        .load_projection(&ledger::key(&good))
        .unwrap()
        .unwrap();
    f.service
        .store
        .commit(
            &format!("{prefix}{invented}"),
            0,
            &format!("application-review:{invented}:1"),
            &original.value,
            &[],
        )
        .unwrap();
    let first = page(&f, r.project_id, None, 1);
    assert_eq!(
        first.entries[0].issue,
        Some(ApplicationReviewHistoryIssue::MalformedKey)
    );
    assert!(first.entries[0].command_id.is_none());
    let next = page(&f, r.project_id, first.next_cursor.as_ref(), 1);
    assert_eq!(
        next.entries[0].issue,
        Some(ApplicationReviewHistoryIssue::UnverifiableRecord)
    );
    assert!(next.entries[0].receipt.is_none());
    let last = page(&f, r.project_id, next.next_cursor.as_ref(), 1);
    assert_eq!(last.entries[0].receipt.as_ref().unwrap().request, good);
    assert!(last.next_cursor.is_none());
}

#[test]
fn history_rejects_cancelled_expired_foreign_and_unbounded_reads() {
    let f = Fixture::new();
    let r = candidate(&f);
    let service = f.service.integration_candidates();
    let options = VolumeOperationOptions::default();
    for (project, limit) in [
        (Uuid::nil(), 1),
        (Uuid::new_v4(), 1),
        (r.project_id, 0),
        (r.project_id, 17),
    ] {
        assert!(service
            .list_application_reviews(&f.session, project, None, limit, &options)
            .is_err());
    }
    assert_eq!(page(&f, r.project_id, None, 16).scanned_keys, 0);
    let cancelled = VolumeOperationOptions::default();
    cancelled.cancellation.cancel();
    assert!(service
        .list_application_reviews(&f.session, r.project_id, None, 16, &cancelled)
        .is_err());
    let expired = VolumeOperationOptions {
        timeout: Duration::from_nanos(1),
        ..VolumeOperationOptions::default()
    };
    assert!(service
        .list_application_reviews(&f.session, r.project_id, None, 16, &expired)
        .is_err());
    assert!(expired.cancellation.is_cancelled());
}

#[test]
fn history_survives_navigation_and_plan_stop_but_cursors_cannot_cross_projects() {
    let f = Fixture::new();
    let r = candidate(&f);
    let saved = save(&f, &r, 10, ApplicationReviewPhase::Ready);
    save(&f, &r, 20, ApplicationReviewPhase::Intent);
    let first = page(&f, r.project_id, None, 1);
    stop_plan(&f, &r);
    let other = f._temp.path().join("other-source");
    fs::create_dir(&other).unwrap();
    git2::Repository::init(&other).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    f.service
        .open_project_fixture(
            &f.session,
            &crate::service::projects::OpenProjectRequest {
                command_id: "history-navigate-away".into(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: crate::service::projects::ProjectOpenOperation::Register {
                    name: "Other project".into(),
                    root_path: other.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    let other_id = f
        .service
        .project_catalog(&f.session)
        .unwrap()
        .selected_project_id
        .unwrap();
    assert!(f
        .service
        .integration_candidates()
        .list_application_reviews(
            &f.session,
            other_id,
            first.next_cursor.as_ref(),
            16,
            &VolumeOperationOptions::default()
        )
        .is_err());
    let history = page(&f, r.project_id, None, 16);
    assert_eq!(history.entries[0].receipt.as_ref().unwrap().request, saved);
    assert_eq!(history.entries.len(), 2);
    assert_eq!(page(&f, other_id, None, 16).scanned_keys, 0);
}

#[test]
fn history_authenticates_original_source_and_does_not_assert_blob_availability() {
    let f = Fixture::new();
    let r = candidate(&f);
    let saved = save(&f, &r, 10, ApplicationReviewPhase::Planned);
    let history = page(&f, r.project_id, None, 16);
    assert_eq!(
        history.entries[0].receipt.as_ref().unwrap().phase,
        ApplicationReviewPhase::Planned
    );
    let inspected = f
        .service
        .integration_candidates()
        .inspect_application_review(
            &f.session,
            &saved,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )
        .unwrap();
    assert!(inspected
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Missing));
    let key = super::super::super::ledger::record_key(r.project_id, r.candidate_id);
    let old = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            old.revision,
            "replace-source-head",
            &serde_json::json!({"unverifiable":true}),
            &[],
        )
        .unwrap();
    let history = page(&f, r.project_id, None, 16);
    assert!(history.entries[0].receipt.is_none());
    assert_eq!(
        history.entries[0].issue,
        Some(ApplicationReviewHistoryIssue::UnverifiableRecord)
    );
}
