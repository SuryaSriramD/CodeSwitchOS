use super::*;
use serde_json::json;
use std::sync::{Arc, Barrier};

const KEY: [u8; 32] = [116; 32];

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Store,
    epoch: Uuid,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claims.db");
        let store = Store::open(&path, &KEY).unwrap();
        let epoch = Uuid::new_v4();
        seed_empty_fixture(&store, epoch);
        Self {
            _dir: dir,
            path,
            store,
            epoch,
            project: Uuid::new_v4(),
        }
    }
    fn spec(&self) -> RequestClaimSpec {
        let root = current_root(&self.store.lock().unwrap(), &KEY)
            .unwrap()
            .unwrap();
        RequestClaimSpec {
            epoch: self.epoch,
            expected_root_revision: root.commit.body.revision,
            request_id: Uuid::new_v4(),
            project_id: self.project,
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: hex::encode(Sha256::digest(b"the immutable original user request")),
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", self.project),
                expected_revision: 0,
            },
        }
    }
}

// Test-only bootstrap. Production has no initializer: a future migration must
// prove complete legacy/pending membership before making an archive available.
pub(crate) fn seed_empty_fixture(store: &Store, epoch: Uuid) {
    let command = Uuid::new_v4().to_string();
    let root = seal_root(
        &store.key,
        RootBody {
            version: 1,
            epoch: epoch.to_string(),
            revision: 1,
            root_hash: empty_hashes()[0].clone(),
            previous_digest: None,
            command_id: command.clone(),
        },
    )
    .unwrap();
    let value = serde_json::to_value(&root).unwrap();
    let app = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let result = store
        .commit_with_inventory(
            "request-claim-fixture-genesis",
            0,
            &command,
            &value,
            &[NewEvent::new(ROOT_PROJECT, ROOT_EVENT, value.clone())],
            &[],
            &[],
            &CommitInventory {
                primary: app.clone(),
                command: app.clone(),
                companions: Default::default(),
                events: vec![app],
            },
        )
        .unwrap();
    let mut c = store.lock().unwrap();
    let tx = c.transaction().unwrap();
    tx.execute("INSERT INTO request_claim_roots(revision,command_id,event_sequence,commit_json) VALUES(1,?1,?2,?3)",params![command,result.last_sequence,serde_json::to_string(&root).unwrap()]).unwrap();
    tx.execute(
        "UPDATE request_claim_head SET revision=1,commit_digest=?1 WHERE singleton=1",
        [digest(&root).unwrap()],
    )
    .unwrap();
    tx.commit().unwrap();
}

fn claim(store: &Store, spec: &RequestClaimSpec) -> Result<RequestClaimCommit> {
    claim_observed(store, spec, |_| Ok(()))
}
fn claim_observed(
    store: &Store,
    spec: &RequestClaimSpec,
    observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
) -> Result<RequestClaimCommit> {
    let dispatch = store.dispatch_guard()?;
    let key = format!("turn.{}", spec.turn_id);
    let update = ProjectionUpdate {
        key: format!("locator.{}", spec.request_id),
        expected_revision: 0,
        value: json!({"turn":spec.turn_id.to_string()}),
    };
    let mut inventory = CommitInventory::project(&spec.project_id.to_string(), 1);
    inventory.companions.insert(
        update.key.clone(),
        InventoryAttribution::project(spec.project_id.to_string()),
    );
    store.commit_request_claim_observed(
        &dispatch,
        spec,
        &key,
        0,
        &json!({"text":"original retained input","turn":spec.turn_id.to_string()}),
        &[NewEvent::new(
            spec.project_id.to_string(),
            "accepted-input",
            json!({"request":spec.request_id.to_string()}),
        )],
        &[update],
        &[],
        &inventory,
        observer,
    )
}
fn assert_fresh(result: RequestClaimCommit, spec: &RequestClaimSpec) {
    match result {
        RequestClaimCommit::Fresh { receipt, claim } => {
            assert!(!receipt.duplicate);
            assert_eq!(
                claim.into_identity(),
                (spec.request_id, spec.epoch, spec.expected_root_revision + 1)
            );
        }
        RequestClaimCommit::Existing { .. } => panic!("first atomic claim was not fresh"),
    }
}
fn assert_existing(result: RequestClaimCommit) {
    match result {
        RequestClaimCommit::Existing { receipt } => assert!(receipt.duplicate),
        _ => panic!("recovered request acquired a second fresh claim"),
    }
}
fn assert_no_request(store: &Store, spec: &RequestClaimSpec) {
    assert!(store
        .load_command_projection(
            &format!("turn.{}", spec.turn_id),
            &spec.request_id.to_string()
        )
        .unwrap()
        .is_none());
    assert!(store
        .load_projection(&format!("locator.{}", spec.request_id))
        .unwrap()
        .is_none());
}

