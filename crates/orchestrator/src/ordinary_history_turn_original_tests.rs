use super::*;
use crate::ordinary_history::reads::tests::Fixture;

#[test]
fn exact_turn_resolves_protected_original_without_active_or_page_discovery() {
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='ordinary.archive.v1.active.{}.{}'; DELETE FROM ordinary_archive_turns", f.project, id.conversation_id));
    let value = f
        .service
        .ordinary_history_turn_original(
            &f.session,
            &f.blobs,
            f.project,
            id.conversation_id,
            id.turn_id,
            |view| {
                let ExactRequestRead::Present { request, body, .. } = &view.original else {
                    panic!()
                };
                assert_eq!(request.identity, id);
                assert_eq!(body, br#"{"prompt":"exact turn"}"#);
                Ok(request.identity.clone())
            },
        )
        .unwrap();
    assert!(matches!(value, ArchiveRecordRead::Present(value) if value == id));
}
#[test]
fn selector_body_independence_does_not_allow_bodyless_reply_projection() {
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    let ExactRequestRead::Present { turn, .. } = f
        .service
        .ordinary_history_request(&f.session, &f.blobs, f.project, id.request_id)
        .unwrap()
    else {
        panic!()
    };
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", turn.body.hash)),
    )
    .unwrap();
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        assert!(
            matches!(f.service.store.read_archive_turn_identity(&gate, f.project, id.conversation_id, id.turn_id).unwrap(), ArchiveRecordRead::Present(value) if value.identity == id)
        );
    }
    let value: ArchiveRecordRead<()> = f
        .service
        .ordinary_history_turn_original(
            &f.session,
            &f.blobs,
            f.project,
            id.conversation_id,
            id.turn_id,
            |_| panic!("no body"),
        )
        .unwrap();
    assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
}
#[test]
fn exact_scope_mismatch_unknown_turn_and_old_core_never_project() {
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    for (project, conversation, turn) in [
        (Uuid::new_v4(), id.conversation_id, id.turn_id),
        (f.project, Uuid::new_v4(), id.turn_id),
        (f.project, id.conversation_id, Uuid::new_v4()),
    ] {
        let result: Result<ArchiveRecordRead<()>> = f.service.ordinary_history_turn_original(
            &f.session,
            &f.blobs,
            project,
            conversation,
            turn,
            |_| panic!("wrong source"),
        );
        assert!(!matches!(result, Ok(ArchiveRecordRead::Present(_))));
    }
    f.service.begin_execution_lifecycle().unwrap();
    let result: Result<ArchiveRecordRead<()>> = f.service.ordinary_history_turn_original(
        &f.session,
        &f.blobs,
        f.project,
        id.conversation_id,
        id.turn_id,
        |_| panic!("old core"),
    );
    assert!(result.is_err());
}
#[test]
fn original_receipt_loss_cannot_be_replaced_by_an_indexed_turn() {
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    let command = id.request_id.to_string();
    let original = f
        .service
        .store
        .authenticated_command_projection(&id.request_key(), &command)
        .unwrap()
        .unwrap();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='{}'",
        id.request_key()
    ));
    // A mutable head is not the protected original. The authenticated claim
    // leaf and immutable receipt still prove exact historical content.
    let recovered = f
        .service
        .ordinary_history_turn_original(
            &f.session,
            &f.blobs,
            f.project,
            id.conversation_id,
            id.turn_id,
            |view| {
                let ExactRequestRead::Present { request, .. } = &view.original else {
                    panic!("original missing")
                };
                assert_eq!(request.identity, id);
                Ok(request.identity.clone())
            },
        )
        .unwrap();
    assert!(matches!(recovered, ArchiveRecordRead::Present(value) if value == id));
    assert_eq!(
        f.service
            .store
            .authenticated_command_projection(&id.request_key(), &command)
            .unwrap()
            .unwrap()
            .projection,
        original.projection
    );
    // Now remove the actual original only, keeping the indexed turn, protected
    // root, inventory and continuity survivors to prove they cannot substitute.
    f.corrupt(&format!(
        "DELETE FROM commands WHERE projection_key='{}' AND command_id='{}'",
        id.request_key(),
        command
    ));
    assert!(f
        .service
        .store
        .load_command_projection(&id.request_key(), &command)
        .unwrap()
        .is_none());
    let result: Result<ArchiveRecordRead<()>> = f.service.ordinary_history_turn_original(
        &f.session,
        &f.blobs,
        f.project,
        id.conversation_id,
        id.turn_id,
        |_| panic!("missing protected original"),
    );
    assert!(!matches!(result, Ok(ArchiveRecordRead::Present(_))));
}

