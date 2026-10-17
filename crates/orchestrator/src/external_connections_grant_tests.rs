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
            .open_project_fixture(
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
            rights: vec![ReadRight::Files, ReadRight::Issues],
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
            permitted: vec![ConnectorPermission {
                adapter: github::ADAPTER.into(),
                adapter_digest: github::adapter_digest(),
                endpoint: github::ENDPOINT.into(),
            }],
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
        self.sql().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections WHERE projection_key LIKE 'project.external.grant.v1.%')",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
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
fn renderer_cannot_nominate_original_policy_endpoint_or_write_rights() {
    let f = Fixture::new();
    for rights in [
        vec![],
        vec![ReadRight::Issues, ReadRight::Files],
        vec![ReadRight::Files, ReadRight::Files],
    ] {
        let mut selection = f.selection.clone();
        selection.rights = rights;
        assert!(NativeGrantAllocation::new(selection).is_err());
    }
    let request = serde_json::json!({"setupOriginal":f.selection.setup_original,"project":f.selection.project,"projectRevision":f.selection.project_revision,"workingCopyId":"original","rights":["files"],"original":Uuid::new_v4()});
    assert!(serde_json::from_value::<GrantSelection>(request).is_err());
}

fn approved_broker_source(f: &Fixture) -> BrokerSource {
    let mut owner = f.preview();
    let preview = owner.preview();
    owner
        .prepare_approval(&preview.digest)
        .unwrap()
        .commit()
        .unwrap();
    owner.into_broker_source().unwrap()
}
fn original_action(source: &BrokerSource) -> super::super::broker_journal::ActionJournal {
    original_action_for(source, Uuid::new_v4())
}
fn original_action_for(
    source: &BrokerSource,
    original: Uuid,
) -> super::super::broker_journal::ActionJournal {
    use super::super::broker_journal::{self as journal, Binding};
    let gate = source.service.store.dispatch_guard().unwrap();
    let catalog=journal::retain_catalog(source,&gate,br#"{"tools":[{"name":"issue_read","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true},"future":{"keep":1}}]}"#).unwrap();
    let arguments = source
        .tool_arguments(
            "issue_read",
            &serde_json::json!({"method":"get","issue_number":1}),
        )
        .unwrap();
    let binding = Binding {
        project: source.project(),
        session: Uuid::new_v4(),
        setup: source.setup_original(),
        approval: source.approval_original(),
        account: source.account().clone(),
        consent_digest: source.consent_digest().unwrap(),
        catalog_digest: catalog.digest,
        tool: "issue_read".into(),
        arguments,
    };
    let mut original =
        journal::ActionJournal::new(original, binding, source.current(&gate).unwrap());
    original.write(&source.service, &gate).unwrap();
    original
}
#[test]
fn broker_durable_stages_recover_original_without_another_write() {
    use super::super::{broker::ActionPhase, broker_journal as journal};
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut original = original_action(&source);
    let gate = source.service.store.dispatch_guard().unwrap();
    let id = original.record().original;
    assert!(original.write(&source.service, &gate).is_err());
    assert_eq!(
        journal::read(&source.service, &gate, source.project(), id)
            .unwrap()
            .phase,
        ActionPhase::Prepared
    );
    original
        .claim(&source, &gate, serde_json::json!(42), "a".repeat(64))
        .unwrap();
    assert!(original
        .claim(&source, &gate, serde_json::json!(43), "b".repeat(64))
        .is_err());
    original
        .finish(
            &source,
            &gate,
            ActionPhase::Completed,
            Some(serde_json::json!({"content":[]})),
            None,
        )
        .unwrap();
    assert_eq!(
        journal::read(&source.service, &gate, source.project(), id)
            .unwrap()
            .phase,
        ActionPhase::Completed
    );
    assert!(journal::read(&source.service, &gate, Uuid::new_v4(), id).is_err());
    assert!(original
        .finish(&source, &gate, ActionPhase::Completed, None, None)
        .is_err());
}
#[test]
fn broker_catalog_identity_keeps_account_and_unknown_tool_fields() {
    use super::super::broker_journal as journal;
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let gate = source.service.store.dispatch_guard().unwrap();
    let a = journal::retain_catalog(
        &source,
        &gate,
        br#"{"tools":[{"name":"issue_read","inputSchema":{},"future":"a"}]}"#,
    )
    .unwrap();
    let same = journal::retain_catalog(
        &source,
        &gate,
        br#"{"tools":[{"future":"a","inputSchema":{},"name":"issue_read"}]}"#,
    )
    .unwrap();
    let b = journal::retain_catalog(
        &source,
        &gate,
        br#"{"tools":[{"name":"issue_read","inputSchema":{},"future":"b"}]}"#,
    )
    .unwrap();
    assert_eq!(a.digest, same.digest);
    assert_ne!(a.digest, b.digest);
    journal::verify_catalog(&source, &gate, &a).unwrap();
    assert!(
        journal::retain_catalog(&source, &gate, br#"{"tools":[],"nextCursor":"more"}"#).is_err()
    );
}
#[test]
fn broker_queued_policy_revocation_and_grant_stop_prevent_claim() {
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut original = original_action(&source);
    f.policy(2, false);
    let gate = source.service.store.dispatch_guard().unwrap();
    assert!(original
        .claim(&source, &gate, serde_json::json!(1), "c".repeat(64))
        .is_err());
    assert_eq!(original.record().stage, 1);
    drop(gate);
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut original = original_action(&source);
    source.stop.stop();
    let gate = source.service.store.dispatch_guard().unwrap();
    assert!(original
        .claim(&source, &gate, serde_json::json!(1), "c".repeat(64))
        .is_err());
    assert_eq!(original.record().stage, 1);
}
#[test]
fn broker_history_pages_beyond_live_resource_bound_and_survives_new_core() {
    use super::super::{broker::ActionPhase, broker_journal as journal};
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut identities = Vec::new();
    for _ in 0..20 {
        let mut original = original_action(&source);
        let gate = source.service.store.dispatch_guard().unwrap();
        identities.push(original.record().original);
        original
            .claim(&source, &gate, serde_json::json!(1), "d".repeat(64))
            .unwrap();
        original
            .finish(
                &source,
                &gate,
                ActionPhase::Completed,
                Some(serde_json::json!({"content":[]})),
                None,
            )
            .unwrap();
    }
    let core = source.service.begin_execution_lifecycle().unwrap();
    let first = source
        .service
        .external_action_history(&core, source.project(), None, None, 8)
        .unwrap();
    assert_eq!(first.actions.len(), 8);
    assert!(first.has_more);
    let second = source
        .service
        .external_action_history(
            &core,
            source.project(),
            first.after.as_deref(),
            first.upper_bound.as_deref(),
            128,
        )
        .unwrap();
    assert_eq!(second.actions.len(), 12);
    assert!(!second.has_more);
    for id in identities {
        assert_eq!(
            source
                .service
                .inspect_external_action(&core, source.project(), id)
                .unwrap()
                .phase,
            ActionPhase::Completed
        );
    }
    let gate = source.service.store.dispatch_guard().unwrap();
    assert!(source.current(&gate).is_err());
    let _ = journal::read(
        &source.service,
        &gate,
        source.project(),
        first.actions[0].original,
    )
    .unwrap();
}

#[test]
fn broker_missing_original_protected_command_or_footprint_blocks_claim_and_read() {
    use super::super::broker_journal as journal;
    for mode in 0..3 {
        let f = Fixture::new();
        let source = approved_broker_source(&f);
        let mut original = original_action(&source);
        let id = original.record().original;
        let command = format!("external-action:v1:{id}:stage:1");
        let sql = f.sql();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        let remove = if mode == 0 {
            command.clone()
        } else {
            let(protected,value):(String,String)=sql.query_row("SELECT command_id,projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[&command],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            if mode == 1 {
                protected
            } else {
                serde_json::from_str::<serde_json::Value>(&value).unwrap()["footprint"]["command"]
                    .as_str()
                    .unwrap()
                    .into()
            }
        };
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [remove])
                .unwrap(),
            1
        );
        drop(sql);
        let before = f.counts();
        let gate = source.service.store.dispatch_guard().unwrap();
        assert!(journal::read(&source.service, &gate, source.project(), id).is_err());
        assert!(original
            .claim(&source, &gate, serde_json::json!(4), "e".repeat(64))
            .is_err());
        assert!(original.write(&source.service, &gate).is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn broker_rejected_before_dispatch_original_survives_serialization_and_restart() {
    use super::super::{
        broker::{ActionPhase, BrokerFailure},
        broker_journal as journal,
    };
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut original = original_action(&source);
    let id = original.record().original;
    let gate = source.service.store.dispatch_guard().unwrap();
    original
        .finish(
            &source,
            &gate,
            ActionPhase::StoppedBeforeDispatch,
            None,
            Some(BrokerFailure::Stopped),
        )
        .unwrap();
    let stored = journal::read(&source.service, &gate, source.project(), id).unwrap();
    assert_eq!(stored.stage, 3);
    assert_eq!(stored.phase, ActionPhase::StoppedBeforeDispatch);
    assert!(stored.request_id.is_none());
    assert!(stored.wire_digest.is_none());
    drop(gate);
    let core = source.service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        source
            .service
            .inspect_external_action(&core, source.project(), id)
            .unwrap()
            .phase,
        ActionPhase::StoppedBeforeDispatch
    );
}

#[test]
fn broker_revocation_signals_same_inflight_control_without_waiting_for_store() {
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let allocation = super::super::broker::NativeBrokerAllocation::new();
    let broker = allocation.stop_handle();
    source.link_stop(broker.clone()).unwrap();
    let gate = source.service.store.dispatch_guard().unwrap();
    let stop = source.stop.clone();
    let (send, receive) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        stop.stop();
        send.send(()).unwrap();
    });
    receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    assert!(broker.stopped());
    drop(gate);
    handle.join().unwrap();
}

