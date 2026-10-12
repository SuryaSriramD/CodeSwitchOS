//! Real protected original recipes; these minimal records grant no execution.
use super::*;
use serde_json::json;
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    qualification: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("qualification.db"), &[151; 32]).unwrap();
        Self {
            _dir: dir,
            store,
            project: Uuid::new_v4(),
            qualification: Uuid::new_v4(),
        }
    }
    fn name(&self) -> String {
        format!("native.qualification.v1.{}", self.qualification)
    }
    fn write(&self, revision: u64, owned: bool) -> Value {
        let value = json!({"id":self.qualification,"revision":revision,"binding":{"projectId":self.project},"revoked":revision==2});
        let event = NewEvent::new(
            "application:native-qualification",
            if revision == 1 {
                "nativeLaunchFilesMeasured"
            } else {
                "nativeQualificationRevoked"
            },
            value.clone(),
        );
        if owned {
            self.store
                .commit_with_inventory(
                    &self.name(),
                    revision - 1,
                    &format!("qualification-{revision}"),
                    &value,
                    &[event],
                    &[],
                    &[],
                    &CommitInventory::project(&self.project.to_string(), 1),
                )
                .unwrap();
        } else {
            self.store
                .commit_guarded(
                    &self.name(),
                    revision - 1,
                    &format!("qualification-{revision}"),
                    &value,
                    &[event],
                    &[],
                )
                .unwrap();
        }
        value
    }
    fn read(&self, revision: u64) -> Result<Option<NativeQualificationOriginal>> {
        self.store.read_native_qualification_original(
            self.project,
            self.qualification,
            &format!("qualification-{revision}"),
            revision,
        )
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn actual_owned_original_and_event_survive_revocation_without_head_substitution() {
    let f = Fixture::new();
    let first = f.write(1, true);
    f.write(2, true);
    let before = f.count();
    let original = f.read(1).unwrap().unwrap();
    assert_eq!(original.evidence.projection, first);
    assert!(original.project_owned);
    assert_eq!(original.evidence.events.len(), 1);
    assert!(f.read(2).unwrap().unwrap().project_owned);
    assert_eq!(f.count(), before);
    assert!(f
        .store
        .read_native_qualification_original(Uuid::new_v4(), f.qualification, "qualification-1", 1)
        .is_err());
}
#[test]
fn genuine_legacy_original_stays_historical_after_new_owned_revocation() {
    let f = Fixture::new();
    let first = f.write(1, false);
    f.write(2, true);
    let before = f.count();
    let old = f.read(1).unwrap().unwrap();
    assert_eq!(old.evidence.projection, first);
    assert!(!old.project_owned);
    assert!(f.read(2).unwrap().unwrap().project_owned);
    assert_eq!(f.count(), before);
    assert_eq!(
        f.store
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM data_inventory_commits WHERE command_id='qualification-1'",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        0
    );
}
#[test]
fn original_missing_public_private_or_changed_event_never_repairs_or_becomes_unused() {
    for damage in ["public", "private", "event", "inventory"] {
        let f = Fixture::new();
        f.write(1, true);
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let changed=match damage {
            "public"=>c.execute("DELETE FROM commands WHERE command_id='qualification-1'",[]).unwrap(),
            "private"=>c.execute("DELETE FROM projections WHERE projection_key=?1",[footprint::key("qualification-1")]).unwrap(),
            "event"=>c.execute("UPDATE events SET payload_json='{}' WHERE kind='nativeLaunchFilesMeasured'",[]).unwrap(),
            "inventory"=>c.execute("DELETE FROM data_inventory_records WHERE record_kind='event' AND origin_command_id='qualification-1'",[]).unwrap(),
            _=>unreachable!(),
        };
        assert_eq!(changed, 1);
        drop(c);
        let before = f.count();
        assert!(f.read(1).is_err(), "{damage}");
        assert_eq!(f.count(), before);
    }
}
#[test]
fn changed_same_public_record_and_event_cannot_replace_protected_original() {
    let f = Fixture::new();
    let mut value = f.write(1, true);
    value["revoked"] = json!(true);
    let c = f.store.lock().unwrap();
    let bytes = serde_json::to_string(&value).unwrap();
    assert_eq!(
        c.execute(
            "UPDATE commands SET projection_json=?1 WHERE command_id='qualification-1'",
            [&bytes]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            params![bytes, f.name()]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "UPDATE events SET payload_json=?1 WHERE kind='nativeLaunchFilesMeasured'",
            [&bytes]
        )
        .unwrap(),
        1
    );
    drop(c);
    let before = f.count();
    assert!(f.read(1).is_err());
    assert_eq!(f.count(), before);
}