#[test]
fn new_schema_is_dormant_and_generic_receipts_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("new.db"), &KEY).unwrap();
    let fixture = Fixture::new();
    let spec = fixture.spec();
    assert_eq!(
        store
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::Unavailable
    );
    assert!(matches!(
        claim(&store, &spec),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    assert_no_request(&store, &spec);
    let receipt = store
        .commit(
            "ordinary",
            0,
            "existing-generic",
            &json!({"unchanged":true}),
            &[],
        )
        .unwrap();
    let duplicate = store
        .commit(
            "ordinary",
            0,
            "existing-generic",
            &json!({"unchanged":true}),
            &[],
        )
        .unwrap();
    assert_eq!(receipt.revision, duplicate.revision);
    assert!(duplicate.duplicate);
    assert_eq!(
        store
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::Unavailable
    );
}

#[test]
fn first_claim_is_atomic_and_exact_retry_after_later_claims_and_reopen_is_history_only() {
    let fixture = Fixture::new();
    let first = fixture.spec();
    assert_fresh(claim(&fixture.store, &first).unwrap(), &first);
    for _ in 0..4 {
        let later = fixture.spec();
        assert_fresh(claim(&fixture.store, &later).unwrap(), &later);
    }
    assert_existing(claim(&fixture.store, &first).unwrap());
    let expected = fixture
        .store
        .inspect_request_claim(first.project_id, first.request_id)
        .unwrap();
    let reopened = Store::open(&fixture.path, &KEY).unwrap();
    assert_eq!(
        reopened
            .inspect_request_claim(first.project_id, first.request_id)
            .unwrap(),
        expected
    );
    assert_existing(claim(&reopened, &first).unwrap());
    let c = reopened.lock().unwrap();
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM commands WHERE command_id=?1",
            [first.request_id.to_string()],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    assert!(
        c.query_row("SELECT count(*) FROM request_claim_nodes", [], |r| r
            .get::<_, usize>(0))
            .unwrap()
            <= 5 * (DEPTH + 1)
    );
}

#[test]
fn lost_commit_reply_never_reissues_a_fresh_claim() {
    let fixture = Fixture::new();
    let spec = fixture.spec();
    let result = claim_observed(&fixture.store, &spec, |boundary| {
        if boundary == observation::CommitBoundary::Committed {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    assert_existing(claim(&fixture.store, &spec).unwrap());
    assert!(matches!(
        fixture
            .store
            .inspect_request_claim(spec.project_id, spec.request_id)
            .unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
}

#[test]
fn every_precommit_fault_rolls_back_nodes_root_domain_locator_receipt_and_inventory() {
    for boundary in [
        observation::CommitBoundary::TransactionOpened,
        observation::CommitBoundary::EventStaged,
        observation::CommitBoundary::EventsStaged,
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
    ] {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        assert!(
            claim_observed(&fixture.store, &spec, |actual| if actual == boundary {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            })
            .is_err()
        );
        assert_no_request(&fixture.store, &spec);
        assert_eq!(
            fixture
                .store
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM request_claim_nodes", [], |r| r
                    .get::<_, u64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            fixture
                .store
                .inspect_request_claim(spec.project_id, spec.request_id)
                .unwrap(),
            RequestClaimInspection::UnusedAtRoot {
                epoch: spec.epoch,
                revision: 1
            }
        );
        assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
    }
}

#[test]
fn same_global_uuid_cannot_be_reused_by_another_project_or_changed_descriptor() {
    let fixture = Fixture::new();
    let mut spec = fixture.spec();
    assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
    spec.descriptor_digest = hex::encode(Sha256::digest(b"changed request"));
    assert!(matches!(
        claim(&fixture.store, &spec),
        Err(Error::IdempotencyConflict)
    ));
    spec.project_id = Uuid::new_v4();
    spec.lifecycle_guard.key = format!("project.lifecycle.v1.{}", spec.project_id);
    assert!(matches!(
        claim(&fixture.store, &spec),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        fixture
            .store
            .inspect_request_claim(spec.project_id, spec.request_id),
        Err(Error::IdempotencyConflict)
    ));
}

#[test]
fn stale_negative_observation_and_changed_epoch_cannot_claim() {
    let fixture = Fixture::new();
    let mut stale = fixture.spec();
    let other = fixture.spec();
    assert_fresh(claim(&fixture.store, &other).unwrap(), &other);
    assert!(matches!(
        claim(&fixture.store, &stale),
        Err(Error::RevisionConflict { .. })
    ));
    assert_no_request(&fixture.store, &stale);
    stale.epoch = Uuid::new_v4();
    assert!(matches!(
        claim(&fixture.store, &stale),
        Err(Error::IntegrityFailed)
    ));
}

#[test]
fn active_lifecycle_is_rechecked_and_deletion_never_claims_even_at_current_revision() {
    let fixture = Fixture::new();
    let mut spec = fixture.spec();
    fixture
        .store
        .commit(
            &spec.lifecycle_guard.key,
            0,
            "deletion-fence",
            &json!({"state":"deleting"}),
            &[],
        )
        .unwrap();
    assert!(matches!(
        claim(&fixture.store, &spec),
        Err(Error::GuardConflict { .. })
    ));
    spec.lifecycle_guard.expected_revision = 1;
    assert!(matches!(
        claim(&fixture.store, &spec),
        Err(Error::IntegrityFailed)
    ));
    assert_no_request(&fixture.store, &spec);
}

#[test]
fn fresh_claim_authenticates_native_lifecycle_instead_of_mutable_active_state() {
    for damage in ["none", "unowned", "missing", "rollback"] {
        let fixture = Fixture::new();
        let mut spec = fixture.spec();
        let value = json!({"schema_version":1,"project_id":spec.project_id,"generation":1,"state":"active"});
        if damage == "unowned" {
            fixture
                .store
                .commit(&spec.lifecycle_guard.key, 0, "active-unowned", &value, &[])
                .unwrap();
        } else {
            fixture
                .store
                .commit_with_inventory(
                    &spec.lifecycle_guard.key,
                    0,
                    "active-owned",
                    &value,
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&spec.project_id.to_string(), 0),
                )
                .unwrap();
        }
        spec.lifecycle_guard.expected_revision = 1;
        if matches!(damage, "missing" | "rollback") {
            fixture.store.commit_with_inventory(&spec.lifecycle_guard.key, 1, "deleting-owned", &json!({"schema_version":1,"project_id":spec.project_id,"generation":2,"state":"deleting"}), &[], &[], &[], &CommitInventory::project(&spec.project_id.to_string(), 0)).unwrap();
            let c = fixture.store.lock().unwrap();
            if damage == "missing" {
                c.pragma_update(None, "foreign_keys", "OFF").unwrap();
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [&spec.lifecycle_guard.key],
                )
                .unwrap();
                spec.lifecycle_guard.expected_revision = 0;
            } else {
                c.execute(
                    "UPDATE projections SET revision=1,value_json=?2 WHERE projection_key=?1",
                    params![
                        spec.lifecycle_guard.key,
                        serde_json::to_string(&value).unwrap()
                    ],
                )
                .unwrap();
            }
        }
        if damage == "none" {
            assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
        } else {
            assert!(
                matches!(claim(&fixture.store, &spec), Err(Error::IntegrityFailed)),
                "{damage}"
            );
            assert_no_request(&fixture.store, &spec);
        }
    }
}

#[test]
fn missing_occupied_body_or_locator_never_becomes_an_unused_request() {
    for damage in ["body", "locator"] {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
        if damage == "locator" {
            // SQL locator loss is not authority loss; exact lookup still uses
            // the retained authenticated path and original immutable receipt.
            fixture
                .store
                .lock()
                .unwrap()
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [format!("locator.{}", spec.request_id)],
                )
                .unwrap();
            assert_existing(claim(&fixture.store, &spec).unwrap());
        } else {
            fixture
                .store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                    [spec.request_id.to_string()],
                )
                .unwrap();
            assert!(fixture
                .store
                .inspect_request_claim(spec.project_id, spec.request_id)
                .is_err());
            assert!(claim(&fixture.store, &spec).is_err());
        }
    }
}

#[test]
fn retained_tombstone_identity_cannot_become_a_fresh_request_when_content_is_removed() {
    let fixture = Fixture::new();
    let spec = fixture.spec();
    assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
    let later = fixture.spec();
    assert_fresh(claim(&fixture.store, &later).unwrap(), &later);
    let root = current_root(&fixture.store.lock().unwrap(), &KEY)
        .unwrap()
        .unwrap();
    assert!(prove(
        &fixture.store.lock().unwrap(),
        &root.commit.body.root_hash,
        spec.request_id
    )
    .unwrap()
    .leaf
    .is_some());
    // This deliberately is NOT an authorized redaction workflow. The future
    // redaction contract must supply a valid tombstone receipt; until then
    // missing historical content is a fenced recovery error, never reuse.
    fixture
        .store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
            [spec.request_id.to_string()],
        )
        .unwrap();
    assert!(fixture
        .store
        .inspect_request_claim(spec.project_id, spec.request_id)
        .is_err());
    assert!(claim(&fixture.store, &spec).is_err());
}

#[test]
fn missing_nonempty_node_and_forged_empty_path_fail_closed() {
    for damage in ["missing", "forged-empty"] {
        let fixture = Fixture::new();
        let spec = fixture.spec();
        assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
        let root = current_root(&fixture.store.lock().unwrap(), &KEY)
            .unwrap()
            .unwrap();
        if damage == "missing" {
            fixture
                .store
                .lock()
                .unwrap()
                .execute(
                    "DELETE FROM request_claim_nodes WHERE hash=?1",
                    [&root.commit.body.root_hash],
                )
                .unwrap();
        } else {
            let empty = empty_hashes();
            let forged = serde_json::to_string(&Node::Branch {
                depth: 0,
                left: empty[1].clone(),
                right: empty[1].clone(),
            })
            .unwrap();
            fixture
                .store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE request_claim_nodes SET node_json=?1 WHERE hash=?2",
                    params![forged, root.commit.body.root_hash],
                )
                .unwrap();
        }
        assert!(fixture
            .store
            .inspect_request_claim(spec.project_id, spec.request_id)
            .is_err());
        assert!(claim(&fixture.store, &spec).is_err());
    }
}

