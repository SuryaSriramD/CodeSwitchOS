//! Real native reservations/registration/archive claims. Shared activation is
//! an explicit test fixture stub, never provider/account/quiescence evidence.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchivePhase, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
    INDEXED_RECORD_FORMAT,
};
use serde_json::json;

struct Fixture {
    dir: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    session: CoreSession,
    project: Uuid,
    blobs: Arc<BlobStore>,
}
impl Fixture {
    fn new() -> Self {
        let source = crate::ordinary_history::reads::tests::Fixture::new();
        source.activate_empty();
        Self {
            dir: source.dir,
            service: Arc::new(source.service),
            session: source.session,
            project: source.project,
            blobs: Arc::new(source.blobs),
        }
    }
    fn prepare(&self) -> NativeOrdinarySend {
        let copy = self
            .service
            .resolve_working_copy(&self.session, self.project, "original")
            .unwrap();
        let native = self
            .service
            .mint_ordinary_history_request(&self.session, self.project, None)
            .unwrap();
        let append = self
            .service
            .prepare_ordinary_history_append(
                &self.session,
                &self.blobs,
                native,
                b"exact native fixture input",
                |_, id| {
                    let header = serde_json::to_vec(
                        &json!({"workingCopy":copy.binding,"workingCopyRoot":copy.root}),
                    )
                    .unwrap();
                    let turn = serde_json::to_vec(
                        &json!({"prompt":"Native send origin test","parallelEnabled":false}),
                    )
                    .unwrap();
                    Ok(OrdinaryHistoryUpdateContent {
                        conversation_body: header.clone(),
                        turn_body: Some(turn.clone()),
                        changes: vec![
                            ArchiveRecordChange::Conversation {
                                expected_revision: 0,
                                record: IndexedConversationRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    body: body_ref(&header),
                                    catalog: CatalogMetadata {
                                        title: "Origin test".into(),
                                        provider: ArchiveProvider::Codex,
                                        updated_at: 1,
                                        phase: Some(ArchivePhase::Queued),
                                        needs_attention: false,
                                    },
                                    first_turn: Some(id.clone()),
                                    last_turn_ordinal: 1,
                                    closed_through_ordinal: 0,
                                    redaction_generation: 1,
                                },
                            },
                            ArchiveRecordChange::Turn {
                                expected_revision: 0,
                                record: IndexedTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    identity: id.clone(),
                                    body: body_ref(&turn),
                                    ordinal: 1,
                                    closed: false,
                                },
                            },
                            ArchiveRecordChange::ActiveTurn {
                                expected_revision: 0,
                                record: ActiveTurnRecord {
                                    format: INDEXED_RECORD_FORMAT,
                                    project_id: id.project_id,
                                    conversation_id: id.conversation_id,
                                    identity: Some(id.clone()),
                                },
                            },
                        ],
                    })
                },
            )
            .unwrap();
        self.service
            .prepare_ordinary_history_send(&self.session, append, &copy.binding, &copy.root)
            .unwrap()
    }
    fn through_run(&self, owner: &mut NativeOrdinarySend) {
        for expected in [
            OrdinarySendDisposition::OriginRetained,
            OrdinarySendDisposition::WriterHeld,
            OrdinarySendDisposition::RunHeld,
        ] {
            assert_eq!(
                self.service
                    .advance_ordinary_history_send(&self.session, owner)
                    .unwrap(),
                expected
            );
        }
    }
    fn corrupt(&self, sql: &str) {
        let c = rusqlite::Connection::open(self.dir.path().join("store.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
}
#[test]
fn exact_native_stages_retain_fresh_before_outer_reply_and_never_publish_twice() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    assert!(owner.writer.is_none() && owner.run.is_none() && owner.fresh.is_none());
    f.through_run(&mut owner);
    assert_eq!(
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::FreshRetained
    );
    assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_some());
    let receipt = owner.publication_receipt().unwrap().clone();
    // Drop the outward observation, retain the original owner, then retry.
    for _ in 0..3 {
        assert_eq!(
            f.service
                .advance_ordinary_history_send(&f.session, &mut owner)
                .unwrap(),
            OrdinarySendDisposition::FreshRetained
        );
        assert_eq!(
            f.service
                .recover_ordinary_history_send_publication(&f.session, &mut owner)
                .unwrap(),
            OrdinarySendDisposition::FreshRetained
        );
        assert_eq!(owner.publication_receipt(), Some(&receipt));
    }
    let events = f
        .service
        .store
        .replay(&format!("{COMMAND}{}", owner.identity().request_id), 0, 5)
        .unwrap();
    assert_eq!(events.len(), 4);
    assert!(events.iter().all(
        |event| f.service.store.event_ownership(event.sequence).unwrap()
            == Some(ownership(f.project))
    ));
    let view = f
        .service
        .ordinary_history_working_view(
            &f.session,
            &f.blobs,
            f.project,
            owner.identity().conversation_id,
        )
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity.as_ref(), Some(owner.identity()));
    assert!(f
        .service
        .reserve_working_copy_writer(&f.session, &owner.original.working_copy, Uuid::new_v4())
        .is_err());
}
#[test]
fn lost_inner_first_publication_reply_cannot_recreate_fresh_from_occupied_receipt() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    owner.disposition = OrdinarySendDisposition::RecoveryRequired;
    f.service
        .retain_send_stage(&f.session, &mut owner, Stage::ArchivePublicationClaimed)
        .unwrap();
    let receipt = {
        let first = f
            .service
            .publish_ordinary_history_append(&f.session, &mut owner.append)
            .unwrap();
        let RequestClaimCommit::Fresh {
            receipt,
            claim: _original_claim,
        } = first
        else {
            panic!()
        };
        // The actual first claim leaves scope with the lost result. Recovery
        // below must not reconstruct that native capability from its receipt.
        receipt
    };
    assert!(owner.fresh.is_none());
    assert_eq!(
        f.service
            .recover_ordinary_history_send_publication(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::HistoricalOnly
    );
    let mut expected = receipt;
    expected.duplicate = true;
    assert_eq!(owner.publication_receipt(), Some(&expected));
    assert!(owner.fresh.is_none() && owner.writer.is_some() && owner.run.is_some());
    assert_eq!(
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::HistoricalOnly
    );
}
#[test]
fn lost_reservation_reply_keeps_durable_original_and_never_reserves_again() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    owner.disposition = OrdinarySendDisposition::RecoveryRequired;
    f.service
        .retain_send_stage(&f.session, &mut owner, Stage::WriterReservationClaimed)
        .unwrap();
    let writer = f
        .service
        .reserve_working_copy_writer(
            &f.session,
            &owner.original.working_copy,
            owner.identity().turn_id,
        )
        .unwrap();
    drop(writer); // A receipt must not reconstruct the lost live writer token.
    assert!(owner.writer.is_none());
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .recover_ordinary_history_send_publication(&f.session, &mut owner)
        .is_err());
    assert_eq!(owner.journal_revision, 2);
    assert!(f
        .service
        .reserve_working_copy_writer(&f.session, &owner.original.working_copy, Uuid::new_v4())
        .is_err());
}
#[test]
fn missing_original_event_or_receipt_fences_the_held_owner_without_release() {
    for remove_event in [false, true] {
        let f = Fixture::new();
        let mut owner = f.prepare();
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap();
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap();
        if remove_event {
            f.corrupt(&format!(
                "DELETE FROM events WHERE project_id='{COMMAND}{}'",
                owner.identity().request_id
            ));
        } else {
            f.corrupt(&format!(
                "DELETE FROM commands WHERE command_id='{}'",
                command(owner.identity().request_id, 1)
            ));
        }
        assert!(f
            .service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .is_err());
        assert!(owner.writer.is_some() && owner.run.is_none() && owner.fresh.is_none());
        assert!(f
            .service
            .reserve_working_copy_writer(&f.session, &owner.original.working_copy, Uuid::new_v4())
            .is_err());
    }
}
#[test]
fn foreign_service_core_or_activation_cannot_advance_an_original_start() {
    for change in 0..3 {
        let f = Fixture::new();
        let mut owner = f.prepare();
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap();
        match change {
            0 => {
                let other = CoordinatorService::new(
                    codeswitch_storage::Store::open(f.dir.path().join("store.db"), &[139; 32])
                        .unwrap(),
                );
                assert!(other
                    .advance_ordinary_history_send(&f.session, &mut owner)
                    .is_err());
            }
            1 => {
                let _new = f.service.begin_execution_lifecycle().unwrap();
                assert!(f
                    .service
                    .advance_ordinary_history_send(&f.session, &mut owner)
                    .is_err());
            }
            _ => {
                f.corrupt("UPDATE storage_format_versions SET version=2 WHERE format='direct_chat_journal'");
                assert!(f
                    .service
                    .advance_ordinary_history_send(&f.session, &mut owner)
                    .is_err());
            }
        }
        assert!(owner.writer.is_none() && owner.run.is_none() && owner.fresh.is_none());
    }
}
#[test]
fn failed_preclaim_publication_cannot_be_retried_as_fresh_and_retains_owners() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    // An out-of-band conflicting head makes baseline validation fail before
    // the original native append intent is consumed.
    f.corrupt(&format!(
        "INSERT INTO projections(projection_key,revision,value_json) VALUES('{}',1,'{{}}')",
        codeswitch_storage::ordinary_archive::conversation_key(
            f.project,
            owner.identity().conversation_id
        )
    ));
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert_eq!(
        owner.disposition(),
        OrdinarySendDisposition::RecoveryRequired
    );
    assert!(owner.append.intent.is_some() && owner.writer.is_some() && owner.run.is_some());
    assert!(f
        .service
        .recover_ordinary_history_send_publication(&f.session, &mut owner)
        .is_err());
    assert!(owner.fresh.is_none());
}

