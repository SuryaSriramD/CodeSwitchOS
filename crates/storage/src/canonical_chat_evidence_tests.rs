//! Actual protected storage originals and atomic compatibility state. The body
//! below tests the lower metadata recipe; genuine byte custody is qualified by
//! the orchestrator's local-process tests, not by this synthetic payload.
use super::*;
use crate::observation::CommitBoundary;
use serde_json::json;
const TEST_KEY: [u8; 32] = [203; 32];
struct Native {
    name: String,
    command: String,
    head: Value,
    events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
    attribution: CommitInventory,
}
impl Native {
    fn prepare(store: &Store) -> Self {
        let core = "execution.authority.v1";
        if store.load_projection(core).unwrap().is_none() {
            store
                .commit_with_inventory(
                    core,
                    0,
                    "canonical-test-core",
                    &json!({"generation":1}),
                    &[],
                    &[],
                    &[],
                    &inventory(),
                )
                .unwrap();
        }
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let command = Uuid::new_v4();
        let name = format!("ordinary-chat.evidence.v1:{conversation}");
        let attribution = CommitInventory::project(&project.to_string(), 0);
        store
            .commit_with_inventory(
                &name,
                0,
                &format!("ordinary-chat.evidence:{}", Uuid::new_v4()),
                &json!({"format":1,"receipt":{"projectId":project,"conversationId":conversation}}),
                &[],
                &[],
                &[],
                &attribution,
            )
            .unwrap();
        let head = json!({"format":2,"receipt":{"projectId":project,"conversationId":conversation,"commandId":command}});
        let event = NewEvent::new(
            project.to_string(),
            "ordinaryChatEvidence",
            json!({"format":2,"commandId":command,"identity":{"projectId":project,"conversationId":conversation},"data":{"kind":"nativeTransportBatch","observation":{"format":1}},"raw":{"status":"omitted","reason":"storage recipe fixture"}}),
        );
        let mut attribution = CommitInventory::project(&project.to_string(), 1);
        attribution.primary.ownership.application = true;
        attribution.command.ownership.application = true;
        attribution.events[0].ownership.application = true;
        Self {
            name,
            command: format!("ordinary-chat.evidence:{command}"),
            head,
            events: vec![event],
            guards: vec![
                ProjectionGuard {
                    key: core.into(),
                    expected_revision: store.load_projection(core).unwrap().unwrap().revision,
                },
                ProjectionGuard {
                    key: format!("project.lifecycle.v1.{project}"),
                    expected_revision: 0,
                },
            ],
            attribution,
        }
    }
    fn publish(
        &self,
        store: &Store,
        observer: &mut impl FnMut(CommitBoundary) -> Result<()>,
    ) -> Result<CommitResult> {
        let gate = store.dispatch_guard()?;
        store.commit_native_transport_evidence_observed(
            &gate,
            &self.name,
            1,
            &self.command,
            &self.head,
            &self.events,
            &self.guards,
            &self.attribution,
            observer,
        )
    }
}
fn fixture() -> (tempfile::TempDir, Store, Native) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("store.db"), &TEST_KEY).unwrap();
    let native = Native::prepare(&store);
    (dir, store, native)
}
fn counts(store: &Store) -> (u64, u64, u64, i64) {
    store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM projections),(SELECT count(*) FROM events),(SELECT version FROM storage_format_versions WHERE format='canonical_chat_evidence')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}
