use super::*;
use crate::ordinary_history::reads::tests::Fixture;

#[test]
fn actual_header_and_exact_handoff_are_joined_without_active_or_latest_reads() {
    let f = Fixture::new();
    let (identity, domain) = f.live_conversation();
    let value = f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            identity.conversation_id,
            |header| {
                assert_eq!(header.body, br#"{"title":"exact header"}"#);
                Ok(Some(domain))
            },
            |header, handoff| {
                let handoff = handoff.unwrap();
                assert_eq!(handoff.record.id, domain);
                Ok((header.body.clone(), handoff.body.clone()))
            },
        )
        .unwrap();
    let ArchiveRecordRead::Present((header, handoff)) = value else {
        panic!("exact source unavailable")
    };
    assert_eq!(header, br#"{"title":"exact header"}"#);
    assert_eq!(handoff, br#"{"source":"exact domain"}"#);
}
#[test]
fn missing_handoff_never_projects_a_header_only_substitute() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    let value: ArchiveRecordRead<()> = f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            identity.conversation_id,
            |_| Ok(Some(Uuid::new_v4())),
            |_, _| panic!("missing selected source cannot project"),
        )
        .unwrap();
    assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
}
#[test]
fn legacy_frozen_foreign_scope_and_revoked_core_never_invoke_content_callbacks() {
    let f = Fixture::new();
    for frozen in [false, true] {
        if frozen {
            let gate = f.service.store.dispatch_guard().unwrap();
            f.service
                .store
                .begin_archive_migration(&gate, &"a".repeat(64), 0)
                .unwrap();
        }
        let value: ArchiveRecordRead<()> = f
            .service
            .ordinary_history_checkpoint(
                &f.session,
                &f.blobs,
                f.project,
                Uuid::new_v4(),
                |_| panic!("unactivated source"),
                |_, _| panic!("unactivated source"),
            )
            .unwrap();
        assert!(matches!(
            value,
            ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::ArchiveUnavailable
            }
        ));
    }
    assert!(f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            Uuid::new_v4(),
            Uuid::new_v4(),
            |_| Ok(None),
            |_, _| Ok(())
        )
        .is_err());
    let _current = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .ordinary_history_checkpoint(
            &f.session,
            &f.blobs,
            f.project,
            Uuid::new_v4(),
            |_| Ok(None),
            |_, _| Ok(())
        )
        .is_err());
}
#[test]
fn source_budget_refuses_overflow_without_partial_projection() {
    let mut bytes = MAX_SOURCE_BYTES - 2;
    assert!(charge(&mut bytes, b"x", &serde_json::json!({})).is_err());
    let mut bytes = usize::MAX;
    assert!(charge(&mut bytes, b"x", &serde_json::json!({})).is_err());
}

#[test]
fn source_body_loss_during_projection_discards_the_already_built_result() {
    for remove_header in [false, true] {
        let f = Fixture::new();
        let (identity, domain) = f.live_conversation();
        let mut projected = false;
        let value = f
            .service
            .ordinary_history_checkpoint(
                &f.session,
                &f.blobs,
                f.project,
                identity.conversation_id,
                |_| Ok(Some(domain)),
                |header, handoff| {
                    let body = if remove_header {
                        &header.record.body
                    } else {
                        &handoff.unwrap().record.body
                    };
                    // Deliberate out-of-band corruption of this disposable fixture,
                    // not an operation permitted to production pure callbacks.
                    std::fs::remove_file(
                        f.dir
                            .path()
                            .join("blobs")
                            .join(format!("{}.blob", body.hash)),
                    )
                    .unwrap();
                    projected = true;
                    Ok("must never be exposed")
                },
            )
            .unwrap();
        assert!(projected);
        assert!(matches!(value, ArchiveRecordRead::RecoveryRequired { .. }));
    }
}