#[test]
fn original_stop_before_first_stage_has_no_effect_and_never_resets() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    let control = owner.cancellation_control();
    let same = owner.cancellation_control();
    assert!(control.is_same_original(&same));
    assert_eq!(control.identity(), owner.identity());
    control.request_stop();
    assert!(same.requested());
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert_eq!(owner.journal_revision, 0);
    assert!(owner.writer.is_none() && owner.run.is_none() && owner.fresh.is_none());
    assert!(f
        .service
        .store
        .authenticated_latest_projection(&key(owner.identity().request_id))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
}
#[test]
fn exact_stop_after_reservation_survives_core_revocation_and_preserves_held_writer() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    for _ in 0..2 {
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap();
    }
    let control = owner.cancellation_control();
    f.service.begin_execution_lifecycle().unwrap();
    control.request_stop();
    assert!(control.requested());
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert_eq!(owner.journal_revision, 2);
    assert!(owner.writer.is_some() && owner.run.is_none() && owner.fresh.is_none());
    // A requested signal is not settlement and never removes the original head.
    assert!(f
        .service
        .store
        .authenticated_latest_projection(&key(owner.identity().request_id))
        .unwrap()
        .is_some());
}
#[test]
fn cancelled_published_owner_keeps_original_fresh_and_allows_history_only_observation() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    let control = owner.cancellation_control();
    control.request_stop();
    assert_eq!(
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::FreshRetained
    );
    assert!(owner.fresh.is_some() && owner.writer.is_some() && owner.run.is_some());
    assert!(control.requested());
}

