//! Real retained Send joins the same direct publisher, never a replacement.
use super::*;
use crate::ordinary_history::append::blob_intent::{fail, Point};
fn references(f: &Fixture, owner: &NativeOrdinarySend, expected_references: usize) {
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    for body in [&owner.original.header_body, &owner.original.turn_body] {
        let retained = inventory
            .resources
            .iter()
            .find(|v| v.resource.identity == body.hash)
            .unwrap();
        assert_eq!(retained.reference_count, expected_references);
        assert_eq!(retained.referenced_by_projects, vec![f.project.to_string()]);
        assert!(!retained.physical_state_verified && !inventory.confirmation_available);
    }
}
fn command_count(f: &Fixture) -> u64 {
    let c = rusqlite::Connection::open(f.dir.path().join("store.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn lost_expected_intent_reply_keeps_actual_send_writer_run_and_recovery_only() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    fail(Point::IntentRetained);
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_none());
    assert_eq!(owner.disposition, OrdinarySendDisposition::RecoveryRequired);
    assert!(f.blobs.get(&owner.original.header_body).is_err());
    assert!(f.blobs.get(&owner.original.turn_body).is_err());
    references(&f, &owner, 3);
    let before = command_count(&f);
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert!(f
        .service
        .recover_ordinary_history_send_publication(&f.session, &mut owner)
        .is_err());
    assert_eq!(command_count(&f), before);
    assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_none());
}
#[test]
fn lost_final_inner_ack_recovers_history_without_recreating_fresh_or_blob_put() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    fail(Point::ClaimCommitted);
    assert!(f
        .service
        .advance_ordinary_history_send(&f.session, &mut owner)
        .is_err());
    assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_none());
    references(&f, &owner, 6);
    for body in [&owner.original.header_body, &owner.original.turn_body] {
        std::fs::remove_file(
            f.dir
                .path()
                .join("blobs")
                .join(format!("{}.blob", body.hash)),
        )
        .unwrap();
    }
    let before = command_count(&f);
    for _ in 0..2 {
        assert_eq!(
            f.service
                .recover_ordinary_history_send_publication(&f.session, &mut owner)
                .unwrap(),
            OrdinarySendDisposition::HistoricalOnly
        );
        assert!(owner.publication_receipt().unwrap().duplicate);
        assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_none());
    }
    assert_eq!(command_count(&f), before);
    assert!(f.blobs.get(&owner.original.header_body).is_err());
}
#[test]
fn send_success_owns_expected_refs_and_exact_retry_does_not_publish_a_second_intent() {
    let f = Fixture::new();
    let mut owner = f.prepare();
    f.through_run(&mut owner);
    assert_eq!(
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::FreshRetained
    );
    references(&f, &owner, 6);
    assert!(owner.writer.is_some() && owner.run.is_some() && owner.fresh.is_some());
    let before = command_count(&f);
    assert_eq!(
        f.service
            .advance_ordinary_history_send(&f.session, &mut owner)
            .unwrap(),
        OrdinarySendDisposition::FreshRetained
    );
    assert_eq!(command_count(&f), before);
}
