//! Original native writer bookkeeping using the existing disposable project
//! fixture. No provider, terminal, file mutation callback or recovery adoption.
use super::*;
use crate::execution::direct_chat::history_ownership::reservation_census::{
    self as census, DirectChatReservationKind as Kind, DirectChatReservationState as State,
};
use codeswitch_storage::DirectChatWriterKeyObservation;

fn captured(f: &Fixture) -> DirectChatWriterKeyObservation {
    let guard = f.service.store.dispatch_guard().unwrap();
    f.service
        .store
        .observe_direct_chat_writer_keys(&guard)
        .unwrap()
}
fn read(f: &Fixture) -> Result<Vec<census::DirectChatReservationObservation>> {
    let guard = f.service.store.dispatch_guard().map_err(persistence)?;
    let evidence = f
        .service
        .store
        .observe_direct_chat_writer_keys(&guard)
        .map_err(persistence)?;
    census::authenticate(
        &evidence,
        &ExecutionAuthority::new(&f.service.store).snapshot()?,
        &f.session,
    )
}
fn corrupt(f: &Fixture, sql: &str) {
    let c = rusqlite::Connection::open(f._dir.path().join("store.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "2a".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute_batch(sql).unwrap();
}
fn writer(f: &Fixture, kind: Kind) -> DirectChatWriter {
    match kind {
        Kind::Agent => f.reserve().unwrap(),
        Kind::HumanWorkspace => f
            .service
            .reserve_human_workspace_writer(&f.session, f.project, f.revision, Uuid::new_v4())
            .unwrap(),
        Kind::NativeFileOperation => {
            let binding = f
                .service
                .resolve_working_copy(&f.session, f.project, "original")
                .unwrap()
                .binding;
            f.service
                .reserve_native_file_writer(&f.session, &binding, Uuid::new_v4())
                .unwrap()
        }
    }
}

#[test]
fn exact_original_result_classifies_each_native_writer_kind_without_a_chat_phase() {
    for kind in [Kind::Agent, Kind::HumanWorkspace, Kind::NativeFileOperation] {
        let f = Fixture::new(false);
        let original = writer(&f, kind);
        let held = read(&f).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].kind, kind);
        assert_eq!(held[0].state, State::Held);
        f.service
            .finish_direct_chat_writer(&f.session, &original, true)
            .unwrap();
        let released = read(&f).unwrap();
        assert_eq!(released[0].run_id, original.run_id);
        assert_eq!(released[0].state, State::Released);
    }
}

#[test]
fn unknown_original_and_restart_remain_fenced_and_old_core_cannot_classify() {
    let f = Fixture::new(false);
    let original = writer(&f, Kind::NativeFileOperation);
    f.service
        .finish_direct_chat_writer(&f.session, &original, false)
        .unwrap();
    assert_eq!(read(&f).unwrap()[0].state, State::RecoveryRequired);
    assert!(f
        .service
        .finish_direct_chat_writer(&f.session, &original, true)
        .is_err());
    let f = Fixture::new(false);
    let _original = writer(&f, Kind::HumanWorkspace);
    let next = f.service.begin_execution_lifecycle().unwrap();
    let evidence = captured(&f);
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(census::authenticate(&evidence, &state, &f.session).is_err());
    assert_eq!(
        census::authenticate(&evidence, &state, &next).unwrap()[0].state,
        State::RecoveryRequired
    );
}