#[test]
fn original_callback_observation_is_bookkeeping_only_and_survives_requested_stop() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    let receipt = owner.publication_receipt().unwrap().clone();
    let mut observed = f
        .service
        .prepare_ordinary_history_send_observation(
            &f.session,
            &owner,
            owner.run.as_ref().unwrap(),
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    owner.control.request_stop();
    for _ in 0..2 {
        f.service
            .publish_ordinary_history_send_observation(&f.session, &owner, &mut observed)
            .unwrap();
    }
    assert_eq!(owner.publication_receipt(), Some(&receipt));
    assert!(owner.fresh.is_some() && owner.writer.is_some() && owner.run.is_some());
    assert!(owner.control.requested());
}
#[test]
fn detached_actual_handle_cannot_substitute_for_exact_retained_callback_owner() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    let original_run = owner.run.take().unwrap();
    // Even the actual handle with identical IDs fails while it is not the
    // precise live handle retained inside this original Send.
    assert!(f
        .service
        .prepare_ordinary_history_send_observation(
            &f.session,
            &owner,
            &original_run,
            OrdinarySendBookkeeping::None
        )
        .is_err());
    owner.run = Some(original_run);
    assert!(f
        .service
        .prepare_ordinary_history_send_observation(
            &f.session,
            &owner,
            owner.run.as_ref().unwrap(),
            OrdinarySendBookkeeping::None
        )
        .is_ok());
}
#[test]
fn uncertain_native_bookkeeping_never_repeats_on_child_receipt_retry() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    let mut observed = f
        .service
        .prepare_ordinary_history_send_observation(
            &f.session,
            &owner,
            owner.run.as_ref().unwrap(),
            OrdinarySendBookkeeping::Delivery {
                manifest: Uuid::new_v4(),
                acknowledged: true,
            },
        )
        .unwrap();
    assert!(f
        .service
        .publish_ordinary_history_send_observation(&f.session, &owner, &mut observed)
        .is_err());
    let error = f
        .service
        .publish_ordinary_history_send_observation(&f.session, &owner, &mut observed)
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("no native mutation was repeated"));
    assert!(owner.fresh.is_some() && owner.writer.is_some() && owner.run.is_some());
}
#[test]
fn revoked_core_cannot_publish_retained_original_observation() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    f.service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .unwrap();
    let mut observed = f
        .service
        .prepare_ordinary_history_send_observation(
            &f.session,
            &owner,
            owner.run.as_ref().unwrap(),
            OrdinarySendBookkeeping::None,
        )
        .unwrap();
    f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .publish_ordinary_history_send_observation(&f.session, &owner, &mut observed)
        .is_err());
    assert!(owner.fresh.is_some() && owner.writer.is_some());
}

#[path = "ordinary_history_send_blob_intent_tests.rs"]
mod blob_intent_tests;
