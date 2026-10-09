//! Genuine activated Store and actual evaluation DTO, no provider qualification.
use super::super::store_fixture::Fixture;
use super::*;

#[test]
fn actual_evaluation_inspection_uses_no_legacy_or_pending_lock_and_writes_nothing() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    let original = f.evaluation_ledger();
    let _legacy = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let observed = read(&f.chat.backend, &grant).unwrap();
    assert_eq!(observed.recovery_reason(), READ_ONLY);
    assert!(observed.status.conversation.is_some());
    assert!(!observed.status.runtime_available && !observed.status.signed_in);
    assert_eq!(f.evaluation_ledger(), original);
}
#[test]
fn fully_projected_evaluation_status_is_withheld_if_original_body_disappears() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    let mut projected = false;
    let observed = f
        .chat
        .backend
        .service
        .ordinary_history_evaluation_read(
            &f.chat.backend.session,
            &f.chat.backend.blobs,
            grant.project_id(),
            grant.command_id(),
            |source| {
                let value = project(&grant, source)
                    .map_err(codeswitch_orchestrator::Error::InvalidInput)?;
                assert!(value.status.conversation.is_some());
                projected = true;
                // Deliberately violate the pure callback contract to test final read.
                f.remove_original_body();
                Ok(value)
            },
        )
        .unwrap();
    assert!(projected);
    assert!(matches!(
        observed,
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    let bodyless = read(&f.chat.backend, &grant).unwrap();
    assert_eq!(
        bodyless.conversation_id(),
        Some(f.identity.conversation_id.to_string().as_str())
    );
    assert!(bodyless.status.conversation.is_none());
    let operation = serde_json::to_value(&bodyless.status).unwrap();
    assert_eq!(operation["viewState"]["active"]["state"], "held");
}
#[test]
fn projected_evaluation_status_does_not_survive_source_header_loss() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    let observed = f
        .chat
        .backend
        .service
        .ordinary_history_evaluation_read(
            &f.chat.backend.session,
            &f.chat.backend.blobs,
            grant.project_id(),
            grant.command_id(),
            |source| {
                let key = match &source.original {
                    Ok(ArchiveRecordRead::Present(original)) => original.conversation.record.key(),
                    _ => panic!("fixture original missing"),
                };
                let value = project(&grant, source)
                    .map_err(codeswitch_orchestrator::Error::InvalidInput)?;
                assert!(value.status.conversation.is_some());
                let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
                c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
                    .unwrap();
                c.pragma_update(None, "foreign_keys", false).unwrap();
                assert_eq!(
                    c.execute("DELETE FROM projections WHERE projection_key=?1", [key])
                        .unwrap(),
                    1
                );
                Ok(value)
            },
        )
        .unwrap();
    assert!(matches!(
        observed,
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}
#[test]
fn bodyless_evaluation_retains_selector_but_never_capture_or_new_owner() {
    let f = Fixture::new();
    let (grant, _) = f.historical_evaluation(|_| {});
    f.remove_original_body();
    f.remove_active_and_latest_discovery();
    let ledger = f.evaluation_ledger();
    let _legacy = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let value = read(&f.chat.backend, &grant).unwrap();
    assert_eq!(
        value.conversation_id(),
        Some(f.identity.conversation_id.to_string().as_str())
    );
    assert!(value.status.conversation.is_none());
    assert_eq!(value.recovery_reason(), RECOVERY);
    assert_eq!(f.evaluation_ledger(), ledger);
}
