use super::*;
use serde_json::json;
const KEY: [u8; 32] = [243; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("domain-census.db"), &KEY).unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        Self { dir, store, blobs }
    }
    fn freeze(&self) {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_archive_migration(&gate, &"f".repeat(64), 0)
            .unwrap();
        while !self
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            self.store.step_archive_migration_identities(&gate).unwrap();
        }
    }
    fn observe(&self) -> Result<ArchiveDomainOriginCensus> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .observe_archive_domain_origins(&gate, &self.blobs)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn genuine_empty_frozen_accounting_is_read_only_and_not_activation() {
    let f = Fixture::new();
    f.freeze();
    let before = f.count();
    let view = f.observe().unwrap();
    assert!(view.blockers().is_empty());
    assert!(view.records().is_empty());
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .validate_archive_domain_origins(&gate, &f.blobs, &view)
        .unwrap();
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
    assert_eq!(f.count(), before);
}
#[test]
fn no_frozen_manifest_never_becomes_empty_accounting() {
    let f = Fixture::new();
    assert!(f.observe().is_err());
}
#[test]
fn exact_source_opaque_proposal_without_parent_stays_explicitly_blocked() {
    let f = Fixture::new();
    let parent = Uuid::new_v4();
    let full = format!("{parent}:opaque:Case/ suffix");
    f.store
        .commit(
            SourceNamespace::Journal.key(),
            0,
            "old-journal",
            &json!({"conversations":[],"proposals":{(full):{"phase":"recorded"}}}),
            &[],
        )
        .unwrap();
    f.freeze();
    let view = f.observe().unwrap();
    assert!(view.blockers().iter().any(|v| matches!(
        v,
        ArchiveDomainAccountingBlocker::FrozenDomainOwnershipUnknown {
            source_revision: 1,
            ..
        }
    )));
    assert!(view.records().is_empty());
}
#[test]
fn known_frozen_policy_without_child_is_accounted_as_blocker_not_omitted() {
    let f = Fixture::new();
    let project = Uuid::new_v4();
    f.store
        .commit(
            SourceNamespace::Journal.key(),
            0,
            "old-journal",
            &json!({"conversations":[],"failoverPolicies":{(project.to_string()):{"enabled":true}}}),
            &[],
        )
        .unwrap();
    f.freeze();
    let view = f.observe().unwrap();
    assert!(view.blockers().iter().any(|v| matches!(
        v,
        ArchiveDomainAccountingBlocker::FrozenDomainNeedsPublication {
            source_revision: 1,
            ..
        }
    )));
}
#[test]
fn original_inventory_only_and_commit_only_survivors_never_prove_empty() {
    for table in ["data_inventory_records", "data_inventory_commits"] {
        let f = Fixture::new();
        f.freeze();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if table == "data_inventory_records" {
            c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command','bodyless-unknown','bodyless-unknown',?1,'{}')",["a".repeat(64)]).unwrap();
        } else {
            c.execute("INSERT INTO data_inventory_commits(command_id,base_request_hash,inventory_json,projection_bindings_json) VALUES('bodyless-unknown',?1,'{}','{}')",["a".repeat(64)]).unwrap();
        }
        drop(c);
        assert!(f.observe().is_err());
    }
}
#[test]
fn orphan_domain_head_and_source_head_cannot_be_silent_vacancy() {
    for prefix in [
        "settlement",
        "domain-source.settlement",
        "domain-origin.settlement",
    ] {
        let f = Fixture::new();
        f.freeze();
        let name = format!("{NAMESPACE}{prefix}.{}.{}", Uuid::new_v4(), Uuid::new_v4());
        f.store
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
                [name],
            )
            .unwrap();
        assert!(f.observe().is_err());
    }
}
#[test]
fn frozen_source_body_loss_or_changed_exact_optional_bytes_refuses() {
    for missing in [false, true] {
        let f = Fixture::new();
        f.store
            .commit(
                SourceNamespace::Journal.key(),
                0,
                "old-journal",
                &json!({"conversations":[]}),
                &[],
            )
            .unwrap();
        f.freeze();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if missing {
            c.execute("DELETE FROM commands WHERE command_id='old-journal'", [])
                .unwrap();
        } else {
            c.execute(r#"UPDATE commands SET projection_json='{"conversations":[],"proposals":{}}' WHERE command_id='old-journal'"#,[]).unwrap();
        }
        drop(c);
        assert!(f.observe().is_err());
    }
}
#[test]
fn source_changed_after_capture_and_reopened_store_cannot_reuse_owner() {
    let f = Fixture::new();
    f.freeze();
    let view = f.observe().unwrap();
    f.store
        .commit("unrelated", 0, "later-original", &json!({}), &[])
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_archive_domain_origins(&gate, &f.blobs, &view)
        .is_err());
    drop(gate);
    let path = f.dir.path().join("domain-census.db");
    drop(f.store);
    let reopened = Store::open(path, &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened
        .validate_archive_domain_origins(&gate, &f.blobs, &view)
        .is_err());
}
#[test]
fn foreign_store_guard_and_blob_key_are_refused() {
    let first = Fixture::new();
    first.freeze();
    let second = Fixture::new();
    second.freeze();
    let gate = second.store.dispatch_guard().unwrap();
    assert!(first
        .store
        .observe_archive_domain_origins(&gate, &first.blobs)
        .is_err());
    drop(gate);
    let wrong = BlobStore::open(first.dir.path().join("wrong-blobs"), &[0; 32]).unwrap();
    let gate = first.store.dispatch_guard().unwrap();
    assert!(first
        .store
        .observe_archive_domain_origins(&gate, &wrong)
        .is_err());
}
#[test]
fn full_snapshot_row_limit_is_explicit_and_never_partial_success() {
    let f = Fixture::new();
    f.freeze();
    let c = f.store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    for i in 0..=ROWS {
        c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('command',?1,'unavailable',?2,'{}')",params![format!("bodyless-{i:05}"),"a".repeat(64)]).unwrap();
    }
    drop(c);
    assert!(matches!(f.observe(), Err(Error::InvalidInput)));
}