/// Reused only by the real borrowed backup package test.
pub(crate) fn publish_fixture(store: &Store) {
    Native::prepare(store)
        .publish(store, &mut |_| Ok(()))
        .unwrap();
}
#[test]
fn first_native_receipt_activates_atomically_and_cold_duplicate_keeps_original() {
    let (dir, store, native) = fixture();
    assert_eq!(verify(&store.lock().unwrap(), &TEST_KEY).unwrap(), 1);
    let result = native.publish(&store, &mut |_| Ok(())).unwrap();
    assert!(!result.duplicate);
    assert_eq!(verify(&store.lock().unwrap(), &TEST_KEY).unwrap(), 2);
    let before = counts(&store);
    drop(store);
    let reopened = Store::open(dir.path().join("store.db"), &TEST_KEY).unwrap();
    let recovered = native.publish(&reopened, &mut |_| Ok(())).unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.revision, result.revision);
    assert_eq!(recovered.first_sequence, result.first_sequence);
    assert_eq!(recovered.last_sequence, result.last_sequence);
    assert_eq!(counts(&reopened), before);
    reopened
        .authenticate_native_transport_evidence(
            &native.name,
            &native.command,
            &Projection {
                revision: 2,
                value: native.head,
            },
        )
        .unwrap();
}
#[test]
fn interruption_at_each_actual_publication_boundary_has_no_half_activation() {
    for (target, occurrence) in [
        (CommitBoundary::EventStaged, 1),
        (CommitBoundary::ProjectionStaged, 1),
        (CommitBoundary::ProjectionStaged, 2),
        (CommitBoundary::BeforeCommit, 1),
        (CommitBoundary::Committed, 1),
    ] {
        let (dir, store, native) = fixture();
        let before = counts(&store);
        let mut seen = 0;
        assert!(native
            .publish(&store, &mut |boundary| {
                if boundary == target {
                    seen += 1;
                    if seen == occurrence {
                        return Err(Error::InvalidInput);
                    }
                }
                Ok(())
            })
            .is_err());
        assert_eq!(seen, occurrence);
        if target == CommitBoundary::Committed {
            assert_eq!(counts(&store).3, 2)
        } else {
            assert_eq!(counts(&store), before)
        }
        drop(store);
        let reopened = Store::open(dir.path().join("store.db"), &TEST_KEY).unwrap();
        let receipt = native.publish(&reopened, &mut |_| Ok(())).unwrap();
        assert_eq!(receipt.duplicate, target == CommitBoundary::Committed);
        assert_eq!(verify(&reopened.lock().unwrap(), &TEST_KEY).unwrap(), 2);
    }
}
#[test]
fn reserved_native_originals_cannot_be_minted_by_generic_commit() {
    let (_dir, store, native) = fixture();
    let before = counts(&store);
    assert!(store
        .commit_with_inventory(
            &native.name,
            1,
            &native.command,
            &native.head,
            &native.events,
            &[],
            &native.guards,
            &native.attribution
        )
        .is_err());
    assert!(store
        .commit_with_inventory(
            CONTROL,
            0,
            ACTIVATION,
            &json!({"format":2}),
            &[],
            &[],
            &[],
            &inventory()
        )
        .is_err());
    assert_eq!(counts(&store), before);
}
#[test]
fn damaged_or_rolled_back_compatibility_never_opens_as_format_one() {
    for damage in 0..8 {
        let (dir, store, native) = fixture();
        native.publish(&store, &mut |_| Ok(())).unwrap();
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match damage {
            0 => {
                c.execute(
                    "UPDATE storage_format_versions SET version=1 WHERE format=?1",
                    [FORMAT_NAME],
                )
                .unwrap();
            }
            1 => {
                c.execute(
                    "DELETE FROM storage_format_versions WHERE format=?1",
                    [FORMAT_NAME],
                )
                .unwrap();
            }
            2 => {
                c.execute(
                    "UPDATE storage_format_versions SET version=99 WHERE format=?1",
                    [FORMAT_NAME],
                )
                .unwrap();
            }
            3 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{:x}",
                        Sha256::digest(ACTIVATION.as_bytes())
                    )],
                )
                .unwrap();
            }
            4 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{:x}",
                        Sha256::digest(native.command.as_bytes())
                    )],
                )
                .unwrap();
            }
            5 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [&native.command],
                )
                .unwrap();
            }
            6 => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [CONTROL])
                    .unwrap();
            }
            7 => {
                c.execute(
                    "UPDATE storage_format_versions SET version=1 WHERE format=?1",
                    [FORMAT_NAME],
                )
                .unwrap();
                c.execute(
                    "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
                    [ACTIVATION],
                )
                .unwrap();
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [ACTIVATION],
                )
                .unwrap();
                c.execute("DELETE FROM commands WHERE command_id=?1", [ACTIVATION])
                    .unwrap();
                c.execute("DELETE FROM projections WHERE projection_key=?1", [CONTROL])
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(verify(&c, &TEST_KEY).is_err(), "damage {damage}");
        drop(c);
        assert!(native.publish(&store, &mut |_| Ok(())).is_err());
        drop(store);
        assert!(
            Store::open(dir.path().join("store.db"), &TEST_KEY).is_err(),
            "damage {damage}"
        );
    }
}
#[test]
fn format_two_without_its_protected_original_is_unavailable() {
    let (dir, store, _native) = fixture();
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE storage_format_versions SET version=2 WHERE format=?1",
            [FORMAT_NAME],
        )
        .unwrap();
    assert!(verify(&store.lock().unwrap(), &TEST_KEY).is_err());
    drop(store);
    assert!(Store::open(dir.path().join("store.db"), &TEST_KEY).is_err());
}