#[test]
fn broker_admission_acknowledges_only_a_durable_original_and_lost_reply_never_requeues() {
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    super::super::broker::test_durable_admission(&source);
}

#[test]
fn broker_activation_is_bound_to_the_exact_native_session_allocation() {
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    super::super::broker::test_activation_identity(&source);
}

#[test]
fn broker_history_publication_is_exact_current_and_contains_no_vault_identity() {
    use super::super::{
        broker::ActionPhase,
        history::{HistoryRequest, HistoryValue},
    };
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let mut original = original_action(&source);
    let id = original.record().original;
    {
        let gate = source.service.store.dispatch_guard().unwrap();
        original
            .claim(&source, &gate, serde_json::json!(17), "e".repeat(64))
            .unwrap();
        original.finish(&source,&gate,ActionPhase::Completed,Some(serde_json::json!({"content":[{"type":"text","text":"retained original result"}]})),None).unwrap();
    }
    let core = source.service.begin_execution_lifecycle().unwrap();
    let request = HistoryRequest::Action {
        project: source.project(),
        original: id,
    };
    let before = f.counts();
    let value = source
        .service
        .publish_external_history(&core, &request, |value| value)
        .unwrap();
    let HistoryValue::Action { evidence } = value else {
        panic!("exact action expected")
    };
    assert_eq!(evidence.status.original, id);
    assert_eq!(evidence.status.phase, ActionPhase::Completed);
    assert_eq!(
        evidence.result.unwrap()["content"][0]["text"],
        "retained original result"
    );
    let safe = serde_json::to_value(
        source
            .service
            .publish_external_history(&core, &request, |value| value)
            .unwrap(),
    )
    .unwrap();
    assert!(safe["evidence"].get("account").is_none());
    assert!(safe["evidence"].get("credential").is_none());
    assert_eq!(f.counts(), before);
    let called = std::cell::Cell::new(false);
    assert!(source
        .service
        .publish_external_history(&source.core, &request, |_| called.set(true))
        .is_err());
    assert!(!called.get());
    let sql = f.sql();
    sql.pragma_update(None, "foreign_keys", false).unwrap();
    sql.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [format!("external-action:v1:{id}:stage:1")],
    )
    .unwrap();
    drop(sql);
    assert!(source
        .service
        .publish_external_history(&core, &request, |_| called.set(true))
        .is_err());
    assert!(!called.get());
}