#[test]
fn retained_parent_projection_and_inventory_only_are_not_omitted() {
    for prefix in ["publication", "metadata", "request"] {
        for inventory_only in [false, true] {
            let f = Fixture::new();
            f.freeze();
            let name = format!("{NAMESPACE}{prefix}.{}", Uuid::new_v4());
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if inventory_only {
                c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('projection',?1,'missing-parent',?2,'{}')",params![name,"a".repeat(64)]).unwrap();
            } else {
                c.execute(
                    "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')",
                    [name],
                )
                .unwrap();
            }
            drop(c);
            assert!(f.observe().is_err());
        }
    }
}
#[test]
fn unknown_archive_namespace_remains_explicitly_unsupported() {
    let f = Fixture::new();
    f.freeze();
    f.store.lock().unwrap().execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('ordinary.archive.v1.future-family',1,'{}')",[]).unwrap();
    assert!(f.observe().unwrap().blockers().iter().any(|b| matches!(
        b,
        ArchiveDomainAccountingBlocker::UnsupportedArchiveRecord { .. }
    )));
}

fn index_child(project: Uuid, active: bool) -> BoundRecord {
    BoundRecord {
        key: if active {
            index::active_key(project)
        } else {
            index::catalog_key(project)
        },
        command_id: format!("ordinary-record:{}:1", Uuid::new_v4()),
        expected_revision: 1,
        projection: if active {
            json!({"format":INDEXED_RECORD_FORMAT,"projectId":project,"generation":2,"activeCount":1})
        } else {
            json!({"format":INDEXED_RECORD_FORMAT,"projectId":project,"generation":2,"conversationCount":1})
        },
        attribution: protected(project),
    }
}
#[test]
fn genuine_catalog_and_active_index_children_require_exact_protected_attribution() {
    let project = Uuid::new_v4();
    for active in [false, true] {
        let record = index_child(project, active);
        assert_eq!(
            child_ownership(&record, project).unwrap(),
            protected(project).ownership
        );
        let mut wrong = record.clone();
        wrong.attribution = InventoryAttribution::project(project.to_string());
        assert!(child_ownership(&wrong, project).is_err());
        let mut wrong = record;
        wrong
            .attribution
            .resources
            .push(InventoryResource::blob(&BlobRef {
                hash: "a".repeat(64),
                size: 1,
            }));
        assert!(child_ownership(&wrong, project).is_err());
    }
}
#[test]
fn protected_discovery_exception_binds_project_format_generation_and_count() {
    let project = Uuid::new_v4();
    for active in [false, true] {
        for field in ["projectId", "format", "generation", "count"] {
            let mut record = index_child(project, active);
            match field {
                "projectId" => record.projection[field] = json!(Uuid::new_v4()),
                "format" => record.projection[field] = json!(INDEXED_RECORD_FORMAT + 1),
                "generation" => record.projection[field] = json!(1),
                _ => {
                    record.projection[if active {
                        "activeCount"
                    } else {
                        "conversationCount"
                    }] = json!(u64::MAX)
                }
            }
            assert!(
                child_ownership(&record, project).is_err(),
                "{active} {field}"
            );
        }
    }
}
#[test]
fn application_ownership_is_not_allowed_for_body_or_lookalike_index_children() {
    let project = Uuid::new_v4();
    for name in [
        format!("{NAMESPACE}settlement.{project}.{}", Uuid::new_v4()),
        format!("{}-lookalike", index::catalog_key(project)),
        index::active_key(Uuid::new_v4()),
    ] {
        let mut record = index_child(project, false);
        record.key = name;
        assert_ne!(
            child_ownership(&record, project).unwrap(),
            record.attribution.ownership
        );
        assert_eq!(
            child_ownership(&record, project).unwrap(),
            InventoryOwnership::project(project.to_string())
        );
    }
}

