use super::*;
use crate::direct_chat::checkpoint_evidence::search::{self, ReadRequest, SearchRequest};
use codeswitch_storage::ordinary_archive::ArchiveRecordRead;
use sha2::{Digest, Sha256};

fn retain_checkpoint(f: &Fixture, title: &str) -> BlobRef {
    let gate = f.store.dispatch_guard().unwrap();
    let ArchiveRecordRead::Present(prior) = f
        .store
        .read_archive_conversation(
            &gate,
            &f.chat.backend.blobs,
            f.identity.project_id,
            f.identity.conversation_id,
        )
        .unwrap()
    else {
        panic!()
    };
    let mut header: Value = serde_json::from_slice(&prior.body).unwrap();
    let content = "Original searched context; no provider authority.";
    header["title"] = json!(title);
    header["checkpoint"] = json!({"commandId": f.identity.request_id, "sourceConversationId": f.identity.conversation_id,
        "sourceProvider":"codex", "sourceUpdatedAt":1,"targetProvider":"codex", "schemaVersion":1,
        "content":content,"digest":format!("{:x}", Sha256::digest(content.as_bytes())),"omittedTurns":0});
    let body = f.chat.backend.blobs.put(&bytes(&header).unwrap()).unwrap();
    let mut record = prior.record;
    record.body = body.clone();
    record.catalog.title = title.into();
    f.store
        .publish_archive_update(
            &gate,
            &f.chat.backend.blobs,
            Uuid::new_v4(),
            f.identity.request_id,
            f.identity.project_id,
            &[ArchiveRecordChange::Conversation {
                expected_revision: prior.revision,
                record,
            }],
            &[],
        )
        .unwrap();
    body
}
fn request(f: &Fixture) -> SearchRequest {
    serde_json::from_value(json!({"projectId":f.identity.project_id,"query":"searched","provider":"codex","conversationId":null,"cursor":null,"limit":8})).unwrap()
}
fn select(f: &Fixture) -> ReadRequest {
    let value =
        serde_json::to_value(search::search(&f.chat.backend, &request(f)).unwrap()).unwrap();
    assert_eq!(value["state"], "available");
    assert_eq!(value["page"]["matches"].as_array().unwrap().len(), 1);
    serde_json::from_value(json!({"reference":value["page"]["matches"][0]["reference"]})).unwrap()
}
#[test]
fn actual_catalog_and_codec_search_reads_exact_checkpoint_without_legacy_inner_or_owner_discovery()
{
    let f = Fixture::new();
    retain_checkpoint(&f, "Searched checkpoint");
    // Retain the legacy cache lock to prove the read route never opens/uses it.
    let _cache = f.chat.inner.lock().unwrap();
    let selected = select(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let ArchiveRecordRead::Present(active) = f
        .store
        .read_archive_active_turn(&gate, f.identity.project_id, f.identity.conversation_id)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(active.record.identity, Some(f.identity.clone()));
    drop(gate);
    f.remove_active_and_latest_discovery();
    let value = serde_json::to_value(search::exact(&f.chat.backend, &selected).unwrap()).unwrap();
    assert_eq!(value["state"], "available");
    assert_eq!(
        value["evidence"]["content"],
        "Original searched context; no provider authority."
    );
    assert_eq!(value["evidence"]["executionAvailable"], false);
    assert_eq!(value["evidence"]["rawProviderEvidenceAvailable"], false);
}
#[test]
fn actual_original_reference_refuses_later_source_revision_body_loss_and_revoked_access() {
    let f = Fixture::new();
    retain_checkpoint(&f, "Searched checkpoint");
    let selected = select(&f);
    let body = retain_checkpoint(&f, "Searched checkpoint revised title");
    assert!(search::exact(&f.chat.backend, &selected).is_err());
    let current = select(&f);
    std::fs::remove_file(
        f.temp
            .path()
            .join("blobs")
            .join(format!("{}.blob", body.hash)),
    )
    .unwrap();
    let value = serde_json::to_value(search::exact(&f.chat.backend, &current).unwrap()).unwrap();
    assert_eq!(value["state"], "unavailable");
    let value =
        serde_json::to_value(search::search(&f.chat.backend, &request(&f)).unwrap()).unwrap();
    assert_eq!(value["page"]["unavailableConversations"], 1);
    assert_eq!(value["page"]["matches"], json!([]));
    f.revoke_lifecycle();
    assert!(search::search(&f.chat.backend, &request(&f)).is_err());
    assert!(search::exact(&f.chat.backend, &current).is_err());
}
