//! Joined preparation custody only. The actual archive fixture's activation
//! callback is synthetic; these tests run no provider/copy/writer/publication.
use super::{store_fixture::Fixture, *};
use crate::direct_chat::preparation::{
    archive, PrepareRequest, PreparedIntents, PreparedMessage, SubmitRequest,
};
use codeswitch_orchestrator::{
    connections::{ConnectionCommand, ConnectionOperation},
    Actor,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};
use codeswitch_storage::ordinary_archive::ArchiveRecordRead;

struct Case {
    backend: Backend,
    files: tempfile::TempDir,
    identity: RequestIdentity,
    lifecycle: Arc<Lifecycle>,
}
impl Case {
    fn new() -> Self {
        Self::from_fixture(Fixture::with_provider_current())
    }
    fn from_fixture(f: Fixture) -> Self {
        let identity = f.identity.clone();
        let (backend, files) = f.into_backend();
        Self {
            backend,
            files,
            identity,
            lifecycle: Arc::default(),
        }
    }
    fn owner(&self) -> Backend {
        Backend {
            service: Arc::clone(&self.backend.service),
            session: Arc::clone(&self.backend.session),
            blobs: Arc::clone(&self.backend.blobs),
            workspace_root: self.backend.workspace_root.clone(),
            _application_lock: self.backend._application_lock.try_clone().unwrap(),
        }
    }
    fn request(&self, existing: bool) -> PrepareRequest {
        PrepareRequest {
            project_id: self.identity.project_id.to_string(),
            conversation_id: existing.then(|| self.identity.conversation_id.to_string()),
            prompt: "Only native preparation".into(),
            provider: ChatProvider::Codex,
            parallel_enabled: false,
            working_copy_id: Some("original".into()),
            selected_skill: None,
            recall: None,
            settings: None,
        }
    }
    fn prepare(
        &self,
        registry: &mut PreparedIntents,
        existing: bool,
        at: Instant,
    ) -> PreparedMessage {
        archive::prepare_at(
            registry,
            self.owner(),
            Arc::clone(&self.lifecycle),
            self.request(existing),
            at,
        )
        .unwrap()
    }
    fn db(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(self.files.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        c
    }
    fn counts(&self) -> (u64, u64, u64, u64) {
        self.db().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections),(SELECT count(*) FROM request_claim_nodes)",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
    }
    fn connect(&self, fingerprint: char, version: &str) {
        let observation = ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some(version.into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some(fingerprint.to_string().repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic saved observation, no provider launched".into(),
        };
        self.backend
            .service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: self.backend.service.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: ProviderKind::Codex,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: version.into(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
    }
    fn disconnect(&self) {
        self.backend
            .service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: self.backend.service.connections().unwrap().revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Disconnect {
                        provider: ProviderKind::Codex,
                    },
                },
                None,
            )
            .unwrap();
    }
}
fn submit(prepared: &PreparedMessage) -> SubmitRequest {
    SubmitRequest {
        intent_id: prepared.intent_id.clone(),
        input: prepared.input.clone(),
    }
}

