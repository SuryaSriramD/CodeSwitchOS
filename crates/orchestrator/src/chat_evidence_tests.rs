use super::*;
use crate::{Actor, Command, Operation};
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
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[57; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Evidence fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[57; 32]).unwrap();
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
                requested_model: Some("fixture-model".into()),
                effective_model: None,
                requested_effort: None,
                effective_effort: None,
                admission_id: None,
            },
            observations: vec![ChatObservationInput {
                event_id: Uuid::new_v4(),
                source_event_id: None,
                data: ChatEvidenceData::UserMessage {
                    text: "Keep the original evidence".into(),
                },
                normalized_pre_redacted: false,
                raw: RawChatEvidenceInput::Unavailable {
                    reason: "No provider protocol event exists for user input".into(),
                },
            }],
        }
    }
}

#[test]
fn acknowledged_input_reopens_and_original_retry_never_appends_or_changes_input() {
    let f = Fixture::new();
    let request = f.request();
    let receipt = f
        .service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    assert_eq!(receipt.revision, 1);
    let original_core = f.session.instance();
    let Fixture {
        dir,
        service,
        blobs,
        project,
        ..
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[57; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let replay = service
        .append_chat_evidence(&session, &blobs, &request)
        .unwrap();
    assert!(replay.duplicate);
    assert_eq!(replay.request_digest, receipt.request_digest);
    let page = service
        .read_chat_evidence(
            &session,
            project,
            request.identity.conversation_id,
            None,
            None,
            16,
        )
        .unwrap();
    assert_eq!(page.batches.len(), 1);
    assert_eq!(page.batches[0].events[0].core_instance, original_core);
    assert!(!page.execution_available);
    let mut changed = request.clone();
    changed.observations[0].data = ChatEvidenceData::UserMessage {
        text: "Changed input".into(),
    };
    assert!(service
        .append_chat_evidence(&session, &blobs, &changed)
        .is_err());
    assert_eq!(
        service
            .store
            .replay(&project.to_string(), 0, 1000)
            .unwrap()
            .iter()
            .filter(|event| event.kind == EVENT_KIND)
            .count(),
        1
    );
}

#[test]
fn redacted_raw_is_authenticated_project_scoped_and_inventory_reachable() {
    let f = Fixture::new();
    let mut request = f.request();
    request.observations[0].data = ChatEvidenceData::ProviderCommandResult {
        command: "cargo test".into(),
        output: "Bearer abcdef1234567890".into(),
        exit_code: None,
    };
    request.observations[0].raw = RawChatEvidenceInput::Captured {
        pre_redacted: false,
        value: serde_json::json!({"authorization":"Bearer abcdef1234567890", "event":"command", "exit_code":null}),
    };
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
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
    let event = &page.batches[0].events[0];
    assert!(event.normalized_redacted);
    let RawChatEvidence::Captured { blob, redacted, .. } = &event.raw else {
        panic!("missing raw reference")
    };
    assert!(*redacted);
    let raw = f
        .service
        .read_chat_raw_evidence(
            &f.session,
            &f.blobs,
            f.project,
            request.identity.conversation_id,
            request.command_id,
            event.event_id,
        )
        .unwrap();
    assert_eq!(raw["authorization"], "[REDACTED]");
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|resource| resource.resource.identity == blob.hash)
        .unwrap();
    assert_eq!(resource.referenced_by_projects, [f.project.to_string()]);
    assert_eq!(resource.reference_count, 2); // original command plus canonical event
    assert!(f
        .service
        .read_chat_evidence(
            &f.session,
            Uuid::new_v4(),
            request.identity.conversation_id,
            None,
            None,
            1
        )
        .is_err());
    assert!(f
        .service
        .read_chat_raw_evidence(
            &f.session,
            &f.blobs,
            f.project,
            request.identity.conversation_id,
            request.command_id,
            Uuid::new_v4()
        )
        .is_err());
}

#[test]
fn durable_history_pages_past_old_chat_limits_and_excludes_later_appends() {
    let f = Fixture::new();
    let mut request = f.request();
    for revision in 0..130 {
        request.command_id = Uuid::new_v4();
        request.expected_revision = revision;
        request.observations[0].event_id = Uuid::new_v4();
        f.service
            .append_chat_evidence(&f.session, &f.blobs, &request)
            .unwrap();
    }
    let mut page = f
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
    assert_eq!(page.through_revision, Some(130));
    request.command_id = Uuid::new_v4();
    request.expected_revision = 130;
    request.observations[0].event_id = Uuid::new_v4();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let mut count = page.batches.len();
    while page.has_more {
        page = f
            .service
            .read_chat_evidence(
                &f.session,
                f.project,
                request.identity.conversation_id,
                page.next_revision,
                page.through_revision,
                16,
            )
            .unwrap();
        count += page.batches.len();
    }
    assert_eq!(count, 130);
    assert_eq!(page.next_revision, Some(130));
    assert_eq!(
        f.service
            .read_chat_evidence(
                &f.session,
                f.project,
                request.identity.conversation_id,
                None,
                None,
                1
            )
            .unwrap()
            .through_revision,
        Some(131)
    );
    let stored = f
        .service
        .store
        .load_projection(&head_key(request.identity.conversation_id))
        .unwrap()
        .unwrap();
    assert!(serde_json::to_vec(&stored.value).unwrap().len() < 1024);
}

#[test]
fn deletion_fence_blocks_new_writes_duplicate_acknowledgments_and_saved_reads() {
    let f = Fixture::new();
    let request = f.request();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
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
    f.service.store.commit(&crate::project_lifecycle::project_lifecycle_key(f.project), 0, "deletion-fence", &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}), &[]).unwrap();
    assert!(f
        .service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .is_err());
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_revision = 1;
    assert!(f
        .service
        .append_chat_evidence(&f.session, &f.blobs, &next)
        .is_err());
    assert!(f
        .service
        .read_chat_evidence(
            &f.session,
            f.project,
            request.identity.conversation_id,
            page.next_revision,
            page.through_revision,
            1
        )
        .is_err());
    assert_eq!(
        f.service
            .store
            .load_projection(&head_key(request.identity.conversation_id))
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}
