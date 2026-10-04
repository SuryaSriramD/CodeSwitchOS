use super::*;
use crate::{Actor, Command, Operation, Provider};
use codeswitch_storage::Store;

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[67; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let project = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Outbox fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[67; 32]).unwrap();
        Self {
            dir,
            service,
            session,
            blobs,
            project,
        }
    }
    fn request(&self) -> AppendChatEvidence {
        AppendChatEvidence {
            command_id: Uuid::new_v4(),
            expected_revision: 0,
            identity: ChatEvidenceIdentity {
                project_id: self.project,
                conversation_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                originating_request_id: Uuid::new_v4(),
                run_id: None,
                provider: Provider::Codex,
                native_session_id: None,
                account_binding: None,
                runtime_version: None,
                runtime_fingerprint: None,
                requested_model: None,
                effective_model: None,
                requested_effort: None,
                effective_effort: None,
                admission_id: None,
            },
            observations: vec![ChatObservationInput {
                event_id: Uuid::new_v4(),
                source_event_id: None,
                data: ChatEvidenceData::UserMessage {
                    text: "ORIGINAL_OUTBOX_TEXT".into(),
                },
                normalized_pre_redacted: false,
                raw: RawChatEvidenceInput::Unavailable {
                    reason: "User input is not provider protocol.".into(),
                },
            }],
        }
    }
    fn reopen(self) -> Self {
        let Self {
            dir,
            service,
            blobs,
            project,
            ..
        } = self;
        drop(service);
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[67; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            dir,
            service,
            session,
            blobs,
            project,
        }
    }
    fn deleted(&self) {
        self.service.store.commit(&crate::project_lifecycle::project_lifecycle_key(self.project), 0, "delete", &json!({"schema_version":1,"project_id":self.project,"generation":1,"state":"deleted"}), &[]).unwrap();
    }
}

#[test]
fn staged_content_reopens_and_receipts_never_copy_descriptor_plaintext() {
    let f = Fixture::new();
    let request = f.request();
    let staged = f.service.stage_chat_evidence(&f.session, &request).unwrap();
    assert_eq!(staged.state, ChatEvidenceDeliveryState::Pending);
    assert!(!staged.execution_available);
    let original = f
        .service
        .store
        .load_command_evidence(INDEX, &stage_key(request.command_id))
        .unwrap()
        .unwrap();
    assert!(!original
        .projection
        .to_string()
        .contains("ORIGINAL_OUTBOX_TEXT"));
    assert_eq!(
        f.service
            .stage_chat_evidence(&f.session, &request)
            .unwrap()
            .input_digest,
        staged.input_digest
    );
    let f = f.reopen();
    let done = f
        .service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .unwrap();
    assert_eq!(done.state, ChatEvidenceDeliveryState::Delivered);
    assert_eq!(done.canonical_receipt.as_ref().unwrap().revision, 1);
    assert_eq!(
        done.originating_request_id,
        request.identity.originating_request_id
    );
    let retired = f
        .service
        .store
        .load_projection(&record_key(request.command_id))
        .unwrap()
        .unwrap();
    assert!(!retired.value.to_string().contains("ORIGINAL_OUTBOX_TEXT"));
    assert!(retired.value["descriptor"].is_null());
    assert_eq!(
        f.service
            .stage_chat_evidence(&f.session, &request)
            .unwrap()
            .state,
        ChatEvidenceDeliveryState::Delivered
    );
    let mut changed = request.clone();
    changed.observations[0].data = ChatEvidenceData::UserMessage {
        text: "Different input".into(),
    };
    assert!(f.service.stage_chat_evidence(&f.session, &changed).is_err());
    let page = f
        .service
        .read_chat_evidence(
            &f.session,
            f.project,
            request.identity.conversation_id,
            None,
            None,
            16,
        )
        .unwrap();
    assert_eq!(page.batches.len(), 1);
    for entry in f
        .service
        .store
        .command_ids_page(MAINTENANCE, None, None, 128)
        .unwrap()
        .entries
    {
        assert!(!f
            .service
            .store
            .load_command_evidence(MAINTENANCE, &entry.command_id)
            .unwrap()
            .unwrap()
            .projection
            .to_string()
            .contains("ORIGINAL_OUTBOX_TEXT"));
    }
}

#[test]
fn pre_staging_redaction_is_retained_and_original_secret_changes_do_not_replay() {
    let f = Fixture::new();
    let mut request = f.request();
    request.observations[0].data = ChatEvidenceData::UserMessage {
        text: "Bearer abcdef1234567890".into(),
    };
    request.observations[0].raw = RawChatEvidenceInput::Captured {
        value: json!({"authorization":"Bearer abcdef1234567890"}),
        pre_redacted: false,
    };
    f.service.stage_chat_evidence(&f.session, &request).unwrap();
    let pending = f
        .service
        .store
        .load_projection(&record_key(request.command_id))
        .unwrap()
        .unwrap();
    assert!(!pending.value.to_string().contains("abcdef1234567890"));
    let mut changed = request.clone();
    changed.observations[0].data = ChatEvidenceData::UserMessage {
        text: "Bearer zzzzzz1234567890".into(),
    };
    assert!(f.service.stage_chat_evidence(&f.session, &changed).is_err());
    f.service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .unwrap();
    let page = f
        .service
        .read_chat_evidence(
            &f.session,
            f.project,
            request.identity.conversation_id,
            None,
            None,
            1,
        )
        .unwrap();
    assert!(page.batches[0].events[0].normalized_redacted);
    assert!(matches!(
        page.batches[0].events[0].raw,
        RawChatEvidence::Captured { redacted: true, .. }
    ));
}