#[test]
fn archive_preparation_mints_exact_native_ids_retains_original_owners_and_writes_nothing() {
    let c = Case::new();
    let before = c.counts();
    let at = Instant::now();
    let mut registry = PreparedIntents::default();
    let prepared = c.prepare(&mut registry, false, at);
    assert!(prepared.input.conversation_id.is_none());
    assert_ne!(prepared.input.command_id, c.identity.request_id.to_string());
    let consumed = archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
        .unwrap()
        .unwrap();
    assert_eq!(consumed.input().command_id, prepared.input.command_id);
    assert_ne!(consumed.conversation_id(), c.identity.conversation_id);
    let expected_conversation = consumed.conversation_id();
    let expected_turn = consumed.turn_id();
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
            .unwrap()
            .is_none()
    );
    let (owner, input, native) = archive::take_at(consumed, &c.backend, at).unwrap();
    assert!(Arc::ptr_eq(&owner.service, &c.backend.service));
    assert!(Arc::ptr_eq(&owner.session, &c.backend.session));
    assert!(Arc::ptr_eq(&owner.blobs, &c.backend.blobs));
    assert_eq!(input.command_id, native.request_id().to_string());
    assert_eq!(native.conversation_id(), expected_conversation);
    assert_eq!(native.turn_id(), expected_turn);
    assert_eq!(native.project_id(), c.identity.project_id);
    assert_eq!(c.counts(), before);
    assert!(matches!(
        c.backend
            .service
            .ordinary_history_request_identity(
                &c.backend.session,
                native.project_id(),
                native.request_id()
            )
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}

#[test]
fn every_renderer_input_change_refuses_without_consuming_the_exact_original() {
    let c = Case::new();
    let at = Instant::now();
    for field in 0..10 {
        let mut registry = PreparedIntents::default();
        let prepared = c.prepare(&mut registry, false, at);
        let mut changed = submit(&prepared);
        match field {
            0 => changed.input.project_id = Uuid::new_v4().to_string(),
            1 => changed.input.conversation_id = Some(Uuid::new_v4().to_string()),
            2 => changed.input.command_id = Uuid::new_v4().to_string(),
            3 => changed.input.prompt.push('!'),
            4 => changed.input.provider = ChatProvider::Claude,
            5 => changed.input.parallel_enabled = true,
            6 => changed.input.working_copy_id = None,
            7 => changed.input.settings = Some(ModelSettings::default()),
            8 => changed.input.selected_skill = Some(serde_json::from_value(serde_json::json!({"namespace":"project","name":"Instructions","version":"1","bundleHash":"a".repeat(64)})).unwrap()),
            _ => changed.input.recall = Some(codeswitch_orchestrator::recall::RecallSelection { max_bytes:8192, items:vec![] }),
        }
        assert!(archive::consume_at(&mut registry, &c.backend, &changed, at).is_err());
        assert!(
            archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn capacity_expiry_restart_and_lost_consumption_cannot_reconstruct_native_preparation() {
    let c = Case::new();
    let at = Instant::now();
    let mut registry = PreparedIntents::default();
    let first = c.prepare(&mut registry, false, at);
    for _ in 1..64 {
        c.prepare(&mut registry, false, at);
    }
    assert!(archive::prepare_at(
        &mut registry,
        c.owner(),
        Arc::clone(&c.lifecycle),
        c.request(false),
        at
    )
    .is_err());
    assert!(archive::consume_at(
        &mut PreparedIntents::default(),
        &c.backend,
        &submit(&first),
        at
    )
    .unwrap()
    .is_none());
    let expired = at + Duration::from_secs(300);
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&first), expired)
            .unwrap()
            .is_none()
    );
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&first), at)
            .unwrap()
            .is_none()
    );
    let next = c.prepare(&mut registry, false, expired);
    drop(
        archive::consume_at(&mut registry, &c.backend, &submit(&next), expired)
            .unwrap()
            .unwrap(),
    );
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&next), expired)
            .unwrap()
            .is_none()
    );
    assert!(archive::recover_original(&c.backend, &submit(&next)).is_err());
}

#[test]
fn opposite_mode_consumer_never_unwraps_a_foreign_preparation() {
    let c = Case::new();
    let at = Instant::now();
    let epoch = (c.backend.session.instance(), c.backend.session.generation());
    let mut registry = PreparedIntents::default();
    let archived = c.prepare(&mut registry, false, at);
    assert!(
        archive::consume_legacy_at(&mut registry, &submit(&archived), epoch, at)
            .unwrap()
            .is_none()
    );
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&archived), at)
            .unwrap()
            .is_none()
    );
    let legacy = archive::prepare_legacy_at(&mut registry, c.request(false), epoch, at).unwrap();
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&legacy), at)
            .unwrap()
            .is_none()
    );
    assert!(
        archive::consume_legacy_at(&mut registry, &submit(&legacy), epoch, at)
            .unwrap()
            .is_none()
    );
}