#[test]
fn broker_history_request_cannot_select_other_scope_cursors_or_authority_fields() {
    use super::super::history::HistoryRequest;
    let project = Uuid::new_v4();
    let wrong = format!(
        "project.external.action.v1.{}.{}",
        Uuid::new_v4(),
        Uuid::new_v4()
    );
    assert!(HistoryRequest::Page {
        project,
        after: Some(wrong),
        upper_bound: None,
        limit: 8
    }
    .validate()
    .is_err());
    assert!(HistoryRequest::Page {
        project,
        after: None,
        upper_bound: None,
        limit: 129
    }
    .validate()
    .is_err());
    assert!(serde_json::from_value::<HistoryRequest>(serde_json::json!({"kind":"action","project":project,"original":Uuid::new_v4(),"qualified":true})).is_err());
}

#[test]
fn stopped_or_policy_revoked_originals_can_append_only_derived_negative_receipts() {
    use super::super::{
        broker::{ActionPhase, BrokerFailure},
        broker_journal as actions,
    };
    for claimed in [false, true] {
        for stop in [false, true] {
            let f = Fixture::new();
            let source = approved_broker_source(&f);
            let mut original = original_action(&source);
            let id = original.record().original;
            if claimed {
                let gate = source.service.store.dispatch_guard().unwrap();
                original
                    .claim(&source, &gate, serde_json::json!(7), "d".repeat(64))
                    .unwrap();
            }
            if stop {
                source.stop.stop();
            } else {
                f.policy(2, false);
            }
            let gate = source.service.store.dispatch_guard().unwrap();
            assert!(source.current(&gate).is_err());
            // A late positive reply must not retain its content after revocation.
            assert!(original
                .finish(
                    &source,
                    &gate,
                    ActionPhase::Completed,
                    Some(serde_json::json!({"content":[]})),
                    None
                )
                .is_err());
            let phase = original
                .finish_negative(&source, &gate, BrokerFailure::Stopped)
                .unwrap();
            assert_eq!(
                phase,
                if claimed {
                    ActionPhase::Uncertain
                } else {
                    ActionPhase::StoppedBeforeDispatch
                }
            );
            let saved = actions::read(&source.service, &gate, source.project(), id).unwrap();
            assert_eq!(saved.phase, phase);
            assert_eq!(saved.stage, 3);
            assert!(saved.result.is_none());
            assert_eq!(saved.request_id.is_some(), claimed);
            assert_eq!(saved.wire_digest.is_some(), claimed);
            let counts = f.counts();
            assert!(original
                .finish_negative(&source, &gate, BrokerFailure::Stopped)
                .is_err());
            assert!(original
                .claim(&source, &gate, serde_json::json!(8), "e".repeat(64))
                .is_err());
            assert_eq!(f.counts(), counts);
            drop(gate);
            let core = source.service.begin_execution_lifecycle().unwrap();
            assert_eq!(
                source
                    .service
                    .inspect_external_action(&core, source.project(), id)
                    .unwrap()
                    .phase,
                phase
            );
        }
    }
}
#[test]
fn negative_receipt_requires_exact_retained_source_and_current_core_without_any_write() {
    use super::super::broker::BrokerFailure;
    for replacement in [false, true] {
        let f = Fixture::new();
        let source = approved_broker_source(&f);
        let mut original = original_action(&source);
        if replacement {
            source.service.begin_execution_lifecycle().unwrap();
            let counts = f.counts();
            let gate = source.service.store.dispatch_guard().unwrap();
            assert!(original
                .finish_negative(&source, &gate, BrokerFailure::Stopped)
                .is_err());
            assert_eq!(f.counts(), counts);
        } else {
            let other = approved_broker_source(&f);
            let counts = f.counts();
            let gate = source.service.store.dispatch_guard().unwrap();
            assert!(original
                .finish_negative(&other, &gate, BrokerFailure::Stopped)
                .is_err());
            assert_eq!(f.counts(), counts);
        }
        assert_eq!(original.record().stage, 1);
    }
}
#[test]
fn negative_receipt_honors_deletion_and_reopened_lifecycle_generations() {
    use super::super::broker::BrokerFailure;
    use crate::project_lifecycle::{
        project_lifecycle_key, ProjectLifecycle, ProjectLifecycleState,
    };
    for state in [
        ProjectLifecycleState::Active,
        ProjectLifecycleState::Deleting,
        ProjectLifecycleState::Deleted,
    ] {
        let f = Fixture::new();
        let source = approved_broker_source(&f);
        let mut original = original_action(&source);
        let gate = source.service.store.dispatch_guard().unwrap();
        source
            .service
            .store
            .commit_with_inventory_with_dispatch(
                &gate,
                &project_lifecycle_key(source.project()),
                0,
                &Uuid::new_v4().to_string(),
                &serde_json::to_value(ProjectLifecycle {
                    schema_version: 1,
                    project_id: source.project(),
                    generation: 1,
                    state,
                })
                .unwrap(),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&source.project().to_string(), 0),
            )
            .unwrap();
        source.stop.stop();
        let counts = f.counts();
        assert!(original
            .finish_negative(&source, &gate, BrokerFailure::Stopped)
            .is_err());
        assert_eq!(f.counts(), counts);
        assert_eq!(original.record().stage, 1);
    }
}
#[test]
fn negative_receipt_requires_original_registration_consent_and_action_footprints() {
    use super::super::broker::BrokerFailure;
    for family in ["registration", "consent", "action"] {
        let f = Fixture::new();
        let source = approved_broker_source(&f);
        let mut original = original_action(&source);
        let command_id = match family {
            "registration" => format!(
                "external-connection:v1:{}:record:2",
                source.setup_original()
            ),
            "consent" => command(&source.record),
            _ => format!("external-action:v1:{}:stage:1", original.record().original),
        };
        let sql = f.sql();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        let value: String = sql.query_row("SELECT projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [&command_id], |r| r.get(0)).unwrap();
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
        source.stop.stop();
        let counts = f.counts();
        let gate = source.service.store.dispatch_guard().unwrap();
        assert!(original
            .finish_negative(&source, &gate, BrokerFailure::Stopped)
            .is_err());
        assert_eq!(f.counts(), counts);
        assert_eq!(original.record().stage, 1);
    }
}

#[test]
fn actual_driver_negative_publication_keeps_the_claimed_original_uncertain() {
    use super::super::{
        broker::{Action, ActionPhase},
        broker_journal as actions, mcp_http,
    };
    let f = Fixture::new();
    let source = approved_broker_source(&f);
    let action = Action::new();
    let mut original = original_action_for(&source, action.original);
    {
        let gate = source.service.store.dispatch_guard().unwrap();
        original
            .claim(&source, &gate, serde_json::json!(81), "d".repeat(64))
            .unwrap();
    }
    *action.journal.lock().unwrap() = Some(original);
    source.stop.stop();
    mcp_http::finish_stopped(&source, &action);
    let gate = source.service.store.dispatch_guard().unwrap();
    let saved = actions::read(&source.service, &gate, source.project(), action.original).unwrap();
    assert_eq!(saved.phase, ActionPhase::Uncertain);
    assert_eq!(saved.request_id, Some(serde_json::json!(81)));
    assert!(saved.result.is_none());
}

#[test]
fn first_grant_consumes_retained_absence_and_cold_original_reader_never_recreates_it() {
    let mut f = Fixture::new();
    f.selection.rights = vec![ReadRight::Files, ReadRight::Issues, ReadRight::PullRequests];
    let mut owner = f.preview();
    let progress = owner.initialization.as_ref().unwrap().progress().unwrap();
    assert!(progress.complete && !progress.interrupted);
    assert!(progress.original_records > 0 && progress.physical_rows > 0);
    assert_eq!(progress.namespace_writes, 0);
    let original = owner.record.clone();
    owner
        .prepare_approval(&owner.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    assert!(
        owner
            .initialization
            .as_ref()
            .unwrap()
            .progress()
            .unwrap()
            .interrupted
    );
    let before = f.counts();
    let reopened = CoordinatorService::with_runtime_policy_trust(
        Store::open(f.directory.path().join("state.db"), &[71; 32]).unwrap(),
        TRUST,
    );
    let gate = reopened.store.dispatch_guard().unwrap();
    authenticate(&reopened, &gate, &original, &value(&original).unwrap()).unwrap();
    let mut wrong = original.clone();
    wrong.original = Uuid::new_v4();
    assert!(authenticate(&reopened, &gate, &wrong, &value(&wrong).unwrap()).is_err());
    drop(gate);
    drop(reopened);
    assert_eq!(f.counts(), before);
    let mut later = f.preview();
    assert!(later.initialization.is_none());
    assert_eq!(later.record.generation, 2);
    later
        .prepare_approval(&later.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    assert!(owner.inspect_original().unwrap());
    assert!(later.inspect_original().unwrap());
}
#[test]
fn unrelated_write_after_preview_invalidates_first_source_cut_without_refreezing() {
    let f = Fixture::new();
    let mut owner = f.preview();
    let preview = owner.preview();
    f.service
        .store
        .commit(
            "unrelated.fixture.namespace",
            0,
            &Uuid::new_v4().to_string(),
            &serde_json::json!({"value":1}),
            &[],
        )
        .unwrap();
    let before = f.counts();
    // All selected consent fields still match, but the sealed census is stale.
    assert!(owner
        .prepare_approval(&preview.digest)
        .unwrap()
        .commit()
        .is_err());
    assert_eq!(owner.preview().state, GrantState::RecoveryRequired);
    assert!(owner.prepare_approval(&preview.digest).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn absent_bootstrap_companion_cannot_downgrade_new_grant_to_legacy_recipe() {
    let f = Fixture::new();
    let mut owner = f.preview();
    owner
        .prepare_approval(&owner.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let selected = key(owner.record.project, owner.record.connection);
    let control = format!(
        "native.namespace.bootstrap.v1.external-read-grant.{:x}",
        Sha256::digest(selected.as_bytes())
    );
    let sql = f.sql();
    assert_eq!(
        sql.execute("DELETE FROM projections WHERE projection_key=?1", [control])
            .unwrap(),
        1
    );
    drop(sql);
    let before = f.counts();
    assert!(owner.inspect_original().is_err());
    assert!(NativeGrantAllocation::new(f.selection.clone())
        .unwrap()
        .preview(f.source.test_copy())
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn deleted_public_grant_heads_cannot_reset_generation_over_protected_originals() {
    let f = Fixture::new();
    let mut first = f.preview();
    first
        .prepare_approval(&first.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let mut second = f.preview();
    second
        .prepare_approval(&second.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let originals = [first.record.clone(), second.record.clone()];
    let selected = key(first.record.project, first.record.connection);
    let control = format!(
        "native.namespace.bootstrap.v1.external-read-grant.{:x}",
        Sha256::digest(selected.as_bytes())
    );
    let sql = f.sql();
    sql.pragma_update(None, "foreign_keys", false).unwrap();
    for record in originals {
        let original = command(&record);
        let retained:u64=sql.query_row("SELECT count(*) FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [&original], |r|r.get(0)).unwrap();
        assert_eq!(retained, 1);
        sql.execute(
            "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
            [&original],
        )
        .unwrap();
        sql.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&original],
        )
        .unwrap();
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [&original])
                .unwrap(),
            1
        );
    }
    assert_eq!(
        sql.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [selected]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        sql.execute("DELETE FROM projections WHERE projection_key=?1", [control])
            .unwrap(),
        1
    );
    drop(sql);
    let before = f.counts();
    assert!(NativeGrantAllocation::new(f.selection.clone())
        .unwrap()
        .preview(f.source.test_copy())
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn intact_legacy_grant_recipe_remains_readable_without_bootstrap_adoption() {
    let f = Fixture::new();
    let owner = f.preview();
    let gate = f.service.store.dispatch_guard().unwrap();
    // Original pre-bootstrap fixed recipe; metadata only, no live approval.
    f.service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key(owner.record.project, owner.record.connection),
            0,
            &command(&owner.record),
            &value(&owner.record).unwrap(),
            &[],
            &[],
            &owner.record.guards,
            &inventory(owner.record.project),
        )
        .unwrap();
    authenticate(
        &f.service,
        &gate,
        &owner.record,
        &value(&owner.record).unwrap(),
    )
    .unwrap();
    drop(gate);
    assert_eq!(owner.preview().state, GrantState::Preview);
    let before = f.counts();
    assert!(owner.inspect_original().unwrap());
    assert_eq!(owner.preview().state, GrantState::Preview);
    assert_eq!(f.counts(), before);
    let next = f.preview();
    assert!(next.initialization.is_none());
    assert_eq!(next.record.generation, 2);
}

#[test]
fn intact_older_public_head_cannot_replace_a_later_protected_generation() {
    let f = Fixture::new();
    let mut first = f.preview();
    first
        .prepare_approval(&first.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let selected = key(first.record.project, first.record.connection);
    let sql = f.sql();
    sql.execute(
        "CREATE TEMP TABLE saved_head AS SELECT * FROM projections WHERE projection_key=?1",
        [&selected],
    )
    .unwrap();
    sql.execute("CREATE TEMP TABLE saved_locator AS SELECT * FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1", [&selected]).unwrap();
    let mut second = f.preview();
    second
        .prepare_approval(&second.preview().digest)
        .unwrap()
        .commit()
        .unwrap();
    let later = command(&second.record);
    sql.pragma_update(None, "foreign_keys", false).unwrap();
    sql.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [&later],
    )
    .unwrap();
    sql.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [&later],
    )
    .unwrap();
    assert_eq!(
        sql.execute("DELETE FROM commands WHERE command_id=?1", [&later])
            .unwrap(),
        1
    );
    assert_eq!(
        sql.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [&selected]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        sql.execute("INSERT INTO projections SELECT * FROM saved_head", [])
            .unwrap(),
        1
    );
    assert_eq!(
        sql.execute(
            "INSERT INTO data_inventory_records SELECT * FROM saved_locator",
            []
        )
        .unwrap(),
        1
    );
    let retained:u64=sql.query_row("SELECT count(*) FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1", [&later], |r|r.get(0)).unwrap();
    assert_eq!(retained, 1);
    drop(sql);
    let before = f.counts();
    // Exact past evidence can remain readable, but it cannot become current.
    assert!(first.inspect_original().unwrap());
    let gate = f.service.store.dispatch_guard().unwrap();
    assert!(latest(
        &f.service,
        &gate,
        first.record.project,
        first.record.connection
    )
    .is_err());
    drop(gate);
    // A fresh retained preview must close the protected source cut and reject
    // the missing later original, not reseed its cache from the intact old head.
    assert!(NativeGrantAllocation::new(f.selection.clone())
        .unwrap()
        .preview(f.source.test_copy())
        .is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn original_issue_task_preallocates_one_copy_and_cold_evidence_cannot_rematerialize() {
    use super::super::{
        broker::{ActionPhase, NativeBrokerAllocation},
        issue_task::{
            IssueTaskPhase, IssueTaskSelection, NativeIssueAllocation, NativeIssueContext,
        },
    };
    for mode in 0..4 {
        let f = Fixture::new();
        let root = f.directory.path().join("repo");
        let repo = git2::Repository::open(&root).unwrap();
        std::fs::write(root.join("issue.txt"), b"immutable source\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("issue.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let who = git2::Signature::now("Local issue fixture", "issue@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &who, &who, "source", &tree, &[])
            .unwrap();
        let source = Arc::new(approved_broker_source(&f));
        let mut action = original_action(&source);
        let gate = f.service.store.dispatch_guard().unwrap();
        action
            .claim(&source, &gate, serde_json::json!(41), "c".repeat(64))
            .unwrap();
        // Inert authenticated protocol evidence fixture: no real transport,
        // credential, beta qualifier or provider submission is created.
        action.finish(&source, &gate, ActionPhase::Completed, Some(serde_json::json!({"content":[{"type":"text","text":"Synthetic original issue"}],"isError":false})), None).unwrap();
        drop(gate);
        let broker = NativeBrokerAllocation::new();
        let context = NativeIssueContext::new(
            Arc::clone(&source),
            action.record().binding.session,
            broker.stop_handle(),
        );
        let mut allocation = NativeIssueAllocation::new(IssueTaskSelection {
            project: source.project(),
            project_revision: f.selection.project_revision,
            issue_action: action.record().original,
            provider: crate::Provider::Codex,
            title: "Implement selected issue".into(),
            instructions: "Use the recorded issue as external source context.".into(),
        })
        .unwrap();
        let original = allocation.original();
        let stop = allocation.stop();
        let mut submission = allocation
            .prepare(&f.service, &source.core, context)
            .unwrap();
        let mut task = submission.commit().unwrap();
        assert!(submission.commit().is_err());
        drop(submission);
        let pending = task.view();
        assert_eq!(pending.phase, IssueTaskPhase::CopyIntent);
        assert!(pending.prepared_copy.is_none());
        let parent = f.directory.path().join("issue-copies");
        let before = f.counts();
        match mode {
            1 => stop.cancel(),
            2 => broker.stop_handle().stop(),
            3 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => {}
        }
        if mode == 0 {
            let launches = GitLaunchObservation::begin();
            let prepared = task.materialize(&parent).unwrap();
            assert!(launches.finish().is_some());
            assert_eq!(prepared.phase, IssueTaskPhase::Prepared);
            assert_eq!(prepared.copy_id, pending.copy_id);
            assert_eq!(
                prepared.prepared_copy.as_ref().unwrap().working_copy_id,
                pending.copy_id
            );
            let copies = f
                .service
                .managed_agent_copies_process_free(&source.core, source.project())
                .unwrap();
            assert_eq!(copies.len(), 1);
            assert_eq!(
                std::fs::read(copies[0].root.join("issue.txt")).unwrap(),
                b"immutable source\n"
            );
            let after = f.counts();
            assert!(task.materialize(&parent).is_err());
            assert_eq!(f.counts(), after);
            let restarted = f.service.begin_execution_lifecycle().unwrap();
            let after = f.counts();
            let saved = f
                .service
                .publish_github_issue_task_record(&restarted, source.project(), original, 2, |v| v)
                .unwrap();
            assert_eq!(
                serde_json::to_value(saved).unwrap(),
                serde_json::to_value(prepared).unwrap()
            );
            assert_eq!(f.counts(), after);
            use super::super::history::{HistoryRequest, HistoryValue};
            let exact = HistoryRequest::IssueTask {
                project: source.project(),
                original,
                revision: 1,
            };
            let page_request = HistoryRequest::IssueTasks {
                project: source.project(),
                after: None,
                upper_bound: None,
                limit: 8,
            };
            let HistoryValue::IssueTask { task: saved } = f
                .service
                .publish_external_history(&restarted, &exact, |v| v)
                .unwrap()
            else {
                panic!("exact issue task record")
            };
            assert_eq!(saved.phase, IssueTaskPhase::CopyIntent);
            assert_eq!(saved.copy_id, pending.copy_id);
            let HistoryValue::IssueTasks { page, .. } = f
                .service
                .publish_external_history(&restarted, &page_request, |v| v)
                .unwrap()
            else {
                panic!("issue task catalogue")
            };
            assert_eq!(page.tasks.len(), 1);
            assert_eq!(page.tasks[0].original, original);
            assert_eq!(page.tasks[0].phase, IssueTaskPhase::Prepared);
            assert!(!page.has_more);
            let next = HistoryRequest::IssueTasks {
                project: source.project(),
                after: page.after.clone(),
                upper_bound: page.upper_bound,
                limit: 8,
            };
            let HistoryValue::IssueTasks { page, .. } = f
                .service
                .publish_external_history(&restarted, &next, |v| v)
                .unwrap()
            else {
                panic!("next issue page")
            };
            assert!(page.tasks.is_empty());
            for request in [
                HistoryRequest::IssueTask {
                    project: source.project(),
                    original,
                    revision: 3,
                },
                HistoryRequest::IssueTasks {
                    project: source.project(),
                    after: Some("foreign-prefix".into()),
                    upper_bound: None,
                    limit: 8,
                },
            ] {
                assert!(f
                    .service
                    .publish_external_history(&restarted, &request, |v| v)
                    .is_err());
            }
            assert_eq!(f.counts(), after);
            // Damage only this disposable fixture. An intact public task row
            // must not hide its missing original private witness.
            let private = format!(
                "execution-continuity:footprint:v1:{:x}",
                Sha256::digest(format!("github-issue-task:v1:{original}:record:1").as_bytes())
            );
            let sql = f.sql();
            sql.pragma_update(None, "foreign_keys", false).unwrap();
            assert_eq!(
                sql.execute("DELETE FROM commands WHERE command_id=?1", [private])
                    .unwrap(),
                1
            );
            drop(sql);
            let damaged = f.counts();
            assert!(f
                .service
                .publish_external_history(&restarted, &exact, |v| v)
                .is_err());
            assert!(f
                .service
                .publish_external_history(&restarted, &page_request, |v| v)
                .is_err());
            assert_eq!(f.counts(), damaged);
        } else {
            assert!(task.materialize(&parent).is_err());
            assert!(!parent.exists());
            assert_eq!(f.counts().2, before.2);
            assert!(task.materialize(&parent).is_err());
        }
    }
}

#[test]
fn local_dns_observation_binds_exact_original_source_without_transport_authority() {
    let fixture = Fixture::new();
    let source = Arc::new(approved_broker_source(&fixture));
    super::super::dns::test_bound_owner(source);
}