#[test]
fn latest_immutable_event_blocks_removed_root_or_reverted_head() {
    for damage in ["root", "head", "missing-head", "event", "mac"] {
        let fixture = Fixture::new();
        let before = current_root(&fixture.store.lock().unwrap(), &KEY)
            .unwrap()
            .unwrap();
        let spec = fixture.spec();
        assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
        let c = fixture.store.lock().unwrap();
        match damage {
            "root" => {
                c.execute("DELETE FROM request_claim_roots WHERE revision=2", [])
                    .unwrap();
            }
            "head" => {
                c.execute(
                    "UPDATE request_claim_head SET revision=1,commit_digest=?1",
                    [before.digest],
                )
                .unwrap();
            }
            "missing-head" => {
                c.execute("DELETE FROM request_claim_head", []).unwrap();
            }
            "event" => {
                c.pragma_update(None, "foreign_keys", "OFF").unwrap();
                c.execute("DELETE FROM events WHERE sequence=(SELECT max(event_sequence) FROM request_claim_roots)",[]).unwrap();
            }
            "mac" => {
                c.execute("UPDATE request_claim_roots SET commit_json=json_set(commit_json,'$.mac',?1) WHERE revision=2",["0".repeat(64)]).unwrap();
            }
            _ => unreachable!(),
        }
        drop(c);
        assert!(
            fixture
                .store
                .inspect_request_claim(spec.project_id, spec.request_id)
                .is_err(),
            "{damage}"
        );
        assert!(claim(&fixture.store, &spec).is_err(), "{damage}");
    }
}

