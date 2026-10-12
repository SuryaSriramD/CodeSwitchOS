use super::*;
use serde_json::json;
const KEY: [u8; 32] = [175; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    original: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("coverage.db"), &KEY).unwrap();
        let project = Uuid::new_v4();
        let original = Uuid::new_v4();
        let key = format!("learning.review.job.v1.{original}");
        let update = ProjectionUpdate {
            key: format!("learning.review.catalog.v1.{project}.head"),
            expected_revision: 0,
            value: json!({"retained":"companion routing"}),
        };
        let mut inventory = CommitInventory::project(&project.to_string(), 1);
        inventory.companions.insert(
            update.key.clone(),
            InventoryAttribution::project(project.to_string()),
        );
        store
            .commit_with_inventory(
                &key,
                0,
                &original.to_string(),
                &json!({"retained":"primary routing"}),
                &[NewEvent::new(
                    project.to_string(),
                    "review-fixture",
                    json!({"source":"native"}),
                )],
                &[update],
                &[],
                &inventory,
            )
            .unwrap();
        Self {
            _dir: dir,
            store,
            project,
            original,
        }
    }
    fn begin(&self) -> ReviewerNamespaceCensus {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .begin_reviewer_namespace_census_with_dispatch(&gate)
            .unwrap()
    }
    fn step(&self, run: &mut ReviewerNamespaceCensus) -> Result<ReviewerNamespaceProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .advance_reviewer_namespace_census_with_dispatch(&gate, run)
    }
    fn finish(&self, run: &mut ReviewerNamespaceCensus) -> Result<ReviewerNamespaceProgress> {
        for _ in 0..512 {
            let progress = run.progress()?;
            if progress.complete {
                return Ok(progress);
            }
            self.step(run)?;
        }
        panic!("bounded fixture did not reach namespace completion")
    }
}
#[test]
fn complete_dense_original_and_reverse_physical_coverage_is_read_only() {
    let f = Fixture::new();
    let before = f.store.lock().unwrap().total_changes();
    let mut run = f.begin();
    assert!(!run.progress().unwrap().complete);
    let progress = f.finish(&mut run).unwrap();
    assert_eq!(progress.original_records, 1);
    assert_eq!(progress.namespace_writes, 2);
    assert!(progress.physical_rows > 8);
    assert!(!progress.interrupted);
    assert_eq!(before, f.store.lock().unwrap().total_changes());
    // Completion is a retained native observation, not a serializable owner.
    assert!(f.step(&mut run).is_err());
    assert!(matches!(
        f.store
            .inspect_request_claim(f.project, f.original)
            .unwrap(),
        RequestClaimInspection::Unavailable
    ));
}
#[test]
fn same_store_write_and_replacement_interrupt_original_census() {
    let f = Fixture::new();
    let mut run = f.begin();
    f.step(&mut run).unwrap();
    f.store
        .commit_with_inventory(
            "ordinary.metadata",
            0,
            "intervening-metadata",
            &json!({"value":1}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(f.step(&mut run).is_err());
    assert!(run.progress().unwrap().interrupted);
    assert!(f.step(&mut run).is_err());
    let mut fresh = f.begin();
    let other = Fixture::new();
    assert!(other.step(&mut fresh).is_err());
    assert!(!fresh.progress().unwrap().complete);
}
#[test]
fn surviving_orphan_in_any_reverse_family_cannot_complete() {
    for damage in 0..5 {
        let f = Fixture::new();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            match damage {
                0 => {
                    c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('learning.review.scheduler.v1',1,'{}')",[]).unwrap();
                }
                1 => {
                    c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[f.original.to_string()]).unwrap();
                }
                2 => {
                    c.execute("UPDATE event_search SET body='changed source'", [])
                        .unwrap();
                }
                3 => {
                    c.execute("DELETE FROM outbox", []).unwrap();
                }
                _ => {
                    c.execute(
                        "DELETE FROM data_inventory_commits WHERE command_id=?1",
                        [f.original.to_string()],
                    )
                    .unwrap();
                }
            }
        }
        let before = f.store.lock().unwrap().total_changes();
        let gate = f.store.dispatch_guard().unwrap();
        let opened = f.store.begin_reviewer_namespace_census_with_dispatch(&gate);
        drop(gate);
        if let Ok(mut run) = opened {
            assert!(f.finish(&mut run).is_err(), "damage {damage}");
            assert!(run.progress().unwrap().interrupted);
        }
        assert_eq!(before, f.store.lock().unwrap().total_changes());
    }
}
#[test]
fn missing_public_original_with_protected_witnesses_never_means_empty_namespace() {
    for private in [false, true] {
        let f = Fixture::new();
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let command = if private {
            format!(
                "execution-continuity:footprint:v1:{}",
                hex::encode(Sha256::digest(f.original.to_string().as_bytes()))
            )
        } else {
            f.original.to_string()
        };
        c.execute("DELETE FROM commands WHERE command_id=?1", [command])
            .unwrap();
        drop(c);
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .begin_reviewer_namespace_census_with_dispatch(&gate)
            .is_err());
    }
}
#[test]
fn unknown_protected_reviewer_family_is_a_blocker_not_prefix_exemption() {
    let f = Fixture::new();
    f.store
        .commit_with_inventory(
            "learning.review.unknown.v1",
            0,
            "unknown-review-metadata",
            &json!({"value":1}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let mut run = f.begin();
    assert!(f.finish(&mut run).is_err());
    assert!(run.progress().unwrap().interrupted);
}
#[test]
fn historical_schema_control_cannot_masquerade_as_a_native_private_recipe() {
    let f = Fixture::new();
    let c = f.store.lock().unwrap();
    // Equal-looking private namespace is deliberately inserted without a native
    // protected original. The original anchor itself remains valid.
    c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('execution.continuity.footprint.v1.forged',1,'{}')",[]).unwrap();
    drop(c);
    let mut run = f.begin();
    assert!(f.finish(&mut run).is_err());
    assert!(run.progress().unwrap().interrupted);
}
