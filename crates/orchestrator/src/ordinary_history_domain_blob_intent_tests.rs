//! Existing native SourceSettlement and full-opaque-key proposal producers.
use super::super::blob_intent::{fail, Point};
use super::*;
use codeswitch_storage::ordinary_archive::ArchiveDomainAccountingBlocker;
fn raw(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(f.directory.path().join("store.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
        .unwrap();
    c
}
fn count(f: &Fixture) -> u64 {
    raw(f)
        .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn key(p: &PreparedOrdinaryHistoryDomainUpdate) -> String {
    format!(
        "ordinary.archive.v1.mutation-blob-intent.{}.{}",
        p.source.original.identity.project_id, p.publication
    )
}
fn command(p: &PreparedOrdinaryHistoryDomainUpdate) -> String {
    format!(
        "ordinary-archive-mutation-blob-intent:v1:{}:{}",
        p.source.original.identity.project_id, p.publication
    )
}
fn census(f: &Fixture) -> Vec<ArchiveDomainAccountingBlocker> {
    let gate = f.service.store.dispatch_guard().unwrap();
    f.service
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .unwrap()
        .blockers()
        .to_vec()
}
fn pending(p: &PreparedOrdinaryHistoryDomainUpdate) -> ArchiveDomainAccountingBlocker {
    ArchiveDomainAccountingBlocker::UnpublishedMutationBlobIntent {
        project_id: p.source.original.identity.project_id,
        request_id: p.source.original.identity.request_id,
        publication_id: p.publication,
    }
}
fn owned(f: &Fixture, p: &PreparedOrdinaryHistoryDomainUpdate, n: usize) {
    let inv = f
        .service
        .store
        .project_deletion_inventory(&f.identity.project_id.to_string())
        .unwrap();
    let row = inv
        .resources
        .iter()
        .find(|v| v.resource.identity == reference(&p.body).hash)
        .unwrap();
    assert_eq!(row.reference_count, n);
    assert_eq!(
        row.referenced_by_projects,
        vec![f.identity.project_id.to_string()]
    );
    assert!(!inv.confirmation_available);
}
fn changed(f: &Fixture) -> PreparedOrdinaryHistoryDomainUpdate {
    f.prepare(|v| {
        if v.get("settled").is_some() {
            v["settled"] = json!(true)
        } else {
            v["children"][0]["accepted"] = json!(true)
        }
    })
    .unwrap()
}
#[test]
fn both_existing_domain_producers_retain_before_put_and_join_only_exact_update() {
    for proposal in [false, true] {
        let f = Fixture::new(proposal);
        let p = changed(&f);
        let baseline = census(&f);
        fail(Point::IntentRetained);
        assert!(f.publish(&p).is_err());
        assert!(f.blobs.get(&reference(&p.body)).is_err());
        owned(&f, &p, 3);
        assert!(census(&f).contains(&pending(&p)));
        let first = f
            .service
            .store
            .authenticated_command_projection(&key(&p), &command(&p))
            .unwrap()
            .unwrap();
        assert!(!f.publish(&p).unwrap().receipt.duplicate);
        owned(&f, &p, 6);
        assert_eq!(census(&f), baseline);
        assert_eq!(
            f.service
                .store
                .authenticated_command_projection(&key(&p), &command(&p))
                .unwrap()
                .unwrap()
                .projection,
            first.projection
        );
        let gate = f.service.store.dispatch_guard().unwrap();
        let active = required(
            f.service
                .store
                .read_archive_active_turn(&gate, f.identity.project_id, f.identity.conversation_id)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(active.record.identity, Some(f.identity.clone()));
    }
}
#[test]
fn damaged_domain_intent_footprint_or_schema_never_reaches_blob_put() {
    for schema in [false, true] {
        let f = Fixture::new(true);
        let p = changed(&f);
        fail(Point::IntentRetained);
        assert!(f.publish(&p).is_err());
        let c = raw(&f);
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if schema {
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(c.execute("UPDATE events SET schema_version=2 WHERE kind='ordinaryArchiveMutationBlobIntentV1' AND project_id=?1",[f.identity.project_id.to_string()]).unwrap(),1);
        } else {
            let id:String=c.query_row("SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[command(&p)],|r|r.get(0)).unwrap();
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [id])
                    .unwrap(),
                1
            );
        }
        drop(c);
        let before = count(&f);
        assert!(f.publish(&p).is_err());
        assert_eq!(count(&f), before);
        assert!(f.blobs.get(&reference(&p.body)).is_err());
    }
}
#[test]
fn domain_final_lost_ack_recovers_without_current_private_intent_or_domain_body() {
    let f = Fixture::new(false);
    let p = changed(&f);
    fail(Point::Committed);
    assert!(f.publish(&p).is_err());
    let before = count(&f);
    std::fs::remove_file(
        f.directory
            .path()
            .join("blobs")
            .join(format!("{}.blob", reference(&p.body).hash)),
    )
    .unwrap();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='{}'",
        key(&p)
    ));
    let result = f.publish(&p).unwrap();
    assert!(result.receipt.duplicate);
    assert_eq!(result.publication_id, p.publication);
    assert_eq!(count(&f), before);
    assert!(f.blobs.get(&reference(&p.body)).is_err());
}
#[test]
fn partial_domain_put_keeps_expected_owner_and_stale_target_cannot_rebase() {
    let f = Fixture::new(true);
    let p = changed(&f);
    fail(Point::BodiesStored);
    assert!(f.publish(&p).is_err());
    assert_eq!(f.blobs.get(&reference(&p.body)).unwrap(), p.body);
    owned(&f, &p, 3);
    // The competing publication must be a valid native proposal transition.
    assert!(f.prepare(|v| v["phase"] = json!("failed")).is_err());
    let winner = f.prepare(|v| v["phase"] = json!("recorded")).unwrap();
    f.publish(&winner).unwrap();
    let before = count(&f);
    assert!(f.publish(&p).is_err());
    assert_eq!(count(&f), before);
    assert!(census(&f).contains(&pending(&p)));
}
