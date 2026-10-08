use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveSourceAuthority, SourceNamespace};
use codeswitch_storage::{AuthenticatedLatestProjection, CommandEvidence, CommitResult};

pub(super) fn fixture() -> (
    HistoricalRequestObservation,
    NativeWriterObservation,
    OriginalAssociation,
) {
    let project = Uuid::new_v4();
    let run = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let copy = WorkingCopyBinding {
        project_id: project,
        working_copy_id: "original".into(),
        root_generation: "native-original-generation".into(),
    };
    let historical = HistoricalRequestObservation {
        manifest: "a".repeat(64),
        source: ArchiveSourceReceipt {
            namespace: SourceNamespace::Journal,
            command_id: "original-journal".into(),
            revision: 1,
            serialized_bytes: 1,
            raw_json_sha256: "b".repeat(64),
            observed_request_hash: "c".repeat(64),
            authority: ArchiveSourceAuthority::ObservedLegacyReceipt,
        },
        identity: RequestIdentity {
            project_id: project,
            conversation_id: conversation,
            turn_id: run,
            request_id: Uuid::new_v4(),
            descriptor_digest: "d".repeat(64),
        },
        header_provider: Provider::Codex,
        turn_copy_id: None,
        header_copy: Some(copy.clone()),
        header_root: Some(PathBuf::from("/not-a-live-project")),
    };
    let original:Record=serde_json::from_value(serde_json::json!({"revision":1,"run":{
        "id":run,"projectId":project,"finished":false,"unknown":false,
        "leases":[{"generation":8,"admittedCoreGeneration":3,"state":"held","scope":{
            "canonicalPath":"/not-a-live-project","identity":{"device":1,"inode":2,"createdNs":3},"ancestors":[]}}]
    }})).unwrap();
    let mut current: Record =
        serde_json::from_value(serde_json::to_value(&original).unwrap()).unwrap();
    current.revision = 2;
    current.run.finished = true;
    current.run.leases[0].state = LeaseState::Released;
    let original_command = CommandEvidence {
        projection: serde_json::to_value(&original).unwrap(),
        result: CommitResult {
            revision: 1,
            first_sequence: None,
            last_sequence: None,
            duplicate: false,
        },
        events: vec![],
    };
    let current_projection = AuthenticatedLatestProjection {
        command_id: format!("direct-chat-writer:{run}:2"),
        projection: serde_json::to_value(&current).unwrap(),
        result: CommitResult {
            revision: 2,
            first_sequence: None,
            last_sequence: None,
            duplicate: false,
        },
        ownership: InventoryOwnership::project(project.to_string()),
    };
    let native = NativeWriterObservation {
        original,
        current,
        original_command,
        current_projection,
    };
    let association = OriginalAssociation {
        run_id: run,
        project_id: project,
        conversation_id: conversation.to_string(),
        provider: Provider::Codex,
        parent_run_id: None,
        working_copy: copy,
        core_instance: Uuid::new_v4(),
        core_generation: 3,
    };
    (historical, native, association)
}
fn unresolved(state: HistoricalOwnerState, reason: OwnershipUnknownReason) {
    assert!(matches!(state,HistoricalOwnerState::Unresolved(reasons) if reasons.contains(&reason)));
}
#[test]
fn original_released_writer_and_exact_association_can_be_settled_without_touching_files() {
    let (history, native, association) = fixture();
    assert_eq!(
        classify_request(&history, &[], Some(&native), Some(&association)),
        HistoricalOwnerState::Settled
    );
}
#[test]
fn missing_owner_or_original_association_never_means_no_submission() {
    let (history, native, association) = fixture();
    unresolved(
        classify_request(&history, &[], None, Some(&association)),
        OwnershipUnknownReason::MissingNativeOwner,
    );
    unresolved(
        classify_request(&history, &[], Some(&native), None),
        OwnershipUnknownReason::MissingOriginalAssociation,
    );
}
#[test]
fn held_unknown_or_partially_released_native_state_stays_unresolved() {
    let (history, mut native, association) = fixture();
    native.current.run.finished = false;
    native.current.run.leases[0].state = LeaseState::Held;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::WriterUnresolved,
    );
    native.current.run.unknown = true;
    native.current.run.leases[0].state = LeaseState::ReconciliationRequired;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::WriterUnresolved,
    );
    native.current.run.leases[0].state = LeaseState::Released;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::InvalidNativeOwnership,
    );
}
#[test]
fn same_revision_changed_native_scope_or_generation_is_not_original_evidence() {
    let (history, mut native, association) = fixture();
    native.current.run.leases[0].scope.identity.inode += 1;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::InvalidNativeOwnership,
    );
    native.current.run.leases[0].scope = native.original.run.leases[0].scope.clone();
    native.current.run.leases[0].generation += 1;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::InvalidNativeOwnership,
    );
}
#[test]
fn exact_project_conversation_copy_and_core_generation_must_agree() {
    let (history, native, mut association) = fixture();
    association.conversation_id = Uuid::new_v4().to_string();
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::ConflictingHistoricalBinding,
    );
    association.conversation_id = history.identity.conversation_id.to_string();
    association.working_copy.root_generation = "replaced".into();
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::ConflictingHistoricalBinding,
    );
    association.working_copy = history.header_copy.clone().unwrap();
    association.core_generation += 1;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::ConflictingHistoricalBinding,
    );
}
#[test]
fn later_header_handoff_does_not_reassign_an_older_turn_but_turn_copy_changes_conflict() {
    let (history, native, association) = fixture();
    let mut later = HistoricalRequestObservation {
        manifest: history.manifest.clone(),
        source: history.source.clone(),
        identity: history.identity.clone(),
        header_provider: Provider::Claude,
        turn_copy_id: None,
        header_copy: Some(WorkingCopyBinding {
            project_id: history.identity.project_id,
            working_copy_id: "later-copy".into(),
            root_generation: "later-root".into(),
        }),
        header_root: Some(PathBuf::from("/later-project")),
    };
    later.source.revision += 1;
    assert_eq!(
        classify_request(
            &history,
            std::slice::from_ref(&later),
            Some(&native),
            Some(&association)
        ),
        HistoricalOwnerState::Settled
    );
    later.turn_copy_id = Some("changed-original-request".into());
    unresolved(
        classify_request(&history, &[later], Some(&native), Some(&association)),
        OwnershipUnknownReason::ConflictingHistoricalBinding,
    );
}
#[test]
fn source_phase_and_legacy_absence_are_interpretation_not_owner_evidence() {
    let (history, _, _) = fixture();
    let header = serde_json::json!({"id":history.identity.conversation_id,"projectId":history.identity.project_id,"provider":"claude"});
    let turn = serde_json::json!({"id":history.identity.turn_id,"commandId":history.identity.request_id,"phase":"completed"});
    let observed = source_fields(
        history.identity.project_id,
        history.identity.conversation_id,
        &history.identity,
        &header,
        &turn,
    )
    .unwrap();
    assert_eq!(observed.header_provider, Provider::Claude);
    assert_eq!(observed.turn_copy_id, None);
    assert_eq!(observed.header_copy, None);
    assert_eq!(observed.header_root, None);
    assert!(turn.get("workingCopyId").is_none());
    unresolved(
        classify_request(&history, &[], None, None),
        OwnershipUnknownReason::MissingNativeOwner,
    );
}
#[test]
fn source_identity_and_nested_copy_scope_corruption_are_rejected() {
    let (history, _, _) = fixture();
    let mut header = serde_json::json!({"id":history.identity.conversation_id,"projectId":history.identity.project_id});
    let mut turn =
        serde_json::json!({"id":history.identity.turn_id,"commandId":history.identity.request_id});
    turn["commandId"] = serde_json::json!(Uuid::new_v4());
    assert!(source_fields(
        history.identity.project_id,
        history.identity.conversation_id,
        &history.identity,
        &header,
        &turn
    )
    .is_err());
    turn["commandId"] = serde_json::json!(history.identity.request_id);
    header["workingCopy"] = serde_json::json!({"projectId":Uuid::new_v4(),"workingCopyId":"original","rootGeneration":"old"});
    assert!(source_fields(
        history.identity.project_id,
        history.identity.conversation_id,
        &history.identity,
        &header,
        &turn
    )
    .is_err());
}
#[test]
fn human_or_file_owner_is_not_an_agent_request_settlement() {
    let (history, mut native, association) = fixture();
    native.original.run.human_workspace = true;
    native.current.run.human_workspace = true;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::InvalidNativeOwnership,
    );
    native.original.run.human_workspace = true;
    native.current.run.human_workspace = true;
    native.original.run.native_file_operation = true;
    native.current.run.native_file_operation = true;
    unresolved(
        classify_request(&history, &[], Some(&native), Some(&association)),
        OwnershipUnknownReason::InvalidNativeOwnership,
    );
}

