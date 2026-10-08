use super::activation_tests::{activate, capture, request};
use super::*;
struct Live {
    f: Fixture,
    blobs: BlobStore,
    identity: RequestIdentity,
}
impl Live {
    fn new() -> Self {
        let f = Fixture::new(0, false);
        f.finish();
        let session = activate(&f);
        let gate = f.store.dispatch_guard().unwrap();
        let (blobs, intent, spec, record, changes) = request(&f, &session, &gate);
        assert!(matches!(
            f.store
                .publish_prepared_archive_request(
                    &gate,
                    &blobs,
                    intent,
                    &spec,
                    &record,
                    &changes,
                    &[]
                )
                .unwrap(),
            RequestClaimCommit::Fresh { .. }
        ));
        drop(gate);
        Self {
            f,
            blobs,
            identity: record.identity,
        }
    }
    fn active(&self, gate: &DispatchGuard<'_>) -> ArchiveActiveTurnView {
        let ArchiveRecordRead::Present(value) = self
            .f
            .store
            .read_archive_active_turn(
                gate,
                self.identity.project_id,
                self.identity.conversation_id,
            )
            .unwrap()
        else {
            panic!("missing authenticated active")
        };
        value
    }
}
#[test]
fn native_settlement_clears_exact_pointer_without_turn_body_or_phase_authority() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&live.f, &gate);
    let intent = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    let ArchiveRecordRead::Present(latest) = live
        .f
        .store
        .read_archive_latest_turn(
            &gate,
            &live.blobs,
            live.identity.project_id,
            live.identity.conversation_id,
        )
        .unwrap()
    else {
        panic!("missing latest")
    };
    let turn = latest.turn.unwrap();
    assert!(!turn.record.closed); // Native proof, not a terminal transcript phase.
    fs::remove_file(
        live.f
            .dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", turn.record.body.hash)),
    )
    .unwrap();
    let receipt = live
        .f
        .store
        .publish_archive_writer_settlement(
            &gate,
            &intent,
            &writers,
            &activity,
            |identity, active, _, _| {
                assert_eq!(identity, &live.identity);
                assert_eq!(active.record.identity.as_ref(), Some(identity));
                Ok(())
            },
        )
        .unwrap();
    assert!(!receipt.receipt.duplicate);
    let current = live.active(&gate);
    assert!(current.record.identity.is_none());
    assert_eq!(current.revision, intent.active().revision + 1);
    assert_eq!(
        live.f
            .store
            .read_archive_writer_settlement(&gate, intent.publication_id())
            .unwrap()
            .unwrap()
            .receipt
            .revision,
        receipt.receipt.revision
    );
}
#[test]
fn ordinary_update_cannot_replace_native_settlement_for_activated_pointer() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let active = live.active(&gate);
    let publication = Uuid::new_v4();
    let changes = [ArchiveRecordChange::ActiveTurn {
        expected_revision: active.revision,
        record: ActiveTurnRecord {
            identity: None,
            ..active.record
        },
    }];
    assert!(matches!(
        live.f.store.publish_archive_update(
            &gate,
            &live.blobs,
            publication,
            live.identity.request_id,
            live.identity.project_id,
            &changes,
            &[]
        ),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    assert_eq!(
        live.active(&gate).record.identity.as_ref(),
        Some(&live.identity)
    );
}
#[test]
fn native_refusal_or_wrong_original_never_publishes_a_settlement() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&live.f, &gate);
    let mut wrong = live.identity.clone();
    wrong.request_id = Uuid::new_v4();
    assert!(live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &wrong, &writers, &activity)
        .is_err());
    let intent = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    assert!(live
        .f
        .store
        .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| Err(
            Error::InvalidInput
        ))
        .is_err());
    assert!(live
        .f
        .store
        .read_archive_writer_settlement(&gate, intent.publication_id())
        .unwrap()
        .is_none());
    assert_eq!(live.active(&gate).revision, intent.active().revision);
}
#[test]
fn settlement_faults_are_atomic_and_lost_ack_recovers_only_original() {
    use observation::CommitBoundary::*;
    for boundary in [
        TransactionOpened,
        EventStaged,
        EventsStaged,
        ProjectionStaged,
        BeforeCommit,
        Committed,
    ] {
        let live = Live::new();
        let gate = live.f.store.dispatch_guard().unwrap();
        let (writers, activity) = capture(&live.f, &gate);
        let intent = live
            .f
            .store
            .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
            .unwrap();
        assert!(live
            .f
            .store
            .publish_archive_writer_settlement_observed(
                &gate,
                &intent,
                &writers,
                &activity,
                |_, _, _, _| Ok(()),
                |seen| if seen == boundary {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        assert_eq!(
            live.active(&gate).record.identity.is_none(),
            boundary == Committed
        );
        let result = live
            .f
            .store
            .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| {
                assert_ne!(boundary, Committed);
                Ok(())
            })
            .unwrap();
        assert_eq!(result.receipt.duplicate, boundary == Committed);
        assert!(live.active(&gate).record.identity.is_none());
    }
}
#[test]
fn original_settlement_retry_never_reapplies_to_a_newer_active_revision() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&live.f, &gate);
    let intent = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    live.f
        .store
        .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| Ok(()))
        .unwrap();
    // Finish only the original content, retaining the authenticated empty
    // active pointer produced above. Ordinary updates must never rearm it.
    let ArchiveRecordRead::Present(mut header) = live
        .f
        .store
        .read_archive_conversation(
            &gate,
            &live.blobs,
            live.identity.project_id,
            live.identity.conversation_id,
        )
        .unwrap()
    else {
        panic!("missing original header")
    };
    let ArchiveRecordRead::Present(latest) = live
        .f
        .store
        .read_archive_latest_turn(
            &gate,
            &live.blobs,
            live.identity.project_id,
            live.identity.conversation_id,
        )
        .unwrap()
    else {
        panic!("missing original latest turn")
    };
    let mut closed = latest.turn.unwrap();
    closed.record.closed = true;
    header.record.closed_through_ordinal = 1;
    live.f
        .store
        .publish_archive_update(
            &gate,
            &live.blobs,
            Uuid::new_v4(),
            live.identity.request_id,
            live.identity.project_id,
            &[
                ArchiveRecordChange::Conversation {
                    expected_revision: header.revision,
                    record: header.record.clone(),
                },
                ArchiveRecordChange::Turn {
                    expected_revision: closed.revision,
                    record: closed.record,
                },
            ],
            &[],
        )
        .unwrap();
    let native = live
        .f
        .store
        .open_archive_native_session(&gate, || Ok(()))
        .unwrap();
    let next_turn = Uuid::new_v4();
    let next_intent = live
        .f
        .store
        .mint_native_archive_request(
            &gate,
            &native,
            live.identity.project_id,
            live.identity.conversation_id,
            next_turn,
        )
        .unwrap();
    let next_identity = RequestIdentity {
        request_id: next_intent.request_id(),
        turn_id: next_turn,
        descriptor_digest: "d".repeat(64),
        ..live.identity.clone()
    };
    let spec = RequestClaimSpec {
        epoch: native.epoch(),
        expected_root_revision: request_claims::historical_root_state(
            &live.f.store.lock().unwrap(),
            &APP_KEY,
        )
        .unwrap()
        .unwrap()
        .1,
        request_id: next_identity.request_id,
        project_id: next_identity.project_id,
        conversation_id: next_identity.conversation_id,
        turn_id: next_identity.turn_id,
        descriptor_digest: next_identity.descriptor_digest.clone(),
        lifecycle_guard: ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", next_identity.project_id),
            expected_revision: 0,
        },
    };
    header.record.last_turn_ordinal = 2;
    let current = live.active(&gate);
    let next_request = ProtectedRequestRecord {
        format: FORMAT,
        identity: next_identity.clone(),
        provenance: RequestProvenance::Live,
        publication_digest: None,
    };
    let changes = [
        ArchiveRecordChange::Conversation {
            expected_revision: header.revision + 1,
            record: header.record,
        },
        ArchiveRecordChange::Turn {
            expected_revision: 0,
            record: IndexedTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                identity: next_identity.clone(),
                body: live
                    .blobs
                    .put(br#"{"prompt":"second native original"}"#)
                    .unwrap(),
                ordinal: 2,
                closed: false,
            },
        },
        ArchiveRecordChange::ActiveTurn {
            expected_revision: current.revision,
            record: ActiveTurnRecord {
                identity: Some(next_identity.clone()),
                ..current.record
            },
        },
    ];
    assert!(matches!(
        live.f
            .store
            .publish_prepared_archive_request(
                &gate,
                &live.blobs,
                next_intent,
                &spec,
                &next_request,
                &changes,
                &[],
            )
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    let newer = live.active(&gate);
    assert_eq!(newer.record.identity.as_ref(), Some(&next_identity));
    assert_ne!(next_identity.request_id, live.identity.request_id);
    assert_ne!(next_identity.turn_id, live.identity.turn_id);
    let result = live
        .f
        .store
        .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| {
            panic!("historical retry reran native classifier")
        })
        .unwrap();
    assert!(result.receipt.duplicate);
    assert_eq!(live.active(&gate).revision, newer.revision);
    assert_eq!(live.active(&gate).record, newer.record);
}
#[test]
fn stale_parallel_intent_cannot_clear_after_another_original_settlement() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&live.f, &gate);
    let first = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    let second = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    live.f
        .store
        .publish_archive_writer_settlement(&gate, &first, &writers, &activity, |_, _, _, _| Ok(()))
        .unwrap();
    assert!(live
        .f
        .store
        .publish_archive_writer_settlement(
            &gate,
            &second,
            &writers,
            &activity,
            |_, _, _, _| panic!("stale intent reached classifier")
        )
        .is_err());
    assert!(live
        .f
        .store
        .read_archive_writer_settlement(&gate, second.publication_id())
        .unwrap()
        .is_none());
}
#[test]
fn native_capture_drift_and_project_deletion_refuse_before_classifier() {
    for deleting in [false, true] {
        let live = Live::new();
        let gate = live.f.store.dispatch_guard().unwrap();
        let (writers, activity) = capture(&live.f, &gate);
        let intent = live
            .f
            .store
            .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
            .unwrap();
        if deleting {
            let project = live.identity.project_id;
            live.f.store.commit_with_inventory_with_dispatch(&gate,&format!("project.lifecycle.v1.{project}"),0,"settlement-delete",&json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
        } else {
            live.f
                .store
                .commit_with_updates_with_dispatch(
                    &gate,
                    "execution.authority.v1",
                    0,
                    "settlement-native-drift",
                    &json!({"changed":true}),
                    &[],
                    &[],
                    &[],
                )
                .unwrap();
        }
        assert!(live
            .f
            .store
            .publish_archive_writer_settlement(
                &gate,
                &intent,
                &writers,
                &activity,
                |_, _, _, _| panic!("changed native scope reached classifier")
            )
            .is_err());
        assert!(live
            .f
            .store
            .read_archive_writer_settlement(&gate, intent.publication_id())
            .unwrap()
            .is_none());
    }
}
#[test]
fn reopen_can_read_original_settlement_but_cannot_revive_intent() {
    let live = Live::new();
    let (intent, writers, activity) = {
        let gate = live.f.store.dispatch_guard().unwrap();
        let (writers, activity) = capture(&live.f, &gate);
        let intent = live
            .f
            .store
            .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
            .unwrap();
        live.f
            .store
            .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| {
                Ok(())
            })
            .unwrap();
        (intent, writers, activity)
    };
    let path = live.f.dir.path().join("blockers.db");
    drop(live.f.store);
    let store = Store::open(path, &APP_KEY).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(
        store
            .read_archive_writer_settlement(&gate, intent.publication_id())
            .unwrap()
            .unwrap()
            .receipt
            .duplicate
    );
    assert!(store
        .publish_archive_writer_settlement(
            &gate,
            &intent,
            &writers,
            &activity,
            |_, _, _, _| panic!("old process intent reached classifier")
        )
        .is_err());
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [format!(
            "ordinary.archive.v1.publication.{}",
            intent.publication_id()
        )],
    )
    .unwrap();
    drop(c);
    assert!(store
        .read_archive_writer_settlement(&gate, intent.publication_id())
        .is_err());
}