#[test]
fn coherent_forged_empty_root_cannot_authorize_an_unrelated_new_request() {
    let fixture = Fixture::new();
    let occupied = fixture.spec();
    assert_fresh(claim(&fixture.store, &occupied).unwrap(), &occupied);
    let pending = fixture.spec();
    let mut root = current_root(&fixture.store.lock().unwrap(), &KEY)
        .unwrap()
        .unwrap()
        .commit;
    // Make locator, table and event agree about a fabricated empty map. Retain
    // the original MAC: table consistency alone must not authenticate this root.
    root.body.root_hash = empty_hashes()[0].clone();
    let forged = serde_json::to_string(&root).unwrap();
    {
        let c = fixture.store.lock().unwrap();
        c.execute(
            "UPDATE request_claim_roots SET commit_json=?1 WHERE revision=2",
            [&forged],
        )
        .unwrap();
        c.execute("UPDATE events SET payload_json=?1 WHERE sequence=(SELECT event_sequence FROM request_claim_roots WHERE revision=2)", [&forged]).unwrap();
        c.execute(
            "UPDATE request_claim_head SET commit_digest=?1 WHERE singleton=1",
            [digest(&root).unwrap()],
        )
        .unwrap();
    }
    // Use an unrelated UUID, so the generic original-command check cannot be
    // the reason this fabricated nonmembership observation is rejected.
    assert!(matches!(
        fixture
            .store
            .inspect_request_claim(pending.project_id, pending.request_id),
        Err(Error::IntegrityFailed)
    ));
    assert!(matches!(
        claim(&fixture.store, &pending),
        Err(Error::IntegrityFailed)
    ));
    assert_no_request(&fixture.store, &pending);
}