#[test]
fn multiple_unresolved_requests_are_never_clipped_to_one_active_identity() {
    let (one, _, _) = fixture();
    let (two, _, _) = fixture();
    let entries = vec![one, two]
        .into_iter()
        .map(|history| HistoricalRequestOwner {
            identity: history.identity,
            state: HistoricalOwnerState::Unresolved(BTreeSet::from([
                OwnershipUnknownReason::WriterUnresolved,
            ])),
            active_identity_proven: true,
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        active_observation(&entries, &BTreeSet::new()),
        HistoricalActiveObservation::ReconciliationRequired
    ));
    assert_eq!(entries.len(), 2);
    assert!(matches!(
        active_observation(&entries[..1], &BTreeSet::new()),
        HistoricalActiveObservation::OneOriginalOwner(_)
    ));
}
#[test]
fn an_unmapped_native_run_blocks_known_empty_and_cannot_become_a_request_identity() {
    let unknown = BTreeSet::from([Uuid::new_v4()]);
    assert!(matches!(
        active_observation(&[], &unknown),
        HistoricalActiveObservation::ReconciliationRequired
    ));
    assert!(matches!(
        active_observation(&[], &BTreeSet::new()),
        HistoricalActiveObservation::Settled
    ));
}
#[test]
fn a_single_missing_owner_is_not_an_authenticated_active_identity() {
    let (history, _, _) = fixture();
    let entries = [HistoricalRequestOwner {
        identity: history.identity,
        state: HistoricalOwnerState::Unresolved(BTreeSet::from([
            OwnershipUnknownReason::MissingNativeOwner,
        ])),
        active_identity_proven: false,
    }];
    assert!(matches!(
        active_observation(&entries, &BTreeSet::new()),
        HistoricalActiveObservation::ReconciliationRequired
    ));
}

