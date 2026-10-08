use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [203; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    projects: Vec<Uuid>,
    quarantines: Vec<Uuid>,
    request: Option<Uuid>,
}
impl Fixture {
    fn new(domains: usize, owner: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("blockers.db"), &APP_KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &APP_KEY).unwrap();
        let mut projects = (0..domains)
            .map(|n| Uuid::from_u128(n as u128 + 100))
            .collect::<Vec<_>>();
        let policies = projects
            .iter()
            .map(|p| {
                (
                    p.to_string(),
                    json!({"privatePolicy":"source-only private policy"}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let request = owner.then(Uuid::new_v4);
        let conversations = if let Some(request) = request {
            let project = Uuid::new_v4();
            projects.push(project);
            json!([{"id":Uuid::new_v4(),"projectId":project,"title":"source-only private title","updatedAt":1,"turns":[{"id":Uuid::new_v4(),"commandId":request,"phase":"interrupted","prompt":"source-only private prompt"}]}])
        } else {
            json!([])
        };
        if domains > 0 || owner {
            store
                .commit(
                    SourceNamespace::Journal.key(),
                    0,
                    "blocker-source",
                    &json!({"conversations":conversations,"failoverPolicies":policies}),
                    &[],
                )
                .unwrap();
        }
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"f".repeat(64), 0)
            .unwrap();
        while !store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            store.step_archive_migration_identities(&gate).unwrap();
        }
        let mut quarantines = vec![];
        while let Some(handle) = store.prepare_next_archive_body_item(&gate).unwrap() {
            let reason = if matches!(
                handle.item().kind(),
                ArchiveMigrationItemKind::ActiveTurn { .. }
            ) {
                ArchiveBodyQuarantine::OwnerEvidenceRequired
            } else {
                ArchiveBodyQuarantine::NativeValidationRequired
            };
            quarantines.push(handle.publication_id());
            store
                .publish_archive_body_item(
                    &gate,
                    &blobs,
                    &handle,
                    &ArchiveMappedBodyItem::Quarantine(reason),
                )
                .unwrap();
        }
        while !store
            .archive_migration_source_validation_progress(&gate)
            .unwrap()
            .sources_complete
        {
            store
                .step_archive_migration_source_validation(&gate)
                .unwrap();
        }
        drop(gate);
        Self {
            dir,
            store,
            projects,
            quarantines,
            request,
        }
    }
    fn finish(&self) -> ArchiveBlockerAccountingProgress {
        let gate = self.store.dispatch_guard().unwrap();
        loop {
            let value = self.store.step_archive_blocker_accounting(&gate).unwrap();
            if value.complete {
                return value;
            }
        }
    }
    fn query(&self, project: Uuid) -> Result<ArchiveScopedBlockers> {
        let gate = self.store.dispatch_guard()?;
        self.store.read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: project,
            },
        )
    }
}
#[test]
fn complete_ledger_accounts_each_original_quarantine_and_authenticates_other_scope_absence() {
    let f = Fixture::new(2, false);
    let unrelated = Uuid::new_v4();
    assert!(f.query(unrelated).is_err());
    {
        let gate = f.store.dispatch_guard().unwrap();
        let first = f.store.step_archive_blocker_accounting(&gate).unwrap();
        assert!(!first.complete);
        assert_eq!(first.accounted_quarantines, 1);
    }
    assert!(f.query(unrelated).is_err());
    let done = f.finish();
    assert_eq!(done.accounted_quarantines, 2);
    assert_eq!(
        done.after_publication_revision,
        done.through_publication_revision
    );
    for project in &f.projects {
        assert_eq!(f.query(*project).unwrap().unresolved_count(), 1);
    }
    let clear = f.query(unrelated).unwrap();
    assert!(!clear.is_blocked());
    assert_eq!(clear.unresolved_count(), 0);
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .validate_archive_scoped_blockers(&gate, &clear)
        .unwrap();
    for publication in &f.quarantines {
        let original = f
            .store
            .read_archive_quarantine_accounting(&gate, *publication)
            .unwrap()
            .unwrap();
        assert_eq!(original.original_publication, *publication);
        assert!(matches!(
            original.scope,
            ArchiveBlockerScope::Project { .. }
        ));
    }
    assert!(f
        .store
        .read_archive_quarantine_accounting(&gate, Uuid::new_v4())
        .unwrap()
        .is_none());
    let before = f.store.latest_command_id(KEY).unwrap();
    assert_eq!(
        f.store.step_archive_blocker_accounting(&gate).unwrap(),
        done
    );
    assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn unresolved_owner_is_application_wide_and_original_request_bytes_stay_unchanged() {
    let f = Fixture::new(0, true);
    let project = f.projects[0];
    let request = f.request.unwrap();
    let before = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        project,
        request,
    )
    .unwrap()
    .unwrap();
    f.finish();
    assert!(f.query(Uuid::new_v4()).unwrap().is_blocked());
    let after = request_claims::original_request_projection_in(
        &f.store.lock().unwrap(),
        &APP_KEY,
        project,
        request,
    )
    .unwrap()
    .unwrap();
    assert_eq!(before.projection, after.projection);
    assert_eq!(before.result, after.result);
    let c = f.store.lock().unwrap();
    let exposed:u64=c.query_row("SELECT COUNT(*) FROM commands WHERE (projection_key LIKE 'ordinary.archive.v1.blocker-page.%' OR (projection_key=?1 AND json_extract(projection_json,'$.accounting') IS NOT NULL)) AND projection_json LIKE '%source-only private%'",[KEY],|r|r.get(0)).unwrap();
    assert_eq!(exposed, 0);
}
#[test]
fn immutable_pages_split_and_reopen_with_positive_and_negative_proofs() {
    let f = Fixture::new(35, false);
    let done = f.finish();
    assert_eq!(done.accounted_quarantines, 35);
    let reopened = Store::open(f.dir.path().join("blockers.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    for project in &f.projects {
        let value = reopened
            .read_archive_scoped_blockers(
                &gate,
                ArchiveBlockerQuery::Conversation {
                    project_id: *project,
                    conversation_id: Uuid::new_v4(),
                },
            )
            .unwrap();
        assert_eq!(value.unresolved_count(), 1);
    }
    assert!(!reopened
        .read_archive_scoped_blockers(
            &gate,
            ArchiveBlockerQuery::ProjectCleanup {
                project_id: Uuid::new_v4()
            }
        )
        .unwrap()
        .is_blocked());
    for id in &f.quarantines {
        assert!(reopened
            .read_archive_quarantine_accounting(&gate, *id)
            .unwrap()
            .is_some());
    }
}
#[test]
fn missing_or_tampered_scope_page_never_becomes_an_empty_scope() {
    for remove in [false, true] {
        let f = Fixture::new(1, false);
        f.finish();
        let digest = {
            let c = f.store.lock().unwrap();
            head(&c, &APP_KEY)
                .unwrap()
                .record
                .accounting
                .unwrap()
                .scopes
                .unwrap()
                .digest
        };
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            let command = format!("archive-blocker-page:{digest}");
            if remove {
                c.execute("DELETE FROM commands WHERE command_id=?1", [command])
                    .unwrap();
            } else {
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                    [command],
                )
                .unwrap();
            }
        }
        assert!(f.query(Uuid::new_v4()).is_err());
    }
}
#[test]
fn missing_ledger_original_cannot_be_read_as_an_unknown_unused_publication() {
    let f = Fixture::new(1, false);
    f.finish();
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [f.quarantines[0].to_string()],
        )
        .unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_archive_quarantine_accounting(&gate, f.quarantines[0])
        .is_err());
}
#[test]
fn rollback_or_loss_of_accounting_head_fails_against_retained_root() {
    for remove in [false, true] {
        let f = Fixture::new(2, false);
        let before = f.store.load_projection(KEY).unwrap().unwrap();
        f.finish();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if remove {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
                    .unwrap();
            } else {
                c.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    params![
                        before.revision,
                        serde_json::to_string(&before.value).unwrap(),
                        KEY
                    ],
                )
                .unwrap();
            }
        }
        assert!(f.query(Uuid::new_v4()).is_err());
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.step_archive_blocker_accounting(&gate).is_err());
    }
}
#[test]
fn accounting_faults_roll_back_all_pages_or_resume_after_lost_ack_without_double_count() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let f = Fixture::new(1, false);
        let before = request_claims::historical_root_state(&f.store.lock().unwrap(), &APP_KEY)
            .unwrap()
            .unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_archive_blocker_accounting_observed(&gate, |seen| if seen == boundary {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            })
            .is_err());
        drop(gate);
        let c = f.store.lock().unwrap();
        let value = head(&c, &APP_KEY).unwrap();
        let after = request_claims::historical_root_state(&c, &APP_KEY)
            .unwrap()
            .unwrap();
        if boundary == Committed {
            assert_eq!(
                value
                    .record
                    .accounting
                    .unwrap()
                    .progress
                    .accounted_quarantines,
                1
            );
            assert_eq!(after.1, before.1 + 1);
        } else {
            assert!(value.record.accounting.is_none());
            assert_eq!(after, before);
            let pages:u64=c.query_row("SELECT COUNT(*) FROM commands WHERE projection_key LIKE 'ordinary.archive.v1.blocker-page.%'",[],|r|r.get(0)).unwrap();
            assert_eq!(pages, 0);
        }
        drop(c);
        let done = f.finish();
        assert_eq!(done.accounted_quarantines, 1);
        assert_eq!(f.query(f.projects[0]).unwrap().unresolved_count(), 1);
    }
}
#[test]
fn frozen_original_publication_gap_and_changed_source_block_complete_accounting() {
    for source in [false, true] {
        let f = Fixture::new(2, false);
        let before = f.store.latest_command_id(KEY).unwrap();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if source {
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id='blocker-source'",
                    [],
                )
                .unwrap();
            } else {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [f.quarantines[0].to_string()],
                )
                .unwrap();
            }
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f.store.step_archive_blocker_accounting(&gate).is_err());
        assert_eq!(f.store.latest_command_id(KEY).unwrap(), before);
    }
}
#[test]
fn empty_source_still_requires_explicit_accounting_and_remains_dormant() {
    let f = Fixture::new(0, false);
    assert!(f.query(Uuid::new_v4()).is_err());
    let done = f.finish();
    assert_eq!(done.accounted_quarantines, 0);
    assert!(done.complete);
    assert!(!f.query(Uuid::new_v4()).unwrap().is_blocked());
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn scoped_observation_rejects_native_field_changes_and_other_store_state() {
    let f = Fixture::new(1, false);
    f.finish();
    let mut value = f.query(Uuid::new_v4()).unwrap();
    value.query = ArchiveBlockerQuery::ProjectCleanup {
        project_id: f.projects[0],
    };
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_archive_scoped_blockers(&gate, &value)
        .is_err());
    drop(gate);
    let other = Fixture::new(0, false);
    other.finish();
    let value = f.query(Uuid::new_v4()).unwrap();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(other
        .store
        .validate_archive_scoped_blockers(&gate, &value)
        .is_err());
}

#[path = "ordinary_archive_owner_resolution_tests.rs"]
mod owner_resolution_tests;

#[path = "ordinary_archive_activation_tests.rs"]
mod activation_tests;

#[path = "ordinary_archive_settlement_tests.rs"]
mod settlement_tests;

#[path = "ordinary_archive_append_tests.rs"]
mod append_tests;
