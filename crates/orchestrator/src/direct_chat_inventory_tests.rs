use super::*;
use codeswitch_storage::InventoryOwnership;

#[test]
fn fresh_writer_inventory_authenticates_project_record_and_original_event() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    let store = &f.service.store;
    let command = format!("direct-chat-writer:{}:1", writer.run_id);
    let proof = store
        .authenticated_command_projection(&key(writer.run_id), &command)
        .unwrap()
        .unwrap();
    assert_eq!(
        proof.ownership,
        InventoryOwnership::project(f.project.to_string())
    );
    let events = store.replay(RESERVATIONS, 0, MAX_RUNS + 1).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        store.event_ownership(events[0].sequence).unwrap(),
        Some(proof.ownership.clone())
    );
    assert_eq!(
        store
            .projection_revision_with_ownership(&key(writer.run_id))
            .unwrap(),
        Some((1, proof.ownership))
    );
    let aggregate = store
        .projection_revision_with_ownership(KEY)
        .unwrap()
        .unwrap()
        .1;
    assert!(aggregate.application);
    assert!(aggregate.projects.is_empty());
    let original = store
        .load_command_evidence(&key(writer.run_id), &command)
        .unwrap()
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert_eq!(
        original,
        store
            .load_command_evidence(&key(writer.run_id), &command)
            .unwrap()
            .unwrap()
    );
    let head = store
        .authenticated_latest_projection(&key(writer.run_id))
        .unwrap()
        .unwrap();
    let record: Record = serde_json::from_value(head.projection).unwrap();
    assert!(record.run.finished);
    assert!(!record.run.unknown);
    assert!(record
        .run
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Released));
}

#[test]
fn inventoried_uncertain_writer_remains_held() {
    let f = Fixture::new(false);
    let writer = f.reserve().unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, false)
        .unwrap();
    let proof = f
        .service
        .store
        .authenticated_latest_projection(&key(writer.run_id))
        .unwrap()
        .unwrap();
    let record: Record = serde_json::from_value(proof.projection).unwrap();
    assert!(!record.run.finished);
    assert!(record.run.unknown);
    assert!(record
        .run
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::ReconciliationRequired));
    assert!(f.reserve().is_err());
}

#[test]
fn fresh_finish_preserves_legacy_receipt_without_authenticating_legacy_origin() {
    let f = Fixture::new(false);
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    let mut state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let previous = state.revision;
    let run_id = Uuid::new_v4();
    let generation = state.last_writer_generation + 1;
    let scope = PhysicalScope::observe(&f.root).unwrap();
    let run: DirectChatExecutionRun = serde_json::from_value(serde_json::json!({
        "id":run_id,"projectId":f.project,"finished":false,"unknown":false,
        "leases":[{"generation":generation,"admittedCoreGeneration":f.session.generation(),
            "scope":scope,"state":"held"}]
    }))
    .unwrap();
    state.revision += 1;
    state.last_writer_generation = generation;
    state.direct_chat_runs.insert(run_id, run.clone());
    let record = Record {
        revision: 1,
        run: run.clone(),
    };
    let command = format!("direct-chat-writer:{run_id}:1");
    let gate = f.service.store.dispatch_guard().unwrap();
    f.service
        .store
        .commit_with_updates_with_dispatch(
            &gate,
            &key(run_id),
            0,
            &command,
            &serde_json::to_value(&record).unwrap(),
            &[NewEvent::new(
                RESERVATIONS,
                "directChatWriterReserved",
                serde_json::to_value(run).unwrap(),
            )],
            &[ProjectionUpdate {
                key: KEY.into(),
                expected_revision: previous,
                value: serde_json::to_value(StoredExecution {
                    snapshot: state,
                    digest: digest(&(
                        "directChatWriter",
                        f.session.instance(),
                        f.session.generation(),
                        &record,
                    ))
                    .unwrap(),
                })
                .unwrap(),
            }],
            &[],
        )
        .unwrap();
    drop(gate);
    let original = f
        .service
        .store
        .load_command_evidence(&key(run_id), &command)
        .unwrap()
        .unwrap();
    let writer = DirectChatWriter {
        run_id,
        // Native reservation returns the observed canonical root. On macOS
        // tempfile's /var path is an alias of the stored /private/var scope.
        root_path: scope.canonical_path.clone(),
        generation,
        working_copy: binding,
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        scopes: vec![scope],
    };
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
    assert_eq!(
        original,
        f.service
            .store
            .load_command_evidence(&key(run_id), &command)
            .unwrap()
            .unwrap()
    );
    assert!(f
        .service
        .store
        .authenticated_command_projection(&key(run_id), &command)
        .is_err());
    assert!(f
        .service
        .store
        .event_ownership(original.events[0].sequence)
        .is_err());
    assert!(f
        .service
        .store
        .authenticated_latest_projection(&key(run_id))
        .unwrap()
        .is_some());
}