pub(super) fn native_service() -> (
    tempfile::TempDir,
    CoordinatorService,
    CoreSession,
    Uuid,
    u64,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("tracked.txt"), "native fixture").unwrap();
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[79; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let state = service
        .execute(crate::Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: crate::Actor::User,
            operation: crate::Operation::CreateProject {
                name: "Ownership fixture".into(),
                root_path: root.to_string_lossy().into(),
            },
        })
        .unwrap();
    let project = state.project.unwrap().id.parse().unwrap();
    (dir, service, session, project, state.revision)
}
#[test]
fn captured_native_values_are_authenticated_and_later_release_invalidates_the_old_snapshot() {
    let (_dir, service, session, project, revision) = native_service();
    let writer = service
        .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    let original = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let observed = writer_from_capture(&original.entries()[0]).unwrap();
    assert!(!observed.current.run.finished);
    drop(gate);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    assert!(service
        .store
        .validate_direct_chat_writer_keys(&gate, &original)
        .is_err());
    let current = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let observed = writer_from_capture(&current.entries()[0]).unwrap();
    assert!(observed.current.run.finished);
    assert!(!observed.current.run.unknown);
}
#[test]
fn a_raw_uninventoried_latest_head_cannot_supply_captured_settlement() {
    let (_dir, service, session, project, revision) = native_service();
    let writer = service
        .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    let mut record = load(&service.store, writer.run_id).unwrap().unwrap();
    record.revision += 1;
    record.run.finished = true;
    record
        .run
        .leases
        .iter_mut()
        .for_each(|lease| lease.state = LeaseState::Released);
    service
        .store
        .commit(
            &key(writer.run_id),
            1,
            &format!("direct-chat-writer:{}:2", writer.run_id),
            &serde_json::to_value(record).unwrap(),
            &[],
        )
        .unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    let observed = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert!(writer_from_capture(&observed.entries()[0]).is_err());
}
#[test]
fn exact_captured_registration_is_distinct_from_the_current_registry() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4().to_string();
    let writer = service
        .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    let handle = service
        .register_project_run(
            &session,
            &writer,
            crate::project_activity::ProjectRunInput {
                conversation_id: conversation.clone(),
                task_id: None,
                parent_run_id: None,
                provider: Provider::Codex,
                objective: "Observe original ownership".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    let snapshot = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let codeswitch_storage::NativeCommandEvidence::Authenticated(command) =
        snapshot.entries()[0].registration()
    else {
        panic!("missing original registration")
    };
    let original = crate::project_activity::historical::original(command, writer.run_id).unwrap();
    assert_eq!(original.value().conversation_id, conversation);
    assert_eq!(original.value().working_copy, writer.working_copy);
    let current = crate::project_activity::historical::current(&service.store, &gate).unwrap();
    assert_eq!(current.values().get(&writer.run_id), Some(original.value()));
    drop(gate);
    assert!(service.try_start_project_run(&session, &handle).unwrap());
    let gate = service.store.dispatch_guard().unwrap();
    assert!(service
        .store
        .validate_authenticated_anchored_projection(&gate, current.anchor())
        .is_err());
    // Later progress does not rewrite the captured original association.
    assert_eq!(original.value().conversation_id, conversation);
}

#[test]
fn legacy_header_provider_default_does_not_rewrite_source_or_invent_a_turn_field() {
    let (history, _, _) = fixture();
    let header = serde_json::json!({"id":history.identity.conversation_id,"projectId":history.identity.project_id});
    let mut turn =
        serde_json::json!({"id":history.identity.turn_id,"commandId":history.identity.request_id});
    let fields = source_fields(
        history.identity.project_id,
        history.identity.conversation_id,
        &history.identity,
        &header,
        &turn,
    )
    .unwrap();
    assert_eq!(fields.header_provider, Provider::Codex);
    assert!(header.get("provider").is_none());
    assert!(turn.get("provider").is_none());
    turn["provider"] = serde_json::json!("codex");
    assert!(source_fields(
        history.identity.project_id,
        history.identity.conversation_id,
        &history.identity,
        &header,
        &turn
    )
    .is_err());
}

#[test]
fn native_file_type_is_an_explicit_subset_of_the_human_workspace_domain() {
    let (_, mut native, _) = fixture();
    for (human, file, valid) in [
        (false, false, true),
        (true, false, true),
        (true, true, true),
        (false, true, false),
    ] {
        native.original.run.human_workspace = human;
        native.current.run.human_workspace = human;
        native.original.run.native_file_operation = file;
        native.current.run.native_file_operation = file;
        assert_eq!(
            valid_native_transition(&native.original, &native.current),
            valid,
            "human={human}, file={file}"
        );
    }
}
