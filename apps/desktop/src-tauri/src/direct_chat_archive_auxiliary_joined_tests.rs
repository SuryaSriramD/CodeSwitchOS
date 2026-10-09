//! Genuine activated Store bodies, no provider or native helper launch. Schema3
//! test publication is historical setup, not a format4 first-origin issuer.
use super::super::auxiliary::{self, Selector};
use super::*;
use codeswitch_storage::ordinary_archive::{
    legacy_proposal_domain_id, ArchiveDomainKind, ArchiveDomainRecord,
};
fn arguments() -> Value {
    json!({"_nativeRequestId":"opaque:Suffix/Keep Case","tasks":[{"id":"one","objective":"Original task","dependsOn":[]}]})
}
fn proposal(args: &Value) -> Value {
    json!({"digest":format!("{:x}", Sha256::digest(serde_json::to_vec(args).unwrap())),"phase":"recorded","children":[{
        "id":"one","command_id":Uuid::new_v4(),"run_id":Uuid::new_v4(),"task_id":Uuid::new_v4(),"depends_on":[],"conversation_id":null,"error":"Original unavailable reply","accepted":true
    }]})
}
fn publish(f: &Fixture, kind: ArchiveDomainKind, id: Uuid, body: &Value) -> BlobRef {
    let blob = f.chat.backend.blobs.put(&bytes(body).unwrap()).unwrap();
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
                    kind,
                    project_id: f.identity.project_id,
                    id,
                    body: blob.clone(),
                    legacy_source: None,
                },
            }],
            &[],
        )
        .unwrap();
    blob
}
fn command_count(f: &Fixture) -> u64 {
    let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn read_proposal(f: &Fixture, args: &Value) -> Result<Value> {
    parallel::archive::read_original(
        &f.chat.backend,
        f.identity.project_id,
        f.identity.turn_id,
        args,
    )
}
#[test]
fn cold_helper_duplicate_preserves_exact_receipt_even_when_original_turn_body_is_missing() {
    let f = Fixture::new();
    let args = arguments();
    let saved = proposal(&args);
    let id = legacy_proposal_domain_id(
        f.identity.project_id,
        &format!(
            "{}:{}",
            f.identity.turn_id,
            args["_nativeRequestId"].as_str().unwrap()
        ),
    )
    .unwrap();
    publish(&f, ArchiveDomainKind::ParallelProposal, id, &saved);
    assert!(f.chat.inner.lock().unwrap().journal.proposals.is_empty());
    assert_eq!(read_proposal(&f, &args).unwrap(), saved);
    f.remove_original_body();
    assert_eq!(read_proposal(&f, &args).unwrap(), saved);
    assert!(f.chat.inner.lock().unwrap().journal.proposals.is_empty());
}
#[test]
fn missing_proposal_body_never_becomes_a_new_helper_or_legacy_cache_fallback() {
    let f = Fixture::new();
    let args = arguments();
    let saved = proposal(&args);
    let id = legacy_proposal_domain_id(
        f.identity.project_id,
        &format!(
            "{}:{}",
            f.identity.turn_id,
            args["_nativeRequestId"].as_str().unwrap()
        ),
    )
    .unwrap();
    let blob = publish(&f, ArchiveDomainKind::ParallelProposal, id, &saved);
    f.chat.inner.lock().unwrap().journal.proposals.insert(
        format!(
            "{}:{}",
            f.identity.turn_id,
            args["_nativeRequestId"].as_str().unwrap()
        ),
        serde_json::from_value(saved.clone()).unwrap(),
    );
    let count = command_count(&f);
    std::fs::remove_file(
        f.temp
            .path()
            .join("blobs")
            .join(format!("{}.blob", blob.hash)),
    )
    .unwrap();
    assert!(read_proposal(&f, &args).is_err());
    assert_eq!(command_count(&f), count);
    // Any successful later read must still name exactly the same original body;
    // no new archive publication or child receipt is produced by this reader.
    assert_eq!(
        f.chat.backend.blobs.put(&bytes(&saved).unwrap()).unwrap(),
        blob
    );
    assert_eq!(read_proposal(&f, &args).unwrap(), saved);
}
#[test]
fn changed_arguments_and_opaque_suffix_do_not_select_a_similar_proposal() {
    let f = Fixture::new();
    let args = arguments();
    let id = legacy_proposal_domain_id(
        f.identity.project_id,
        &format!(
            "{}:{}",
            f.identity.turn_id,
            args["_nativeRequestId"].as_str().unwrap()
        ),
    )
    .unwrap();
    publish(
        &f,
        ArchiveDomainKind::ParallelProposal,
        id,
        &proposal(&args),
    );
    let mut changed = args.clone();
    changed["tasks"][0]["objective"] = json!("Different task");
    assert!(read_proposal(&f, &changed).is_err());
    changed = args.clone();
    changed["_nativeRequestId"] = json!("opaque:Suffix/keep Case");
    assert!(read_proposal(&f, &changed).is_err());
}
#[test]
fn exact_settlement_read_is_historical_and_missing_policy_is_not_default() {
    let f = Fixture::new();
    let saved = json!({"scope":"containedEffects","launched":true,"submitted":true,"failureClass":null,"settled":true,"runId":f.identity.turn_id,"workingCopy":f.original.working_copy});
    publish(
        &f,
        ArchiveDomainKind::SourceSettlement,
        f.identity.turn_id,
        &saved,
    );
    let body = auxiliary::read(
        &f.chat.backend,
        f.identity.project_id,
        Selector::Settlement {
            run: f.identity.turn_id,
        },
    )
    .unwrap();
    assert_eq!(body.original_bytes(), bytes(&saved).unwrap());
    assert!(matches!(
        body.decoded(),
        HistoricalDomain::SourceSettlement(_)
    ));
    assert!(auxiliary::read(&f.chat.backend, f.identity.project_id, Selector::Policy).is_err());
    assert!(auxiliary::read(
        &f.chat.backend,
        f.identity.project_id,
        Selector::Handoff { id: Uuid::new_v4() }
    )
    .is_err());
}

#[test]
fn actual_complete_fold_preserves_context_without_clearing_terminal_native_owner() {
    let f = Fixture::new();
    let name = format!(
        "ordinary.archive.v1.active.{}.{}",
        f.identity.project_id, f.identity.conversation_id
    );
    let before = f.store.load_projection(&name).unwrap().unwrap();
    let result = super::super::handoff::source_reference(
        &f.chat.backend,
        &continuation::PreviewRequest {
            project_id: f.identity.project_id.to_string(),
            conversation_id: f.identity.conversation_id.to_string(),
            target_provider: ChatProvider::Claude,
        },
    )
    .unwrap();
    assert_eq!(
        result.context,
        continuation::reference(&f.original, ChatProvider::Claude)
            .unwrap()
            .0
    );
    assert_eq!(result.omitted_turns, 0);
    let after = f.store.load_projection(&name).unwrap().unwrap();
    assert_eq!(before.revision, after.revision);
    assert_eq!(before.value, after.value);
    f.remove_original_body();
    assert!(super::super::handoff::source_reference(
        &f.chat.backend,
        &continuation::PreviewRequest {
            project_id: f.identity.project_id.to_string(),
            conversation_id: f.identity.conversation_id.to_string(),
            target_provider: ChatProvider::Claude,
        }
    )
    .is_err());
}
#[test]
fn known_handoff_uses_exact_checkpoint_command_and_never_grants_activation() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let command = Uuid::new_v4().to_string();
    let content = "Exact historical checkpoint";
    let digest = format!("{:x}", Sha256::digest(content.as_bytes()));
    let mut target = serde_json::to_value(f.original.native_session.as_ref().unwrap()).unwrap();
    target["provider"] = json!("claude");
    let body = json!({
        "id":id,"projectId":f.identity.project_id,"sourceId":f.identity.conversation_id,"sourceProvider":"codex","sourceUpdatedAt":f.original.updated_at,
        "sourceDigest":"b".repeat(64),"targetProvider":"claude","binding":f.original.working_copy,"snapshot":{"hash":"c".repeat(64),"size":1},
        "repositoryId":"original-repository","stateToken":"original-state","content":content,"digest":digest,"omittedTurns":0,
        "verification":{"state":"verified","reason":null,"commandId":Uuid::new_v4()},"omissions":[],"blockedReasons":[],
        "denials":{"commands":true,"fileWrites":false},"sourceSettlement":null,"targetIdentity":target,"verificationOwnerSettled":true,
        "commands":{command.clone():"create"},"activatedConversation":Uuid::new_v4()
    });
    publish(&f, ArchiveDomainKind::Handoff, id, &body);
    let mut checkpoint = continuation::ContinuationCheckpoint {
        command_id: command,
        source_conversation_id: f.identity.conversation_id.to_string(),
        source_provider: ChatProvider::Codex,
        source_updated_at: f.original.updated_at,
        target_provider: ChatProvider::Claude,
        content: content.into(),
        digest,
        omitted_turns: 0,
        schema_version: 2,
        handoff_id: Some(id.to_string()),
        denials: continuation::DenialPolicy {
            commands: true,
            file_writes: false,
        },
        verified_account: target["account"].as_str().map(str::to_owned),
        verified_runtime: target["runtimeVersion"].as_str().map(str::to_owned),
    };
    let observed = super::super::handoff::checkpoint_receipt(
        &f.chat.backend,
        f.identity.project_id,
        &checkpoint,
    )
    .unwrap();
    assert!(observed.activation.is_some()); // Historical immutable result only.
    assert!(observed
        .blocked_reasons
        .iter()
        .any(|reason| reason.contains("historical")));
    checkpoint.command_id = Uuid::new_v4().to_string();
    assert!(super::super::handoff::checkpoint_receipt(
        &f.chat.backend,
        f.identity.project_id,
        &checkpoint
    )
    .is_err());
}