#[test]
fn source_loss_during_native_projection_discards_result() {
    for header in [true, false] {
        let f = Fixture::new();
        let (id, _) = f.live_conversation();
        let mut called = false;
        let value = f
            .service
            .ordinary_history_turn_original(
                &f.session,
                &f.blobs,
                f.project,
                id.conversation_id,
                id.turn_id,
                |view| {
                    let ExactRequestRead::Present { turn, .. } = &view.original else {
                        panic!()
                    };
                    let body = if header {
                        &view.conversation.record.body
                    } else {
                        &turn.body
                    };
                    // Deliberate disposable corruption; production callback is pure.
                    std::fs::remove_file(
                        f.dir
                            .path()
                            .join("blobs")
                            .join(format!("{}.blob", body.hash)),
                    )
                    .unwrap();
                    called = true;
                    Ok("must not escape")
                },
            )
            .unwrap();
        assert!(called);
        assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
    }
}

#[test]
fn actual_large_sources_refuse_the_repeated_body_before_opening_it() {
    use codeswitch_storage::ordinary_archive::{
        ArchiveRecordChange, IndexedConversationRecord, IndexedTurnRecord,
    };
    let f = Fixture::new();
    let (id, _) = f.live_conversation();
    let header_key = format!(
        "ordinary.archive.v1.conversation.{}.{}",
        f.project, id.conversation_id
    );
    let header = f
        .service
        .store
        .load_projection(&header_key)
        .unwrap()
        .unwrap();
    let turn = f
        .service
        .store
        .load_projection(&id.turn_key())
        .unwrap()
        .unwrap();
    let mut header_record: IndexedConversationRecord =
        serde_json::from_value(header.value).unwrap();
    let mut turn_record: IndexedTurnRecord = serde_json::from_value(turn.value).unwrap();
    // Two real 1 MiB JSON bodies fit the existing publication aggregate bound.
    // Actual SQL copies below spend the rest of the original read's budget.
    let mut raw = vec![b'a'; 1024 * 1024];
    raw[0] = b'"';
    *raw.last_mut().unwrap() = b'"';
    header_record.body = f.blobs.put(&raw).unwrap();
    raw[1] = b'b';
    turn_record.body = f.blobs.put(&raw).unwrap();
    let removed = turn_record.body.clone();
    drop(raw);
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        f.service
            .store
            .publish_archive_update(
                &gate,
                &f.blobs,
                Uuid::new_v4(),
                id.request_id,
                f.project,
                &[
                    ArchiveRecordChange::Conversation {
                        expected_revision: header.revision,
                        record: header_record,
                    },
                    ArchiveRecordChange::Turn {
                        expected_revision: turn.revision,
                        record: turn_record,
                    },
                ],
                &[],
            )
            .unwrap();
    }
    f.service
        .store
        .commit(
            "turn-original.read-budget",
            0,
            "turn-original.read-budget",
            &serde_json::json!({"value":"x".repeat(700_000)}),
            &[],
        )
        .unwrap();
    let mut projected = false;
    let mut sql_reads = 0usize;
    let result = f.service.ordinary_history_turn_original(
        &f.session,
        &f.blobs,
        f.project,
        id.conversation_id,
        id.turn_id,
        |_| {
            projected = true;
            // Two source bodies plus 42 real 700 KB SQL values permit the
            // repeated header, but not the repeated turn's ciphertext. This
            // tests the same 32 MiB ceiling and unchanged five-second fence.
            for _ in 0..42 {
                f.service
                    .store
                    .load_projection("turn-original.read-budget")
                    .unwrap()
                    .unwrap();
                sql_reads += 1;
            }
            // If the final repeated turn read opens the file before budget refusal,
            // it will return typed content-unavailable rather than the required
            // budget error. Never remove a production source from a pure callback.
            std::fs::remove_file(
                f.dir
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", removed.hash)),
            )
            .unwrap();
            Ok(())
        },
    );
    assert!(projected);
    assert_eq!(sql_reads, 42);
    assert!(
        matches!(&result, Err(Error::Persistence(message)) if message == &codeswitch_storage::Error::InvalidInput.to_string()),
        "completed SQL reads={sql_reads}; result={result:?}"
    );
}