#[test]
fn unrelated_generic_command_id_cannot_be_omitted_then_claimed() {
    let fixture = Fixture::new();
    let spec = fixture.spec();
    fixture
        .store
        .commit(
            "legacy-used-id",
            0,
            &spec.request_id.to_string(),
            &json!({"legacy":true}),
            &[],
        )
        .unwrap();
    assert!(matches!(
        claim(&fixture.store, &spec),
        Err(Error::IntegrityFailed)
    ));
    assert!(fixture
        .store
        .load_projection(&format!("locator.{}", spec.request_id))
        .unwrap()
        .is_none());
    assert_eq!(
        fixture
            .store
            .load_command_projection("legacy-used-id", &spec.request_id.to_string())
            .unwrap(),
        Some(json!({"legacy":true}))
    );
}

#[test]
fn independent_store_contenders_produce_only_one_fresh_claim() {
    let fixture = Fixture::new();
    let spec = Arc::new(fixture.spec());
    let stores = [
        Store::open(&fixture.path, &KEY).unwrap(),
        Store::open(&fixture.path, &KEY).unwrap(),
    ];
    let barrier = Arc::new(Barrier::new(2));
    let threads = stores
        .into_iter()
        .map(|store| {
            let spec = spec.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                match claim(&store, &spec) {
                    Ok(RequestClaimCommit::Fresh { .. }) => 1,
                    Ok(RequestClaimCommit::Existing { .. }) => 0,
                    Err(Error::DispatchBusy) => 0,
                    Err(error) => panic!("{error}"),
                }
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum::<usize>(),
        1
    );
    assert_existing(claim(&fixture.store, &spec).unwrap());
}

#[test]
fn encrypted_backup_restore_retains_claims_without_minting_freshness() {
    let fixture = Fixture::new();
    let spec = fixture.spec();
    assert_fresh(claim(&fixture.store, &spec).unwrap(), &spec);
    let backup = fixture._dir.path().join("archive.backup");
    fixture.store.backup_to(&backup).unwrap();
    let before = Sha256::digest(fs::read(&backup).unwrap());
    let restored =
        Store::restore_from(&backup, fixture._dir.path().join("restored.db"), &KEY).unwrap();
    assert_existing(claim(&restored, &spec).unwrap());
    assert_eq!(Sha256::digest(fs::read(&backup).unwrap()), before);
}

#[test]
fn latest_root_discovery_uses_bounded_immutable_event_index() {
    let fixture = Fixture::new();
    let c = fixture.store.lock().unwrap();
    let plan=c.prepare("EXPLAIN QUERY PLAN SELECT sequence,payload_json FROM events INDEXED BY request_claim_root_events WHERE kind='native.request_claim.root.v1' ORDER BY sequence DESC LIMIT 1").unwrap().query_map([],|r|r.get::<_,String>(3)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
    assert!(plan
        .iter()
        .any(|line| line.contains("request_claim_root_events")));
    assert!(!plan.iter().any(|line| line.contains("TEMP B-TREE")));
}

#[test]
fn schema_six_upgrade_preserves_v5_receipts_and_only_migrates_restored_destination() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v5.db");
    let store = Store::open(&path, &KEY).unwrap();
    store
        .commit(
            "prior",
            0,
            "legacy-receipt",
            &json!({"exact":"retained"}),
            &[],
        )
        .unwrap();
    let receipt = store
        .load_command_evidence("prior", "legacy-receipt")
        .unwrap();
    {
        let c = store.lock().unwrap();
        remove_dormant_schema_for_legacy_fixture(&c);
        c.execute(
            "DELETE FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
        )
        .unwrap();
        c.pragma_update(None, "user_version", 5).unwrap();
    }
    let backup = dir.path().join("v5.backup");
    store.backup_to(&backup).unwrap();
    drop(store);
    let bytes = Sha256::digest(fs::read(&backup).unwrap());
    let restored = Store::restore_from(&backup, dir.path().join("new.db"), &KEY).unwrap();
    assert_eq!(
        restored
            .load_command_evidence("prior", "legacy-receipt")
            .unwrap(),
        receipt
    );
    assert_eq!(
        restored
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(
        restored
            .inspect_request_claim(Uuid::new_v4(), Uuid::new_v4())
            .unwrap(),
        RequestClaimInspection::Unavailable
    );
    assert_eq!(Sha256::digest(fs::read(&backup).unwrap()), bytes);
    assert_eq!(
        open_keyed(&backup, &KEY, true)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let upgraded = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        upgraded
            .load_command_evidence("prior", "legacy-receipt")
            .unwrap(),
        receipt
    );
    drop(upgraded);
    assert!(Store::open(&path, &KEY).is_ok());
}

#[test]
fn failed_schema_six_creation_keeps_prior_header_and_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v5.db");
    let store = Store::open(&path, &KEY).unwrap();
    store
        .commit("prior", 0, "retained", &json!({"exact":true}), &[])
        .unwrap();
    {
        let c = store.lock().unwrap();
        remove_dormant_schema_for_legacy_fixture(&c);
        c.execute(
            "DELETE FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
        )
        .unwrap();
        c.pragma_update(None, "user_version", 5).unwrap();
        c.execute("CREATE VIEW request_claim_nodes AS SELECT 1", [])
            .unwrap();
    }
    drop(store);
    assert!(Store::open(&path, &KEY).is_err());
    let c = open_keyed(&path, &KEY, false).unwrap();
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        5
    );
    assert_eq!(
        c.query_row(
            "SELECT projection_json FROM commands WHERE command_id='retained'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        serde_json::to_string(&json!({"exact":true})).unwrap()
    );
    c.execute("DROP VIEW request_claim_nodes", []).unwrap();
    drop(c);
    assert!(Store::open(&path, &KEY).is_ok());
}

#[path = "request_claims_campaign_tests.rs"]
mod campaign;
