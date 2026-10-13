use super::super::evaluation_stop::before_history;
use super::*;
#[test]
fn evaluation_original_signal_precedes_failed_history_core_and_source_loading() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    f.remove_original_body();
    f.chat.backend.service.begin_execution_lifecycle().unwrap();
    let _inner = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let result = before_history(
        &f.chat.lifecycle.archive_controls,
        id.project_id,
        id.turn_id,
        id.request_id,
        || panic!("original Stop must precede source/Core/startup"),
    )
    .unwrap();
    let wire = serde_json::to_value(result).unwrap();
    assert_eq!(wire["viewState"]["originalControl"]["stopRequested"], true);
    assert_eq!(wire["viewState"]["active"]["state"], "held");
    drop(_pending);
    assert!(f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap()
        .requested());
}
#[test]
fn evaluation_selectors_must_match_all_retained_original_fields() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    for field in 0..3 {
        let mut ids = [id.project_id, id.turn_id, id.request_id];
        ids[field] = Uuid::new_v4();
        assert!(before_history(
            &f.chat.lifecycle.archive_controls,
            ids[0],
            ids[1],
            ids[2],
            || Err("history unavailable".into())
        )
        .is_err());
    }
    assert!(!f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap()
        .requested());
}
#[test]
fn restarted_negative_registry_cannot_reconstruct_control_from_grant_ids() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    assert!(before_history(
        &ArchiveControls::default(),
        id.project_id,
        id.turn_id,
        id.request_id,
        || Err("no live original".into())
    )
    .is_err());
    assert!(!f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap()
        .requested());
}