#[test]
fn ordinary_content_update_cannot_revive_settled_original_active_owner() {
    let live = Live::new();
    let gate = live.f.store.dispatch_guard().unwrap();
    let (writers, activity) = capture(&live.f, &gate);
    let intent = live
        .f
        .store
        .prepare_archive_writer_settlement(&gate, &live.identity, &writers, &activity)
        .unwrap();
    live.f
        .store
        .publish_archive_writer_settlement(&gate, &intent, &writers, &activity, |_, _, _, _| Ok(()))
        .unwrap();
    let active = live.active(&gate);
    assert!(active.record.identity.is_none());
    let ArchiveRecordRead::Present(latest) = live
        .f
        .store
        .read_archive_latest_turn(
            &gate,
            &live.blobs,
            live.identity.project_id,
            live.identity.conversation_id,
        )
        .unwrap()
    else {
        panic!("latest missing")
    };
    let turn = latest.turn.unwrap();
    let changes = [
        ArchiveRecordChange::Turn {
            expected_revision: turn.revision,
            record: turn.record,
        },
        ArchiveRecordChange::ActiveTurn {
            expected_revision: active.revision,
            record: ActiveTurnRecord {
                identity: Some(live.identity.clone()),
                ..active.record
            },
        },
    ];
    let publication = Uuid::new_v4();
    assert!(matches!(
        live.f.store.publish_archive_update(
            &gate,
            &live.blobs,
            publication,
            live.identity.request_id,
            live.identity.project_id,
            &changes,
            &[]
        ),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    let after = live.active(&gate);
    assert!(after.record.identity.is_none());
    assert_eq!(after.revision, active.revision);
    assert!(live
        .f
        .store
        .load_projection(&format!("ordinary.archive.v1.publication.{publication}"))
        .unwrap()
        .is_none());
}