#[test]
fn lost_original_bodies_and_execution_map_do_not_erase_inventory_only_writer() {
    for keep_commit in [false, true] {
        let f = Fixture::new(false);
        let original = writer(&f, Kind::HumanWorkspace);
        let id = original.run_id;
        let mut state = ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap();
        state.direct_chat_runs.clear();
        corrupt(&f,&format!("DELETE FROM events WHERE project_id='application:direct-chat-reservations'; DELETE FROM commands WHERE command_id='direct-chat-writer:{id}:1'; DELETE FROM projections WHERE projection_key='direct.chat.writer.v1.{id}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='direct.chat.writer.v1.{id}';"));
        if keep_commit {
            corrupt(&f,&format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='direct-chat-writer:{id}:1'"));
        } else {
            corrupt(&f,&format!("DELETE FROM data_inventory_commits WHERE command_id='direct-chat-writer:{id}:1'"));
        }
        let reopened = Store::open(f._dir.path().join("store.db"), &[42; 32]).unwrap();
        let guard = reopened.dispatch_guard().unwrap();
        let evidence = reopened.observe_direct_chat_writer_keys(&guard).unwrap();
        assert!(!evidence.entries().is_empty());
        assert!(census::authenticate(&evidence, &state, &f.session).is_err());
    }
}

#[test]
fn forged_current_release_and_later_authentic_revision_cannot_clear_unknown() {
    let f = Fixture::new(false);
    let original = writer(&f, Kind::Agent);
    let mut state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let run = state.direct_chat_runs.get_mut(&original.run_id).unwrap();
    run.finished = true;
    for lease in &mut run.leases {
        lease.state = LeaseState::Released;
    }
    assert!(census::authenticate(&captured(&f), &state, &f.session).is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &original, false)
        .unwrap();
    // An authenticated Store write alone is not a valid native transition.
    let key = key(original.run_id);
    let projection = f.service.store.load_projection(&key).unwrap().unwrap();
    let mut record: Record = serde_json::from_value(projection.value).unwrap();
    record.revision = 3;
    record.run.finished = true;
    record.run.unknown = false;
    for lease in &mut record.run.leases {
        lease.state = LeaseState::Released;
    }
    f.service
        .store
        .commit_with_inventory(
            &key,
            2,
            &format!("direct-chat-writer:{}:3", original.run_id),
            &serde_json::to_value(&record).unwrap(),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .is_err());
    // The existing snapshot already refuses the forged head; the pure census
    // independently refuses it against a previously captured plausible map.
    let mut baseline = ExecutionSnapshot {
        core_generation: f.session.generation(),
        core_instance: Some(f.session.instance()),
        last_writer_generation: original.generation,
        ..Default::default()
    };
    baseline
        .direct_chat_runs
        .insert(original.run_id, record.run);
    assert!(census::authenticate(&captured(&f), &baseline, &f.session).is_err());
}

#[test]
fn retained_optional_registration_loss_is_not_equivalent_to_no_registration() {
    let f = Fixture::new(false);
    let original = writer(&f, Kind::Agent);
    let command = format!("project-run-registration:v1:{}", original.run_id);
    // Deliberate orphan inventory, not a fabricated successful association.
    corrupt(&f,&format!("INSERT INTO data_inventory_records(record_kind,record_id,content_hash,ownership_json,origin_command_id) VALUES('command','{command}','{}','{{\"application\":true,\"projects\":[]}}','{command}')","a".repeat(64)));
    assert!(read(&f).is_err());
}

#[test]
fn original_native_association_is_joined_without_requiring_current_chat_content() {
    let f = Fixture::new(false);
    let original = writer(&f, Kind::Agent);
    f.service
        .register_project_run(
            &f.session,
            &original,
            crate::project_activity::ProjectRunInput {
                conversation_id: Uuid::new_v4().to_string(),
                task_id: None,
                parent_run_id: None,
                provider: crate::Provider::Codex,
                objective: "Exact retained census fixture".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    assert_eq!(read(&f).unwrap()[0].state, State::Held);
    f.service
        .finish_direct_chat_writer(&f.session, &original, true)
        .unwrap();
    assert_eq!(read(&f).unwrap()[0].state, State::Released);
    // Removing the associated event does not turn retained association proof
    // into optional absence, even though the writer's own release still exists.
    corrupt(&f, "DELETE FROM events WHERE kind='projectRunRegistered'");
    assert!(read(&f).is_err());
}

#[test]
fn association_event_only_survivor_is_not_optional_command_absence() {
    let f = Fixture::new(false);
    let original = writer(&f, Kind::Agent);
    f.service
        .register_project_run(
            &f.session,
            &original,
            crate::project_activity::ProjectRunInput {
                conversation_id: Uuid::new_v4().to_string(),
                task_id: None,
                parent_run_id: None,
                provider: crate::Provider::Codex,
                objective: "Event-only census fixture".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &original, true)
        .unwrap();
    let command = format!("project-run-registration:v1:{}", original.run_id);
    corrupt(&f,&format!("DELETE FROM commands WHERE command_id='{command}'; DELETE FROM data_inventory_commits WHERE command_id='{command}'; DELETE FROM data_inventory_records WHERE origin_command_id='{command}';"));
    let capture = captured(&f);
    assert!(capture.entries()[0].registration_command_absent());
    assert!(!capture.association_events().is_empty());
    assert!(census::authenticate(
        &capture,
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        &f.session
    )
    .is_err());
}
