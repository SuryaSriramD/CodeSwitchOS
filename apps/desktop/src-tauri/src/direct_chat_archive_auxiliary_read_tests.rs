use super::super::auxiliary::{self, Selector};
use super::*;
use codeswitch_storage::ordinary_archive::{
    legacy_proposal_domain_id, ArchiveDomainKind, ArchiveDomainRecord,
};

fn original(f: &Fixture) -> (Value, Value, Uuid, BlobRef) {
    let args = json!({"_nativeRequestId":"opaque:Original/Keep Case", "tasks":[{"id":"one", "objective":"Original objective", "dependsOn":[]}]});
    let record = json!({"digest":format!("{:x}",Sha256::digest(serde_json::to_vec(&args).unwrap())),"phase":"recorded","children":[{"id":"one","command_id":Uuid::new_v4(),"run_id":Uuid::new_v4(),"task_id":Uuid::new_v4(),"depends_on":[],"conversation_id":null,"error":"Original unavailable reply","accepted":true}]});
    let id = legacy_proposal_domain_id(
        f.identity.project_id,
        &format!(
            "{}:{}",
            f.identity.turn_id,
            args["_nativeRequestId"].as_str().unwrap()
        ),
    )
    .unwrap();
    let body = f
        .chat
        .backend
        .blobs
        .put(&serde_json::to_vec(&record).unwrap())
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .publish_archive_update(
            &gate,
            &f.chat.backend.blobs,
            Uuid::new_v4(),
            f.identity.request_id,
            f.identity.project_id,
            &[ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind: ArchiveDomainKind::ParallelProposal,
                    project_id: f.identity.project_id,
                    id,
                    body: body.clone(),
                    legacy_source: None,
                },
            }],
            &[],
        )
        .unwrap();
    (args, record, id, body)
}
fn count(f: &Fixture) -> u64 {
    let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn compound_helper_reply_preserves_opaque_key_and_has_no_legacy_or_turn_dependency() {
    let f = Fixture::new();
    let (args, record, _, _) = original(&f);
    f.remove_original_body();
    let before = count(&f);
    let _inner = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    assert_eq!(
        parallel::archive::read_original(
            &f.chat.backend,
            f.identity.project_id,
            f.identity.turn_id,
            &args
        )
        .unwrap(),
        record
    );
    let mut other = args.clone();
    other["_nativeRequestId"] = json!("opaque:Original/keep Case");
    assert!(parallel::archive::read_original(
        &f.chat.backend,
        f.identity.project_id,
        f.identity.turn_id,
        &other
    )
    .is_err());
    other = args;
    other["tasks"][0]["objective"] = json!("Changed objective");
    assert!(parallel::archive::read_original(
        &f.chat.backend,
        f.identity.project_id,
        f.identity.turn_id,
        &other
    )
    .is_err());
    assert_eq!(count(&f), before);
}
#[test]
fn exact_auxiliary_projection_is_discarded_when_its_body_disappears() {
    let f = Fixture::new();
    let (args, _, _, body) = original(&f);
    let before = count(&f);
    let mut projected = false;
    let value = auxiliary::read_projected(
        &f.chat.backend,
        f.identity.project_id,
        Selector::Proposal {
            parent: f.identity.turn_id,
            native_request: args["_nativeRequestId"].as_str().unwrap(),
        },
        |_| {
            projected = true;
            // Test-only violation: production projections have no outward effects.
            std::fs::remove_file(
                f.temp
                    .path()
                    .join("blobs")
                    .join(format!("{}.blob", body.hash)),
            )
            .unwrap();
            Ok("stale receipt")
        },
    );
    assert!(projected);
    assert!(value.is_err());
    assert_eq!(count(&f), before);
}
#[test]
fn deleting_project_refuses_actual_helper_reply_without_new_commands() {
    let f = Fixture::new();
    let (args, _, _, _) = original(&f);
    f.revoke_lifecycle();
    let before = count(&f);
    assert!(parallel::archive::read_original(
        &f.chat.backend,
        f.identity.project_id,
        f.identity.turn_id,
        &args
    )
    .is_err());
    assert_eq!(count(&f), before);
}
#[test]
fn oversized_arguments_refuse_before_dto_clone_or_archive_lookup() {
    let f = Fixture::new();
    let (mut args, _, _, _) = original(&f);
    let before = count(&f);
    args["unexpected"] = json!("x".repeat(321 * 1024));
    let error = parallel::archive::read_original(
        &f.chat.backend,
        f.identity.project_id,
        f.identity.turn_id,
        &args,
    )
    .unwrap_err();
    assert!(error.contains("exceed their bound"));
    assert_eq!(count(&f), before);
}