#[test]
fn lost_canonical_ack_reconciles_before_rebase_and_preserves_the_staged_attempt() {
    let f = Fixture::new();
    let request = f.request();
    f.service.stage_chat_evidence(&f.session, &request).unwrap();
    let mut earlier = f.request();
    earlier.identity.conversation_id = request.identity.conversation_id;
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &earlier)
        .unwrap();
    let Prepared::Ready(attempt) = prepare(&f.service, &f.session, request.command_id).unwrap()
    else {
        panic!("missing prepared attempt")
    };
    assert_eq!(attempt.expected_revision, 1);
    let staged = f
        .service
        .store
        .load_projection(&record_key(request.command_id))
        .unwrap()
        .unwrap();
    assert_eq!(staged.value["attemptRevision"], 1);
    assert_eq!(staged.value["descriptor"]["expectedRevision"], 0);
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &attempt)
        .unwrap();
    // The process lost the append reply before clearing the native descriptor.
    let f = f.reopen();
    let done = f
        .service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .unwrap();
    assert_eq!(done.canonical_receipt.unwrap().revision, 2);
    assert_eq!(
        f.service
            .chat_evidence_revision(&f.session, f.project, request.identity.conversation_id)
            .unwrap(),
        2
    );
}

#[test]
fn conflicting_original_canonical_receipt_is_never_rebased_or_reacknowledged() {
    let f = Fixture::new();
    let original = f.request();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &original)
        .unwrap();
    let mut changed = original.clone();
    changed.observations[0].data = ChatEvidenceData::UserMessage {
        text: "A different event using an old command".into(),
    };
    f.service.stage_chat_evidence(&f.session, &changed).unwrap();
    assert!(f
        .service
        .flush_chat_evidence(&f.session, &f.blobs, changed.command_id)
        .is_err());
    let pending = f
        .service
        .store
        .load_projection(&record_key(changed.command_id))
        .unwrap()
        .unwrap();
    assert_eq!(pending.value["attemptRevision"], 0);
    assert_eq!(pending.value["delivery"]["state"], "pending");
    assert_eq!(
        f.service
            .chat_evidence_revision(&f.session, f.project, original.identity.conversation_id)
            .unwrap(),
        1
    );
}

