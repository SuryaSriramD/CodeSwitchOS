use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ArchiveMigrationFreeze, ProtectedRequestRecord, RequestProvenance,
        TurnRecord, INDEXED_RECORD_FORMAT,
    },
    BlobRef, CommitInventory, InventoryAttribution, InventoryOwnership, ProjectionUpdate, Store,
};
use serde_json::json;

const KEY: [u8; 32] = [139; 32];
pub(in crate::ordinary_history) struct Fixture {
    pub(in crate::ordinary_history) dir: tempfile::TempDir,
    pub(in crate::ordinary_history) service: CoordinatorService,
    pub(in crate::ordinary_history) session: CoreSession,
    pub(in crate::ordinary_history) project: Uuid,
    pub(in crate::ordinary_history) blobs: BlobStore,
    pub(in crate::ordinary_history) provider_lock:
        Option<codeswitch_storage::RetainedApplicationLock>,
    database: std::path::PathBuf,
}
impl Fixture {
    pub(in crate::ordinary_history) fn new() -> Self {
        Self::build(false)
    }
    pub(in crate::ordinary_history) fn provider_ready() -> Self {
        Self::build(true)
    }
    fn build(provider: bool) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let database = dir
            .path()
            .join(if provider { "projects.db" } else { "store.db" });
        let (service, session, provider_lock) = if provider {
            let (service, session, lock) =
                crate::connections::current::tests::fixture_service(dir.path(), &KEY);
            (service, session, Some(lock))
        } else {
            let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
            let session = service.begin_execution_lifecycle().unwrap();
            (service, session, None)
        };
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        crate::admission::initialization::initialize_fixture(&service, &session);
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Exact archive read fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        Self {
            dir,
            service,
            session,
            project,
            blobs,
            provider_lock,
            database,
        }
    }
    fn freeze(&self) -> ArchiveMigrationFreeze {
        let gate = self.service.store.dispatch_guard().unwrap();
        self.service
            .store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap()
    }
    pub(in crate::ordinary_history) fn corrupt(&self, sql: &str) {
        let c = rusqlite::Connection::open(&self.database).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "8b".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
    // The pure native classifier is deliberately a test stub. This fixture
    // tests mode observation, never production activation readiness or owners.
    pub(in crate::ordinary_history) fn activate_empty(
        &self,
    ) -> (
        Uuid,
        Uuid,
        codeswitch_storage::ordinary_archive::ArchiveNativeSession,
    ) {
        let freeze = self.freeze();
        let owner = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let registry =
            json!({"revision":1,"limit":3,"order":0,"last_project":null,"runs":{},"projects":{}});
        let registry_sha256 = format!(
            "{:x}",
            <sha2::Sha256 as sha2::Digest>::digest(serde_json::to_vec(&registry).unwrap())
        );
        self.service
            .store
            .commit_with_inventory(
                "project.activity.commit-head.v1",
                0,
                "read-fixture-activity",
                &json!({"registryRevision":1,"registrySha256":registry_sha256,"eventCount":0}),
                &[],
                &[ProjectionUpdate {
                    key: "project.activity.registry.v1".into(),
                    expected_revision: 0,
                    value: registry,
                }],
                &[],
                &CommitInventory {
                    primary: owner.clone(),
                    command: owner.clone(),
                    companions: [("project.activity.registry.v1".into(), owner)].into(),
                    events: vec![],
                },
            )
            .unwrap();
        let gate = self.service.store.dispatch_guard().unwrap();
        while !self
            .service
            .store
            .archive_identity_migration_progress(&gate)
            .unwrap()
            .identity_scan_complete
        {
            self.service
                .store
                .step_archive_migration_identities(&gate)
                .unwrap();
        }
        assert!(self
            .service
            .store
            .prepare_next_archive_body_item(&gate)
            .unwrap()
            .is_none());
        while !self
            .service
            .store
            .archive_migration_source_validation_progress(&gate)
            .unwrap()
            .sources_complete
        {
            self.service
                .store
                .step_archive_migration_source_validation(&gate)
                .unwrap();
        }
        while !self
            .service
            .store
            .step_archive_blocker_accounting(&gate)
            .unwrap()
            .complete
        {}
        let writers = self
            .service
            .store
            .observe_direct_chat_writer_keys(&gate)
            .unwrap();
        let activity = self
            .service
            .store
            .authenticated_projection_from_latest_primary_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                "project.activity.registry.v1",
            )
            .unwrap();
        let mut scan = self
            .service
            .store
            .begin_archive_activation_scan(&gate, &writers, Some(&activity))
            .unwrap();
        while !self
            .service
            .store
            .step_archive_activation_scan(&gate, &mut scan)
            .unwrap()
            .complete
        {}
        let readiness = self
            .service
            .store
            .finish_archive_activation_scan(&gate, scan, &writers, Some(&activity))
            .unwrap();
        let native = self
            .service
            .store
            .activate_ordinary_archive(
                &gate,
                &readiness,
                &writers,
                Some(&activity),
                &[],
                |_, _, _, _| Ok(()),
            )
            .unwrap();
        let observation = self
            .service
            .store
            .read_archive_activation_with_dispatch(&gate)
            .unwrap()
            .unwrap();
        (freeze.manifest.epoch, observation.activation_id(), native)
    }
}
#[test]
fn mode_distinguishes_authenticated_legacy_frozen_and_activated() {
    let f = Fixture::new();
    assert_eq!(
        f.service.ordinary_history_mode(&f.session).unwrap(),
        OrdinaryHistoryMode::Legacy
    );
    let frozen = f.freeze();
    assert_eq!(
        f.service.ordinary_history_mode(&f.session).unwrap(),
        OrdinaryHistoryMode::Frozen {
            epoch: frozen.manifest.epoch,
            manifest_digest: frozen.manifest.digest().unwrap()
        }
    );
    let f = Fixture::new();
    let (epoch, activation_id, _native) = f.activate_empty();
    assert_eq!(
        f.service.ordinary_history_mode(&f.session).unwrap(),
        OrdinaryHistoryMode::Activated {
            epoch,
            activation_id
        }
    );
}
#[test]
fn retained_freeze_cannot_become_legacy_after_mutable_head_loss() {
    let f = Fixture::new();
    f.freeze();
    f.corrupt(
        "DELETE FROM projections WHERE projection_key='ordinary.archive.v1.migration-current'",
    );
    assert!(f.service.ordinary_history_mode(&f.session).is_err());
}
#[test]
fn format_only_activation_or_retained_activation_downgrade_is_not_a_mode() {
    let f = Fixture::new();
    f.corrupt("UPDATE storage_format_versions SET version=3 WHERE format='direct_chat_journal'");
    assert!(f.service.ordinary_history_mode(&f.session).is_err());
    let f = Fixture::new();
    f.activate_empty();
    f.corrupt("UPDATE storage_format_versions SET version=2 WHERE format='direct_chat_journal'");
    assert!(f.service.ordinary_history_mode(&f.session).is_err());
}
#[test]
fn unactivated_domain_working_and_complete_fold_remain_recovery_only() {
    let f = Fixture::new();
    for kind in [
        ArchiveDomainKind::Handoff,
        ArchiveDomainKind::SourceSettlement,
        ArchiveDomainKind::FailoverPolicy,
        ArchiveDomainKind::ParallelProposal,
    ] {
        assert!(matches!(
            f.service
                .ordinary_history_domain(&f.session, &f.blobs, f.project, kind, Uuid::new_v4())
                .unwrap(),
            ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::ArchiveUnavailable
            }
        ));
    }
    let conversation = Uuid::new_v4();
    let view = f
        .service
        .ordinary_history_working_view(&f.session, &f.blobs, f.project, conversation)
        .unwrap();
    assert!(matches!(
        view.active.unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
    assert!(view.active_request.is_none());
    assert!(matches!(
        view.content.unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
    let request = OrdinaryHistoryFoldRequest {
        project_id: f.project,
        conversation_id: conversation,
        max_turns: 10,
        max_bytes: 1024,
    };
    let value: ArchiveRecordRead<()> = f
        .service
        .ordinary_history_fold(
            &f.session,
            &f.blobs,
            &request,
            |_| panic!("unavailable header cannot initialize"),
            |_, _| panic!("unavailable history cannot reduce"),
        )
        .unwrap();
    assert!(matches!(
        value,
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable
        }
    ));
}
#[test]
fn unauthorized_project_and_old_core_are_refused_before_reading() {
    let f = Fixture::new();
    let foreign = Uuid::new_v4();
    assert!(matches!(
        f.service.ordinary_history_domain(
            &f.session,
            &f.blobs,
            foreign,
            ArchiveDomainKind::Handoff,
            Uuid::new_v4()
        ),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_working_view(&f.session, &f.blobs, foreign, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
    let request = OrdinaryHistoryFoldRequest {
        project_id: foreign,
        conversation_id: Uuid::new_v4(),
        max_turns: 10,
        max_bytes: 1024,
    };
    assert!(matches!(
        f.service
            .ordinary_history_fold(&f.session, &f.blobs, &request, |_| Ok(()), |_, _| Ok(())),
        Err(Error::Permission(_))
    ));
    f.service.begin_execution_lifecycle().unwrap();
    assert!(matches!(
        f.service.ordinary_history_mode(&f.session),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_working_view(&f.session, &f.blobs, f.project, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
}
#[test]
fn deleting_project_refuses_domain_working_and_complete_fold() {
    let f = Fixture::new();
    f.service
        .store
        .commit_with_inventory(
            &crate::project_lifecycle::project_lifecycle_key(f.project),
            0,
            "read-fixture-deleting",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(matches!(
        f.service.ordinary_history_domain(
            &f.session,
            &f.blobs,
            f.project,
            ArchiveDomainKind::FailoverPolicy,
            Uuid::new_v4()
        ),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service
            .ordinary_history_working_view(&f.session, &f.blobs, f.project, Uuid::new_v4()),
        Err(Error::Permission(_))
    ));
    let request = OrdinaryHistoryFoldRequest {
        project_id: f.project,
        conversation_id: Uuid::new_v4(),
        max_turns: 10,
        max_bytes: 1024,
    };
    assert!(matches!(
        f.service
            .ordinary_history_fold(&f.session, &f.blobs, &request, |_| Ok(()), |_, _| Ok(())),
        Err(Error::Permission(_))
    ));
}
fn exact(body: Vec<u8>) -> (RequestIdentity, ExactRequestRead) {
    let identity = RequestIdentity {
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        request_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    };
    let value = ExactRequestRead::Present {
        request: ProtectedRequestRecord {
            format: 1,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        },
        turn: TurnRecord {
            format: 1,
            identity: identity.clone(),
            body: BlobRef {
                hash: "b".repeat(64),
                size: body.len() as u64,
            },
        },
        body,
    };
    (identity, value)
}
#[test]
fn active_exact_read_mismatch_never_substitutes_another_original() {
    let (mut identity, value) = exact(b"{}".to_vec());
    identity.request_id = Uuid::new_v4();
    assert!(matches!(
        exact_identity(value, &identity),
        ExactRequestRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable
        }
    ));
}
#[test]
fn oversized_active_body_preserves_independent_active_identity() {
    let (identity, body) = exact(vec![b'x'; WORKING_BYTES]);
    let mut view = OrdinaryHistoryWorkingView {
        project_id: identity.project_id,
        conversation_id: identity.conversation_id,
        active: Ok(ArchiveRecordRead::Present(ArchiveActiveTurnView {
            record: ActiveTurnRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: identity.project_id,
                conversation_id: identity.conversation_id,
                identity: Some(identity.clone()),
            },
            revision: 2,
            epoch: Uuid::new_v4(),
            lifecycle_revision: 1,
        })),
        active_request: Some(Ok(body)),
        content: Err(invalid("independent missing body")),
    };
    bound_working_view(&mut view).unwrap();
    let Ok(ArchiveRecordRead::Present(active)) = view.active else {
        panic!()
    };
    assert_eq!(active.record.identity, Some(identity));
    assert!(matches!(
        view.active_request,
        Some(Err(Error::InvalidInput(_)))
    ));
}

impl Fixture {
    pub(in crate::ordinary_history) fn live_conversation(&self) -> (RequestIdentity, Uuid) {
        use codeswitch_storage::{
            ordinary_archive::{
                ArchiveDomainRecord, ArchiveProvider, ArchiveRecordChange, CatalogMetadata,
                IndexedConversationRecord, IndexedTurnRecord,
            },
            ProjectionGuard, RequestClaimInspection, RequestClaimSpec,
        };
        let (_, _, native) = self.activate_empty();
        let gate = self.service.store.dispatch_guard().unwrap();
        let intent = self
            .service
            .store
            .mint_native_archive_conversation_request(&gate, &native, self.project, Uuid::new_v4())
            .unwrap();
        let identity = RequestIdentity {
            request_id: intent.request_id(),
            project_id: self.project,
            conversation_id: intent.conversation_id(),
            turn_id: intent.turn_id(),
            descriptor_digest: "c".repeat(64),
        };
        let RequestClaimInspection::UnusedAtRoot { revision, .. } = self
            .service
            .store
            .inspect_request_claim(self.project, identity.request_id)
            .unwrap()
        else {
            panic!()
        };
        let spec = RequestClaimSpec {
            epoch: native.epoch(),
            expected_root_revision: revision,
            request_id: identity.request_id,
            project_id: self.project,
            conversation_id: identity.conversation_id,
            turn_id: identity.turn_id,
            descriptor_digest: identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: crate::project_lifecycle::project_lifecycle_key(self.project),
                expected_revision: 0,
            },
        };
        let original = ProtectedRequestRecord {
            format: 1,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        let domain = Uuid::new_v4();
        let changes = [
            ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: self.project,
                    conversation_id: identity.conversation_id,
                    body: self.blobs.put(br#"{"title":"exact header"}"#).unwrap(),
                    catalog: CatalogMetadata {
                        title: "exact header".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 1,
                        phase: None,
                        needs_attention: false,
                    },
                    last_turn_ordinal: 1,
                    first_turn: Some(identity.clone()),
                    closed_through_ordinal: 0,
                    redaction_generation: 1,
                },
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: self.blobs.put(br#"{"prompt":"exact turn"}"#).unwrap(),
                    ordinal: 1,
                    closed: false,
                },
            },
            ArchiveRecordChange::ActiveTurn {
                expected_revision: 0,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: self.project,
                    conversation_id: identity.conversation_id,
                    identity: Some(identity.clone()),
                },
            },
            ArchiveRecordChange::Domain {
                expected_revision: 0,
                record: ArchiveDomainRecord {
                    format: INDEXED_RECORD_FORMAT,
                    kind: ArchiveDomainKind::Handoff,
                    project_id: self.project,
                    id: domain,
                    body: self.blobs.put(br#"{"source":"exact domain"}"#).unwrap(),
                    legacy_source: None,
                },
            },
        ];
        assert!(matches!(
            self.service
                .store
                .publish_prepared_archive_request(
                    &gate,
                    &self.blobs,
                    intent,
                    &spec,
                    &original,
                    &changes,
                    &[]
                )
                .unwrap(),
            codeswitch_storage::RequestClaimCommit::Fresh { .. }
        ));
        (identity, domain)
    }
}
#[test]
fn actual_published_working_domain_and_complete_fold_read_exact_bodies() {
    let f = Fixture::new();
    let (identity, domain) = f.live_conversation();
    let view = f
        .service
        .ordinary_history_working_view(&f.session, &f.blobs, f.project, identity.conversation_id)
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity, Some(identity.clone()));
    assert!(matches!(
        view.active_request,
        Some(Ok(ExactRequestRead::Present { .. }))
    ));
    let ArchiveRecordRead::Present(content) = view.content.unwrap() else {
        panic!()
    };
    assert_eq!(content.latest.turn.unwrap().record.identity, identity);
    let ArchiveRecordRead::Present(value) = f
        .service
        .ordinary_history_domain(
            &f.session,
            &f.blobs,
            f.project,
            ArchiveDomainKind::Handoff,
            domain,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(value.body, br#"{"source":"exact domain"}"#);
    let request = OrdinaryHistoryFoldRequest {
        project_id: f.project,
        conversation_id: identity.conversation_id,
        max_turns: 4,
        max_bytes: 64 * 1024,
    };
    let ArchiveRecordRead::Present(value) = f
        .service
        .ordinary_history_fold(
            &f.session,
            &f.blobs,
            &request,
            |header| Ok((header.body.clone(), Vec::new())),
            |mut value, turn| {
                value.1.push(turn.body.clone());
                Ok(value)
            },
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(value.0, br#"{"title":"exact header"}"#);
    assert_eq!(value.1, vec![br#"{"prompt":"exact turn"}"#.to_vec()]);
}
#[test]
fn lost_header_does_not_erase_actual_active_identity_or_exact_active_body() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    f.corrupt(&format!(
        "DELETE FROM projections WHERE projection_key='ordinary.archive.v1.conversation.{}.{}'",
        f.project, identity.conversation_id
    ));
    let view = f
        .service
        .ordinary_history_working_view(&f.session, &f.blobs, f.project, identity.conversation_id)
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity, Some(identity));
    assert!(matches!(
        view.active_request,
        Some(Ok(ExactRequestRead::Present { .. }))
    ));
    assert!(matches!(
        view.content.unwrap(),
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable
        }
    ));
}

#[test]
fn exact_original_view_is_independent_of_missing_active_and_latest_discovery() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='ordinary.archive.v1.active.{}.{}'; DELETE FROM ordinary_archive_turns", f.project, identity.conversation_id));
    let ArchiveRecordRead::Present(view) = f
        .service
        .ordinary_history_original_view(
            &f.session,
            &f.blobs,
            f.project,
            identity.conversation_id,
            identity.request_id,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        view.conversation.record.conversation_id,
        identity.conversation_id
    );
    let ExactRequestRead::Present { request, turn, .. } = view.original else {
        panic!()
    };
    assert_eq!(request.identity, identity);
    assert_eq!(turn.identity, identity);
    let current = f
        .service
        .ordinary_history_working_view(&f.session, &f.blobs, f.project, identity.conversation_id)
        .unwrap();
    assert!(matches!(
        current.active.unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        current.content.unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}
#[test]
fn exact_original_view_refuses_unavailable_original_or_foreign_scope() {
    let f = Fixture::new();
    let (identity, _) = f.live_conversation();
    assert!(matches!(
        f.service
            .ordinary_history_original_view(
                &f.session,
                &f.blobs,
                f.project,
                identity.conversation_id,
                Uuid::new_v4()
            )
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        f.service.ordinary_history_original_view(
            &f.session,
            &f.blobs,
            Uuid::new_v4(),
            identity.conversation_id,
            identity.request_id
        ),
        Err(Error::Permission(_))
    ));
    assert!(matches!(
        f.service.ordinary_history_original_view(
            &f.session,
            &f.blobs,
            f.project,
            identity.conversation_id,
            Uuid::nil()
        ),
        Err(Error::InvalidInput(_))
    ));
}