#[test]
fn exact_uninventoried_native_core_original_is_not_an_archive_source_blocker() {
    let f = Fixture::new();
    f.store
        .commit(
            "execution.authority.v1",
            0,
            "native-core-original",
            &json!({"generation":1}),
            &[NewEvent::new(
                "application",
                "coreStarted",
                json!({"generation":1}),
            )],
        )
        .unwrap();
    f.freeze();
    let before = f.count();
    let view = f.observe().unwrap();
    assert!(view.blockers().is_empty(), "{:?}", view.blockers());
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .validate_archive_domain_origins(&gate, &f.blobs, &view)
        .unwrap();
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
    assert_eq!(f.count(), before);
}

#[test]
fn lost_uninventoried_core_q_keeps_archive_accounting_blocked() {
    let f = Fixture::new();
    f.store
        .commit(
            "execution.authority.v1",
            0,
            "native-core-original",
            &json!({"generation":1}),
            &[],
        )
        .unwrap();
    f.freeze();
    let command = format!(
        "execution-continuity:receipt:v1:{}",
        hex::encode(Sha256::digest(b"native-core-original"))
    );
    let c = rusqlite::Connection::open(f.dir.path().join("domain-census.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
            [command]
        )
        .unwrap(),
        1
    );
    drop(c);
    // The full protected-survivor join now refuses this corrupt original before
    // constructing any census, rather than returning an UnprovenOriginal row.
    // Both contracts prohibit accounting; require the stronger exact refusal.
    let before = f.store.lock().unwrap().total_changes();
    assert!(matches!(f.observe(), Err(Error::IntegrityFailed)));
    assert_eq!(f.store.lock().unwrap().total_changes(), before);
    let dispatch = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&dispatch)
        .unwrap()
        .is_none());
}
