//! Authenticated local-consent fixtures; no native vault, beta or remote authority.
use super::*;
use crate::{
    connector_policy::{ConnectorPermission, ConnectorPolicyPayload, SignedConnectorPolicy},
    runtime_policy::tests::TRUST,
    service::projects::{OpenProjectRequest, ProjectOpenOperation},
};
use codeswitch_storage::Store;
use ed25519_dalek::{Signer, SigningKey};
struct Fixture {
    directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    source: ConsentSource,
    selection: GrantSelection,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("repo");
        git2::Repository::init(&root).unwrap();
        let service = Arc::new(CoordinatorService::with_runtime_policy_trust(
            Store::open(directory.path().join("state.db"), &[71; 32]).unwrap(),
            TRUST,
        ));
        let core = Arc::new(service.begin_execution_lifecycle().unwrap());
        let catalog = service.project_catalog(&core).unwrap();
        let opened = service
            .open_project(
                &core,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation: ProjectOpenOperation::Register {
                        name: "Local".into(),
                        root_path: root.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap();
        let source = ConsentSource::test_registered(&service, &core);
        let selection = GrantSelection {
            setup_original: source.record.request,
            project: opened.project_id,
            project_revision: opened.project_revision,
            working_copy_id: "original".into(),
            rights: vec![
                PublicationRight::DraftPullRequest,
                PublicationRight::NewBranch,
            ],
        };
        let f = Self {
            directory,
            service,
            source,
            selection,
        };
        f.policy(1, true);
        f
    }
    fn policy(&self, generation: u64, enabled: bool) {
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let payload = ConnectorPolicyPayload {
            schema: 1,
            generation,
            issued_at_ms: now - 1000,
            expires_at_ms: now + 3_600_000,
            reviewer: "Synthetic fixture".into(),
            reviewed_on: "2026-10-11".into(),
            source_references: vec!["https://example.invalid/connector-consent-fixture".into()],
            connections_enabled: enabled,
            permitted: [github::ENDPOINT, github::GIT_ENDPOINT]
                .into_iter()
                .map(|endpoint| ConnectorPermission {
                    adapter: github::ADAPTER.into(),
                    adapter_digest: github::adapter_digest(),
                    endpoint: endpoint.into(),
                })
                .collect(),
        };
        let mut bytes = b"CodeSwitchOS\0publisher-connector-policy\0v1\0".to_vec();
        bytes.extend(serde_json::to_vec(&payload).unwrap());
        let seed = [
            0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec,
            0x2c, 0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03,
            0x1c, 0xae, 0x7f, 0x60,
        ];
        let envelope = SignedConnectorPolicy {
            key_id: "synthetic-rfc8032-test-only".into(),
            payload,
            signature_hex: SigningKey::from_bytes(&seed)
                .sign(&bytes)
                .to_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        };
        self.service
            .install_connector_policy(Uuid::new_v4(), &serde_json::to_vec(&envelope).unwrap())
            .unwrap();
    }
    fn preview(&self) -> GrantOwner {
        NativeGrantAllocation::new(self.selection.clone())
            .unwrap()
            .preview(self.source.test_copy())
            .unwrap()
    }
    fn sql(&self) -> rusqlite::Connection {
        let sql = rusqlite::Connection::open(self.directory.path().join("state.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.sql().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections WHERE projection_key LIKE 'project.github.publish.grant.v1.%')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn exact_preview_then_one_commit_preserves_original_recovery_without_remote_authority() {
    let f = Fixture::new();
    let before = f.counts();
    let mut owner = f.preview();
    assert_eq!(f.counts(), before);
    assert!(!owner.inspect_original().unwrap());
    let preview = owner.preview();
    assert_eq!(preview.owner, "org");
    assert_eq!(preview.repository, "repo");
    assert_eq!(preview.working_copy.working_copy_id, "original");
    owner
        .prepare_approval(&preview.digest)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(owner.preview().state, GrantState::Approved);
    let after = f.counts();
    assert!(after.0 > before.0);
    assert_eq!(after.1, before.1);
    assert_eq!(after.2, 1);
    assert!(owner.inspect_original().unwrap());
    assert!(owner.prepare_approval(&preview.digest).is_err());
    assert_eq!(f.counts(), after);
    let saved = serde_json::to_string(&owner.record).unwrap();
    assert!(!saved.contains("token"));
    assert!(!saved.contains("remoteCatalog"));
}
#[test]
fn dropped_approval_is_spent_and_holds_actual_core_gate_until_dropped() {
    let f = Fixture::new();
    let mut owner = f.preview();
    let digest = owner.preview().digest;
    let before = f.counts();
    let submission = owner.prepare_approval(&digest).unwrap();
    let service = Arc::clone(&f.service);
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        send.send(service.begin_execution_lifecycle().is_ok())
            .unwrap()
    });
    assert!(receive.recv_timeout(Duration::from_millis(100)).is_err());
    drop(submission);
    assert!(receive.recv_timeout(Duration::from_secs(5)).unwrap());
    worker.join().unwrap();
    assert_eq!(owner.preview().state, GrantState::RecoveryRequired);
    assert!(owner.prepare_approval(&digest).is_err());
    assert!(owner.inspect_original().is_err());
    assert_eq!(f.counts().2, before.2);
}
#[test]
fn concurrent_previews_cannot_silently_expand_same_connection_grant() {
    let f = Fixture::new();
    let mut a = f.preview();
    let mut b = f.preview();
    let da = a.preview().digest;
    let db = b.preview().digest;
    a.prepare_approval(&da).unwrap().commit().unwrap();
    let before = f.counts();
    assert!(b.prepare_approval(&db).is_err());
    assert!(b.inspect_original().is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn stop_wrong_digest_policy_replacement_and_core_replacement_refuse_without_consent_write() {
    for mode in 0..4 {
        let f = Fixture::new();
        let mut owner = f.preview();
        let mut digest = owner.preview().digest;
        match mode {
            0 => owner.original.stop.stop(),
            1 => digest = "0".repeat(64),
            2 => f.policy(2, false),
            _ => {
                f.service.begin_execution_lifecycle().unwrap();
            }
        }
        let before = f.counts();
        assert!(owner.prepare_approval(&digest).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn exact_original_read_rejects_missing_authenticated_command_without_retry() {
    let f = Fixture::new();
    let mut owner = f.preview();
    let digest = owner.preview().digest;
    owner.prepare_approval(&digest).unwrap().commit().unwrap();
    let sql = f.sql();
    sql.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        sql.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [command(&owner.record)]
        )
        .unwrap(),
        1
    );
    drop(sql);
    let before = f.counts();
    assert!(owner.inspect_original().is_err());
    assert!(owner.prepare_approval(&digest).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn renderer_cannot_nominate_original_policy_endpoint_or_read_profile_rights() {
    let f = Fixture::new();
    for rights in [
        vec![],
        vec![
            PublicationRight::NewBranch,
            PublicationRight::DraftPullRequest,
        ],
        vec![
            PublicationRight::DraftPullRequest,
            PublicationRight::DraftPullRequest,
        ],
    ] {
        let mut selection = f.selection.clone();
        selection.rights = rights;
        assert!(NativeGrantAllocation::new(selection).is_err());
    }
    let request = serde_json::json!({"setupOriginal":f.selection.setup_original,"project":f.selection.project,"projectRevision":f.selection.project_revision,"workingCopyId":"original","rights":["draftPullRequest"],"original":Uuid::new_v4()});
    assert!(serde_json::from_value::<GrantSelection>(request).is_err());
    let request = serde_json::json!({"setupOriginal":f.selection.setup_original,"project":f.selection.project,"projectRevision":f.selection.project_revision,"workingCopyId":"original","rights":["files"]});
    assert!(serde_json::from_value::<GrantSelection>(request).is_err());
}

#[test]
fn revocation_is_a_separate_one_attempt_generation_and_survives_policy_disable() {
    let f = Fixture::new();
    let mut owner = f.preview();
    owner
        .prepare_approval(&owner.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let approval = owner.record.clone();
    f.policy(2, false);
    owner.prepare_revocation().unwrap().commit().unwrap();
    assert!(owner.original.stop.stopped());
    assert_eq!(owner.preview().state, GrantState::Revoked);
    assert!(owner.inspect_original().unwrap());
    assert!(owner.inspect_revocation().unwrap());
    let gate = f.service.store.dispatch_guard().unwrap();
    let current = latest(&f.service, &gate, approval.project, approval.connection)
        .unwrap()
        .unwrap();
    assert!(current.revoked);
    assert_eq!(current.generation, approval.generation + 1);
    assert_eq!(current.previous_digest, Some(digest(&approval).unwrap()));
    drop(gate);
    let before = f.counts();
    assert!(owner.prepare_revocation().is_err());
    assert!(owner.prepare_approval(&owner.preview().digest).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn revocation_cannot_claim_unwritten_approval_or_rebind_replaced_core() {
    for replaced in [false, true] {
        let f = Fixture::new();
        let mut owner = f.preview();
        if replaced {
            owner
                .prepare_approval(&owner.preview().digest)
                .unwrap()
                .commit()
                .unwrap();
            f.service.begin_execution_lifecycle().unwrap();
        }
        let before = f.counts();
        assert!(owner.prepare_revocation().is_err());
        assert!(owner.original.stop.stopped());
        assert!(owner.prepare_revocation().is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn dropped_revocation_stays_spent_and_never_restores_live_consent() {
    let f = Fixture::new();
    let mut owner = f.preview();
    owner
        .prepare_approval(&owner.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let before = f.counts();
    drop(owner.prepare_revocation().unwrap());
    assert!(owner.original.stop.stopped());
    assert!(owner.prepare_revocation().is_err());
    assert!(owner.inspect_revocation().is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn revocation_requires_original_private_registration_and_consent_witnesses() {
    for registration in [false, true] {
        let f = Fixture::new();
        let mut owner = f.preview();
        let preview = owner.preview();
        owner
            .prepare_approval(&preview.digest)
            .unwrap()
            .commit()
            .unwrap();
        let original = if registration {
            format!(
                "external-github-publication-setup:v1:{}:record:2",
                owner.record.setup_original
            )
        } else {
            command(&owner.record)
        };
        let sql = f.sql();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        let value:String=sql.query_row("SELECT projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[original],|r|r.get(0)).unwrap();
        let footprint = serde_json::from_str::<serde_json::Value>(&value).unwrap()["footprint"]
            ["command"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [footprint])
                .unwrap(),
            1
        );
        drop(sql);
        let before = f.counts();
        assert!(owner.prepare_revocation().is_err());
        assert!(owner.original.stop.stopped());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn negative_revocation_honors_deletion_and_changed_active_lifecycle() {
    use crate::project_lifecycle::{
        project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState,
    };
    for state in [
        ProjectLifecycleState::Active,
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        let f = Fixture::new();
        let mut owner = f.preview();
        let preview = owner.preview();
        owner
            .prepare_approval(&preview.digest)
            .unwrap()
            .commit()
            .unwrap();
        let project = owner.record.project;
        let gate = f.service.store.dispatch_guard().unwrap();
        f.service
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &project_lifecycle_key(project),
                0,
                &Uuid::new_v4().to_string(),
                &serde_json::to_value(ProjectLifecycle {
                    schema_version: 1,
                    project_id: project,
                    generation: 1,
                    state,
                })
                .unwrap(),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        drop(gate);
        let before = f.counts();
        assert!(owner.prepare_revocation().is_err());
        assert!(owner.original.stop.stopped());
        assert_eq!(f.counts(), before);
    }
}
