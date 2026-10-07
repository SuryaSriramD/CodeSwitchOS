use super::tests::{fixture, name, PROJECT};
use super::*;
use serde_json::json;
const STREAM: &str = "application:direct-chat-reservations";
const ACTIVITY: &str = "project.activity.commit-head.v1";
fn native_save(store: &Store, run: Uuid, revision: u64) {
    let events = if revision == 1 {
        vec![NewEvent::new(
            STREAM,
            "directChatWriterReserved",
            json!({"id":run,"projectId":PROJECT}),
        )]
    } else {
        vec![]
    };
    store
        .commit_with_inventory(
            &name(run.as_u128()),
            revision - 1,
            &format!("direct-chat-writer:{run}:{revision}"),
            &json!({"run":run,"revision":revision,"finished":revision>1}),
            &events,
            &[],
            &[],
            &CommitInventory::project(PROJECT, events.len()),
        )
        .unwrap();
}
fn registration(store: &Store, run: Uuid) {
    let app = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let events = [
        NewEvent::new(
            format!("project-activity:{PROJECT}"),
            "projectActivity",
            json!({"runId":run}),
        ),
        NewEvent::new(
            format!("project-run-registration:{run}"),
            "projectRunRegistered",
            json!({"runId":run,"projectId":PROJECT}),
        ),
    ];
    store
        .commit_with_inventory(
            ACTIVITY,
            0,
            &format!("project-run-registration:v1:{run}"),
            &json!({"eventCount":2}),
            &events,
            &[],
            &[],
            &CommitInventory {
                primary: app.clone(),
                command: app,
                companions: BTreeMap::new(),
                events: vec![InventoryAttribution::project(PROJECT); 2],
            },
        )
        .unwrap();
}
#[test]
fn same_snapshot_contains_exact_original_latest_registration_and_event_ownership() {
    let (_dir, store) = fixture();
    let run = Uuid::from_u128(1);
    native_save(&store, run, 1);
    registration(&store, run);
    native_save(&store, run, 2);
    store
        .commit(
            "execution.authority.v1",
            0,
            "raw-execution",
            &json!({"runIds":[run]}),
            &[],
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert_eq!(observation.entries().len(), 1);
    let entry = &observation.entries()[0];
    assert!(entry.retained_family_complete());
    assert_eq!(entry.key(), name(1));
    let NativeCommandEvidence::Authenticated(original) = entry.original() else {
        panic!("original")
    };
    assert_eq!(original.command_id(), format!("direct-chat-writer:{run}:1"));
    assert_eq!(original.proof().result.revision, 1);
    assert_eq!(
        original.projection_ownership(),
        &InventoryOwnership::project(PROJECT)
    );
    assert_eq!(original.events().len(), 1);
    assert_eq!(
        original.events()[0].ownership(),
        Some(&InventoryOwnership::project(PROJECT))
    );
    let NativeLatestEvidence::Authenticated(latest) = entry.latest() else {
        panic!("latest")
    };
    assert_eq!(latest.result.revision, 2);
    let NativeCommandEvidence::Authenticated(reg) = entry.registration() else {
        panic!("registration")
    };
    assert!(reg.proof().ownership.application);
    assert_eq!(reg.events().len(), 2);
    assert!(reg
        .events()
        .iter()
        .all(|event| event.ownership() == Some(&InventoryOwnership::project(PROJECT))));
    assert_eq!(observation.reservation_events().len(), 1);
    assert_eq!(
        observation.reservation_events()[0].event(),
        original.events()[0].event()
    );
    assert_eq!(
        observation.execution_projection().unwrap().value,
        json!({"runIds":[run]})
    );
    store
        .validate_direct_chat_writer_keys(&gate, &observation)
        .unwrap();
}
#[test]
fn unproven_original_and_event_only_owner_remain_visible() {
    let (_dir, store) = fixture();
    let run = Uuid::from_u128(1);
    store
        .commit(
            &name(1),
            0,
            &format!("direct-chat-writer:{run}:1"),
            &json!({"run":run}),
            &[NewEvent::new(
                STREAM,
                "directChatWriterReserved",
                json!({"id":run}),
            )],
        )
        .unwrap();
    store
        .commit(
            "other-owner",
            0,
            "orphan-event",
            &json!({}),
            &[NewEvent::new(
                STREAM,
                "directChatWriterReserved",
                json!({"id":Uuid::from_u128(2)}),
            )],
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert_eq!(observation.keys(), [name(1)]);
    assert!(matches!(
        observation.entries()[0].original(),
        NativeCommandEvidence::Unproven
    ));
    assert!(matches!(
        observation.entries()[0].registration(),
        NativeCommandEvidence::Unproven
    ));
    assert_eq!(observation.reservation_events().len(), 2);
    assert!(observation
        .reservation_events()
        .iter()
        .all(|event| event.ownership().is_none()));
}
#[test]
fn recheck_rejects_registration_event_execution_and_reservation_set_mutation() {
    for mode in 0..5 {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(1);
        native_save(&store, run, 1);
        registration(&store, run);
        store
            .commit(
                "execution.authority.v1",
                0,
                "raw-execution",
                &json!({"runIds":[run]}),
                &[],
            )
            .unwrap();
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        drop(gate);
        if mode == 4 {
            store
                .commit(
                    "new-event-only",
                    0,
                    "new-event",
                    &json!({}),
                    &[NewEvent::new(
                        STREAM,
                        "directChatWriterReserved",
                        json!({"id":Uuid::from_u128(2)}),
                    )],
                )
                .unwrap();
        } else {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            match mode {
                0 => {
                    c.execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [format!("project-run-registration:v1:{run}")],
                    )
                    .unwrap();
                }
                1 => {
                    c.execute(
                        "UPDATE events SET payload_json='{}' WHERE kind='projectRunRegistered'",
                        [],
                    )
                    .unwrap();
                }
                2 => {
                    c.execute("UPDATE projections SET value_json='{}' WHERE projection_key='execution.authority.v1'",[]).unwrap();
                }
                _ => {
                    c.execute("DELETE FROM events WHERE project_id=?1", [STREAM])
                        .unwrap();
                }
            }
        }
        let gate = store.dispatch_guard().unwrap();
        assert!(
            store
                .validate_direct_chat_writer_keys(&gate, &observation)
                .is_err(),
            "mode{mode}"
        );
    }
}
#[test]
fn captured_original_cannot_use_mutated_or_missing_reservation_as_owned() {
    for missing in [false, true] {
        let (_dir, store) = fixture();
        let run = Uuid::from_u128(1);
        native_save(&store, run, 1);
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if missing {
                c.execute("DELETE FROM events WHERE project_id=?1", [STREAM])
                    .unwrap();
            } else {
                c.execute(
                    "UPDATE events SET payload_json='{}' WHERE project_id=?1",
                    [STREAM],
                )
                .unwrap();
            }
        }
        let gate = store.dispatch_guard().unwrap();
        let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
        match observation.entries()[0].original() {
            NativeCommandEvidence::Unproven => assert!(missing),
            NativeCommandEvidence::Authenticated(value) => {
                assert!(!missing);
                assert!(value.events()[0].ownership().is_none());
            }
        }
    }
}
#[test]
fn complete_reservation_stream_exceeds_normal_page_size_and_refuses_overflow() {
    let (_dir, store) = fixture();
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 1..=1001 {
            tx.execute("INSERT INTO events(sequence,event_id,project_id,kind,payload_json,recorded_at,schema_version) VALUES(?1,?2,?3,'directChatWriterReserved','{}','time',1)",params![n,format!("event-{n}"),STREAM]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    assert_eq!(observation.reservation_events().len(), 1001);
    drop(gate);
    {
        let mut c = store.lock().unwrap();
        let tx = c.transaction().unwrap();
        for n in 1002..=MAX_WRITERS + 1 {
            tx.execute("INSERT INTO events(sequence,event_id,project_id,kind,payload_json,recorded_at,schema_version) VALUES(?1,?2,?3,'directChatWriterReserved','{}','time',1)",params![n,format!("event-{n}"),STREAM]).unwrap();
        }
        tx.commit().unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.observe_direct_chat_writer_keys(&gate),
        Err(Error::InvalidInput)
    ));
}
#[test]
fn captured_proof_values_are_sealed_not_only_their_locators() {
    let (_dir, store) = fixture();
    native_save(&store, Uuid::from_u128(1), 1);
    let gate = store.dispatch_guard().unwrap();
    let mut observation = store.observe_direct_chat_writer_keys(&gate).unwrap();
    observation.entries.clear();
    assert!(store
        .validate_direct_chat_writer_keys(&gate, &observation)
        .is_err());
}