#[test]
fn different_blob_or_service_owner_cannot_take_a_prepared_request_even_on_same_files() {
    let c = Case::new();
    let at = Instant::now();
    for replace_service in [false, true] {
        let mut registry = PreparedIntents::default();
        let prepared = c.prepare(&mut registry, false, at);
        let mut other = c.owner();
        if replace_service {
            other.service = Arc::new(CoordinatorService::new(
                Store::open(c.files.path().join("projects.db"), &[71; 32]).unwrap(),
            ));
        } else {
            other.blobs = Arc::new(
                codeswitch_storage::BlobStore::open(c.files.path().join("blobs"), &[71; 32])
                    .unwrap(),
            );
        }
        assert!(
            archive::consume_at(&mut registry, &other, &submit(&prepared), at)
                .unwrap()
                .is_none()
        );
        assert!(
            archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn original_core_lifecycle_closing_and_mode_changes_remove_unsubmitted_authority() {
    for changed in 0..4 {
        let c = Case::new();
        let at = Instant::now();
        let mut registry = PreparedIntents::default();
        let prepared = c.prepare(&mut registry, false, at);
        match changed {
            0 => {
                let _ = c.backend.service.begin_execution_lifecycle().unwrap();
            }
            1 => c.lifecycle.closing.store(true, Ordering::SeqCst),
            2 => {
                c.db().execute("UPDATE storage_format_versions SET version=2 WHERE format='direct_chat_journal'",[]).unwrap();
            }
            _ => {
                let store = Store::open(c.files.path().join("projects.db"), &[71; 32]).unwrap();
                store.commit_with_inventory(&codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(c.identity.project_id),0,&Uuid::new_v4().to_string(),&serde_json::json!({"schema_version":1,"project_id":c.identity.project_id,"generation":1,"state":"deleting"}),&[],&[],&[],&codeswitch_storage::CommitInventory::project(&c.identity.project_id.to_string(),0)).unwrap();
            }
        }
        assert!(
            archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                .unwrap()
                .is_none()
        );
        assert!(
            archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn saved_disconnect_account_or_runtime_change_is_a_negative_fence_before_and_after_consume() {
    for change in 0..4 {
        let c = Case::new();
        c.connect('a', "synthetic-runtime-1");
        let at = Instant::now();
        let mut registry = PreparedIntents::default();
        let prepared = c.prepare(&mut registry, false, at);
        let consumed = (change == 3).then(|| {
            archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                .unwrap()
                .unwrap()
        });
        match change {
            0 | 3 => c.disconnect(),
            1 => c.connect('b', "synthetic-runtime-1"),
            _ => c.connect('a', "synthetic-runtime-2"),
        }
        if let Some(consumed) = consumed {
            assert!(archive::take_at(consumed, &c.backend, at).is_err());
        } else {
            assert!(
                archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
                    .unwrap()
                    .is_none()
            );
        }
        if change == 0 {
            assert!(archive::prepare_at(
                &mut registry,
                c.owner(),
                Arc::clone(&c.lifecycle),
                c.request(false),
                at
            )
            .is_err());
        }
    }
}

#[test]
fn selected_header_is_exact_and_held_owner_never_becomes_settled_from_preparation() {
    let c = Case::new();
    let at = Instant::now();
    let mut registry = PreparedIntents::default();
    let prepared = c.prepare(&mut registry, true, at);
    let consumed = archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
        .unwrap()
        .unwrap();
    assert_eq!(consumed.conversation_id(), c.identity.conversation_id);
    let original = c
        .backend
        .service
        .ordinary_history_working_view(
            &c.backend.session,
            &c.backend.blobs,
            c.identity.project_id,
            c.identity.conversation_id,
        )
        .unwrap();
    let Ok(ArchiveRecordRead::Present(active)) = original.active else {
        panic!("held original disappeared")
    };
    assert_eq!(active.record.identity, Some(c.identity.clone()));
    drop(consumed);
    let mut wrong = c.request(true);
    wrong.provider = ChatProvider::Claude;
    assert!(archive::prepare_at(
        &mut registry,
        c.owner(),
        Arc::clone(&c.lifecycle),
        wrong,
        at
    )
    .is_err());
    let prepared = c.prepare(&mut registry, true, at);
    assert_eq!(
        c.db()
            .execute(
                "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
                [codeswitch_storage::ordinary_archive::conversation_key(
                    c.identity.project_id,
                    c.identity.conversation_id,
                )],
            )
            .unwrap(),
        1
    );
    assert!(
        archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
            .unwrap()
            .is_none()
    );
}

#[test]
fn final_take_rechecks_ttl_and_recovery_requires_protected_original_not_a_blank_selection() {
    let f = Fixture::with_provider_current();
    f.remove_original_body();
    let c = Case::from_fixture(f);
    let at = Instant::now();
    let mut registry = PreparedIntents::default();
    let prepared = c.prepare(&mut registry, false, at);
    let consumed = archive::consume_at(&mut registry, &c.backend, &submit(&prepared), at)
        .unwrap()
        .unwrap();
    assert!(archive::take_at(consumed, &c.backend, at + Duration::from_secs(300)).is_err());
    assert!(archive::recover_original(&c.backend, &submit(&prepared)).is_err());
    let mut historical = submit(&prepared);
    historical.input.command_id = c.identity.request_id.to_string();
    let value =
        serde_json::to_value(archive::recover_original(&c.backend, &historical).unwrap()).unwrap();
    assert_eq!(value["viewState"]["active"]["state"], "held");
    assert_eq!(value["viewState"]["requested"]["state"], "recoveryRequired");
    assert_eq!(
        value["viewState"]["requested"]["turnId"],
        serde_json::json!(c.identity.turn_id)
    );
}

#[test]
fn simultaneous_archive_consumers_have_only_one_retained_native_owner() {
    let c = Case::new();
    let at = Instant::now();
    let mut registry = PreparedIntents::default();
    let prepared = c.prepare(&mut registry, false, at);
    let registry = Arc::new(Mutex::new(registry));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let registry = Arc::clone(&registry);
            let current = c.owner();
            let request = submit(&prepared);
            std::thread::spawn(move || {
                usize::from(
                    archive::consume_at(&mut registry.lock().unwrap(), &current, &request, at)
                        .unwrap()
                        .is_some(),
                )
            })
        })
        .collect();
    assert_eq!(
        handles
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum::<usize>(),
        1
    );
}