#[test]
fn historical_native_originals_survive_later_evidence_heads_and_cold_open_without_writes() {
    let (dir, store, native) = fixture();
    let first = native.publish(&store, &mut |_| Ok(())).unwrap();
    let project = native.head["receipt"]["projectId"].as_str().unwrap();
    let later_id = Uuid::new_v4();
    let later_command = format!("ordinary-chat.evidence:{later_id}");
    let mut later_head = native.head.clone();
    later_head["format"] = json!(1);
    later_head["receipt"]["commandId"] = json!(later_id);
    let later_event = NewEvent::new(
        project,
        "ordinaryChatEvidence",
        json!({"format":1,"commandId":later_id,"identity":{"projectId":project,"conversationId":native.head["receipt"]["conversationId"]},"data":{"kind":"providerNotification","method":"turn/started"},"raw":{"status":"omitted","reason":"storage history fixture"}}),
    );
    let later = store
        .commit_with_inventory(
            &native.name,
            first.revision,
            &later_command,
            &later_head,
            &[later_event],
            &[],
            &native.guards,
            &CommitInventory::project(project, 1),
        )
        .unwrap();
    assert_eq!(later.revision, first.revision + 1);
    let second_id = Uuid::new_v4();
    let second_command = format!("ordinary-chat.evidence:{second_id}");
    let mut second_head = native.head.clone();
    second_head["receipt"]["commandId"] = json!(second_id);
    let mut second_payload = native.events[0].payload.clone();
    second_payload["commandId"] = json!(second_id);
    let second_event = NewEvent::new(project, "ordinaryChatEvidence", second_payload);
    let second = {
        let gate = store.dispatch_guard().unwrap();
        store
            .commit_native_transport_evidence_with_dispatch(
                &gate,
                &native.name,
                later.revision,
                &second_command,
                &second_head,
                &[second_event],
                &native.guards,
                &native.attribution,
            )
            .unwrap()
    };
    assert_eq!(second.revision, later.revision + 1);
    let before = counts(&store);
    drop(store);
    let reopened = Store::open(dir.path().join("store.db"), &TEST_KEY).unwrap();
    let current = reopened.load_projection(&native.name).unwrap().unwrap();
    assert_eq!(current.revision, second.revision);
    assert_eq!(current.value, second_head);
    for (command, revision, value) in [
        (&native.command, first.revision, &native.head),
        (&second_command, second.revision, &second_head),
    ] {
        reopened
            .authenticate_native_transport_evidence(
                &native.name,
                command,
                &Projection {
                    revision,
                    value: value.clone(),
                },
            )
            .unwrap();
    }
    assert_eq!(verify(&reopened.lock().unwrap(), &TEST_KEY).unwrap(), 2);
    let duplicate = native.publish(&reopened, &mut |_| Ok(())).unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.revision, first.revision);
    assert_eq!(duplicate.first_sequence, first.first_sequence);
    assert_eq!(duplicate.last_sequence, first.last_sequence);
    assert_eq!(
        reopened
            .load_projection(&native.name)
            .unwrap()
            .unwrap()
            .value,
        second_head
    );
    assert_eq!(counts(&reopened), before);

    // A healthy later head cannot replace the first activation-bound private
    // original. Preserve the actual deletion and zero-repair/read-only oracle.
    let c = reopened.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    let footprint = format!(
        "execution-continuity:footprint:v1:{:x}",
        Sha256::digest(native.command.as_bytes())
    );
    assert_eq!(
        c.execute("DELETE FROM commands WHERE command_id=?1", [footprint])
            .unwrap(),
        1
    );
    drop(c);
    let damaged = counts(&reopened);
    assert!(reopened
        .authenticate_native_transport_evidence(
            &native.name,
            &native.command,
            &Projection {
                revision: first.revision,
                value: native.head.clone()
            }
        )
        .is_err());
    assert!(verify(&reopened.lock().unwrap(), &TEST_KEY).is_err());
    assert_eq!(counts(&reopened), damaged);
    drop(reopened);
    assert!(Store::open(dir.path().join("store.db"), &TEST_KEY).is_err());
}