#[test]
fn deleted_pending_content_is_omitted_without_deserialization_or_repeated_audits() {
    let f = Fixture::new();
    let request = f.request();
    f.service.stage_chat_evidence(&f.session, &request).unwrap();
    let key = record_key(request.command_id);
    // Future/retired payload shape is still explicitly owned by this project.
    // Recovery must not deserialize it after the lifecycle tombstone is known.
    f.service
        .store
        .commit_with_inventory(
            &key,
            1,
            "future-pending-shape",
            &json!({"opaqueFutureDescriptor":"ERASED_OUTBOX_SENTINEL"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    f.deleted();
    let omitted = f
        .service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .unwrap();
    assert_eq!(omitted.state, ChatEvidenceDeliveryState::Omitted);
    assert_eq!(omitted.omission.unwrap().reason, "projectDeleted");
    assert!(f
        .service
        .store
        .load_projection(&head_key(request.identity.conversation_id))
        .unwrap()
        .is_none());
    assert!(!f
        .service
        .store
        .load_projection(&key)
        .unwrap()
        .unwrap()
        .value
        .to_string()
        .contains("ERASED_OUTBOX_SENTINEL"));
    let revision = f.service.store.projection_revision(MAINTENANCE).unwrap();
    f.service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .unwrap();
    assert_eq!(
        f.service.store.projection_revision(MAINTENANCE).unwrap(),
        revision
    );
    let audit = f
        .service
        .store
        .replay(&f.project.to_string(), 0, 128)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "projectHistoryOmitted")
        .collect::<Vec<_>>();
    assert_eq!(audit.len(), 1);
    assert!(!audit[0]
        .payload
        .to_string()
        .contains("ERASED_OUTBOX_SENTINEL"));
}

#[test]
fn unknown_or_foreign_pending_ownership_blocks_deleted_recovery() {
    for classified in [false, true] {
        let f = Fixture::new();
        let request = f.request();
        f.service.stage_chat_evidence(&f.session, &request).unwrap();
        let key = record_key(request.command_id);
        if classified {
            f.service
                .store
                .commit_with_inventory(
                    &key,
                    1,
                    "foreign",
                    &json!({"foreign":"must survive"}),
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&Uuid::new_v4().to_string(), 0),
                )
                .unwrap();
        } else {
            f.service
                .store
                .commit(&key, 1, "unknown", &json!({"unknown":"must survive"}), &[])
                .unwrap();
        }
        f.deleted();
        assert!(f
            .service
            .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
            .is_err());
        assert!(f
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .unwrap()
            .value
            .to_string()
            .contains("must survive"));
        assert!(f
            .service
            .store
            .load_projection(MAINTENANCE)
            .unwrap()
            .is_none());
    }
}

#[test]
fn recovery_pages_advance_durably_and_new_staging_resumes_after_the_original_watermark() {
    let f = Fixture::new();
    let mut commands = Vec::new();
    for _ in 0..19 {
        let request = f.request();
        commands.push(request.command_id);
        f.service.stage_chat_evidence(&f.session, &request).unwrap();
    }
    let first = f
        .service
        .recover_chat_evidence_step(&f.session, &f.blobs, 7)
        .unwrap();
    assert_eq!(first.deliveries.len(), 7);
    assert_eq!(first.through_stage_revision, 19);
    assert!(first.has_more);
    let f = f.reopen();
    let mut after = first.after_stage_revision;
    for _ in 0..4 {
        let page = f
            .service
            .recover_chat_evidence_step(&f.session, &f.blobs, 7)
            .unwrap();
        assert!(page.after_stage_revision > after);
        after = page.after_stage_revision;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(after, 19);
    assert!(f
        .service
        .recover_chat_evidence_step(&f.session, &f.blobs, 7)
        .unwrap()
        .deliveries
        .is_empty());
    let later = f.request();
    f.service.stage_chat_evidence(&f.session, &later).unwrap();
    let page = f
        .service
        .recover_chat_evidence_step(&f.session, &f.blobs, 7)
        .unwrap();
    assert_eq!(page.after_stage_revision, 20);
    assert_eq!(page.deliveries.len(), 1);
    for command in commands {
        assert_eq!(
            f.service
                .chat_evidence_delivery(&f.session, command)
                .unwrap()
                .unwrap()
                .state,
            ChatEvidenceDeliveryState::Delivered
        );
    }
}

#[test]
fn deletion_between_preparation_and_append_never_replays_or_admits_provider_work() {
    let f = Fixture::new();
    let request = f.request();
    f.service.stage_chat_evidence(&f.session, &request).unwrap();
    let Prepared::Ready(attempt) = prepare(&f.service, &f.session, request.command_id).unwrap()
    else {
        panic!("missing attempt")
    };
    f.deleted();
    assert!(f
        .service
        .append_chat_evidence(&f.session, &f.blobs, &attempt)
        .is_err());
    assert_eq!(
        f.service
            .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
            .unwrap()
            .state,
        ChatEvidenceDeliveryState::Omitted
    );
    assert!(f
        .service
        .store
        .load_projection(&head_key(request.identity.conversation_id))
        .unwrap()
        .is_none());
}

#[test]
fn unclassified_retirement_receipt_cannot_hide_a_retained_descriptor() {
    let f = Fixture::new();
    let request = f.request();
    f.service.stage_chat_evidence(&f.session, &request).unwrap();
    let stage = load_stage(&f.service, request.command_id).unwrap().unwrap();
    let mut forged = delivery(&stage, ChatEvidenceDeliveryState::Omitted);
    forged.omission = Some(ChatEvidenceOmission {
        reason: "projectDeleted".into(),
        lifecycle_generation: 1,
    });
    f.service
        .store
        .commit(
            &settled_key(request.command_id),
            0,
            "unclassified-retirement",
            &json!(forged),
            &[],
        )
        .unwrap();
    f.deleted();
    assert!(f
        .service
        .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
        .is_err());
    assert!(f
        .service
        .store
        .load_projection(&record_key(request.command_id))
        .unwrap()
        .unwrap()
        .value
        .to_string()
        .contains("ORIGINAL_OUTBOX_TEXT"));
}

#[test]
fn active_duplicate_acknowledgment_requires_current_exact_project_attribution() {
    for foreign in [false, true] {
        let f = Fixture::new();
        let request = f.request();
        f.service.stage_chat_evidence(&f.session, &request).unwrap();
        let key = record_key(request.command_id);
        let unchanged = f
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .unwrap()
            .value;
        if foreign {
            f.service
                .store
                .commit_with_inventory(
                    &key,
                    1,
                    "foreign-identical-payload",
                    &unchanged,
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&Uuid::new_v4().to_string(), 0),
                )
                .unwrap();
        } else {
            f.service
                .store
                .commit(&key, 1, "unclassified-identical-payload", &unchanged, &[])
                .unwrap();
        }
        assert!(f.service.stage_chat_evidence(&f.session, &request).is_err());
        assert!(f
            .service
            .chat_evidence_delivery(&f.session, request.command_id)
            .is_err());
        assert!(f
            .service
            .flush_chat_evidence(&f.session, &f.blobs, request.command_id)
            .is_err());
        assert!(f
            .service
            .store
            .load_projection(&head_key(request.identity.conversation_id))
            .unwrap()
            .is_none());
    }
}
