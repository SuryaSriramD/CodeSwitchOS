//! Native connection metadata only; no official runtime or inference is invoked.
use super::*;
use codeswitch_providers::BillingSource;
use codeswitch_storage::{NativeNamespaceSelection, Store};

const DATABASE_KEY: [u8; 32] = [177; 32];
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    _lock: Option<codeswitch_storage::RetainedApplicationLock>,
}
impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let (service, _, lock) = super::current::tests::fixture_service(dir.path(), &DATABASE_KEY);
        Self {
            dir,
            service,
            _lock: Some(lock),
        }
    }
    fn legacy() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(dir.path().join("projects.db"), &DATABASE_KEY).unwrap(),
        );
        Self {
            dir,
            service,
            _lock: None,
        }
    }
    fn connect(&self) -> (ConnectionCommand, ConnectionRegistry) {
        let observation = ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some("fixture-runtime".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("a".repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Metadata-only original fixture".into(),
        };
        let command = ConnectionCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: self.service.connections().unwrap().revision,
            actor: Actor::User,
            operation: ConnectionOperation::Connect {
                provider: observation.provider,
                expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                expected_runtime_version: observation.version.clone().unwrap(),
            },
        };
        let registry = self
            .service
            .update_connection(&command, Some(&observation))
            .unwrap();
        (command, registry)
    }
    fn database(&self) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(self.dir.path().join("projects.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "b1".repeat(32)))
            .unwrap();
        db
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.database().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM data_inventory_records)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn actual_provider_connection_write_has_owned_original_and_closes_cold_source_cut() {
    let f = Fixture::new();
    let (command, registry) = f.connect();
    assert!(!registry.connections[0].execution_eligible);
    let original = f
        .service
        .store
        .authenticated_command_projection(KEY, &command.command_id)
        .unwrap()
        .unwrap();
    assert!(original.ownership.application && original.ownership.projects.is_empty());
    let proof = f
        .service
        .store
        .load_command_evidence(KEY, &command.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(proof.events.len(), 1);
    let ownership:String=f.database().query_row("SELECT ownership_json FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",[proof.events[0].sequence.to_string()],|r|r.get(0)).unwrap();
    assert_eq!(
        serde_json::from_str::<InventoryOwnership>(&ownership).unwrap(),
        original.ownership
    );
    let before = f.counts();
    let reopened = CoordinatorService::new(
        Store::open(f.dir.path().join("projects.db"), &DATABASE_KEY).unwrap(),
    );
    assert_eq!(
        reopened.update_connection(&command, None).unwrap(),
        registry
    );
    let gate = reopened.store.dispatch_guard().unwrap();
    let mut scan = reopened
        .store
        .begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::LearningMemoryControl {
                project: Uuid::new_v4(),
                proposal: Uuid::new_v4(),
            },
            Uuid::new_v4(),
        )
        .unwrap();
    for _ in 0..4096 {
        if scan.progress().unwrap().complete {
            break;
        }
        reopened
            .store
            .advance_native_namespace_census_with_dispatch(&gate, &mut scan)
            .unwrap();
    }
    let result = scan.progress().unwrap();
    assert!(result.complete && !result.interrupted);
    assert!(result.original_records > 0 && result.physical_rows > 0);
    assert_eq!(result.namespace_writes, 0);
    assert_eq!(f.counts(), before);
}
#[test]
fn historical_unowned_connection_retry_keeps_exact_recipe_after_owned_disconnect_original() {
    let template = Fixture::new();
    let (mut command, mut registry) = template.connect();
    let original = template
        .service
        .store
        .load_command_evidence(KEY, &command.command_id)
        .unwrap()
        .unwrap();
    let events: Vec<_> = original
        .events
        .iter()
        .map(|event| NewEvent::new(&event.project_id, &event.kind, event.payload.clone()))
        .collect();
    // Reproduce the actual old revision-zero/no-inventory recipe in a separate
    // unactivated legacy store. No current proof or mutation authority is made.
    command.expected_revision = 0;
    registry.revision = 1;
    let legacy = serde_json::to_value(Receipt {
        registry: registry.clone(),
        digest: command_digest(&command).unwrap(),
    })
    .unwrap();
    let f = Fixture::legacy();
    f.service
        .store
        .commit(KEY, 0, &command.command_id, &legacy, &events)
        .unwrap();
    let old = f
        .service
        .store
        .load_command_evidence(KEY, &command.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        f.service.update_connection(&command, None).unwrap(),
        registry
    );
    let next = ConnectionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 1,
        actor: Actor::User,
        operation: ConnectionOperation::Disconnect {
            provider: ProviderKind::Codex,
        },
    };
    assert!(
        f.service.update_connection(&next, None).is_err(),
        "legacy history cannot authorize a fresh connection operation"
    );
    let mut disconnected = registry.clone();
    disconnected.revision = 2;
    let previous = disconnected.connections[0].clone();
    disconnected.connections[0].generation += 1;
    disconnected.connections[0].status = ConnectionStatus::Disconnected;
    disconnected.connections[0].detail =
        "Disconnected from CodeSwitchOS. Official runtime login and history were not changed."
            .into();
    let historical = serde_json::to_value(Receipt {
        registry: disconnected.clone(),
        digest: command_digest(&next).unwrap(),
    })
    .unwrap();
    let event = NewEvent::new(
        EVENTS_SCOPE,
        "providerConnectionDisconnected",
        serde_json::json!({"previous":previous,"connection":disconnected.connections[0],"providerLogout":false,"inferenceCalls":0}),
    );
    f.service
        .store
        .commit_with_inventory(
            KEY,
            1,
            &next.command_id,
            &historical,
            &[event],
            &[],
            &[],
            &connection_inventory(),
        )
        .unwrap();
    assert_eq!(
        disconnected.connections[0].status,
        ConnectionStatus::Disconnected
    );
    let before = f.counts();
    assert_eq!(
        f.service.update_connection(&command, None).unwrap(),
        registry
    );
    assert_eq!(
        f.service.update_connection(&next, None).unwrap(),
        disconnected
    );
    assert_eq!(
        f.service
            .store
            .load_command_evidence(KEY, &command.command_id)
            .unwrap()
            .unwrap(),
        old
    );
    assert!(f
        .service
        .store
        .authenticated_command_projection(KEY, &command.command_id)
        .is_err());
    assert!(
        f.service
            .store
            .authenticated_command_projection(KEY, &next.command_id)
            .unwrap()
            .unwrap()
            .ownership
            .application
    );
    assert_eq!(f.counts(), before);
}
#[test]
fn present_connection_original_cannot_recover_after_its_private_witness_is_removed() {
    let f = Fixture::new();
    let (command, _) = f.connect();
    let db = f.database();
    let private:String=db.query_row("SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[&command.command_id],|r|r.get(0)).unwrap();
    db.pragma_update(None, "foreign_keys", "OFF").unwrap();
    assert_eq!(
        db.execute("DELETE FROM commands WHERE command_id=?1", [private])
            .unwrap(),
        1
    );
    let before = f.counts();
    assert!(f.service.preflight_connection(&command).is_err());
    assert!(f.service.update_connection(&command, None).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn stale_current_after_another_store_commit_recovers_only_the_same_original() {
    let f = Fixture::new();
    let (command, connected) = f.connect();
    let competing = CoordinatorService::new(
        Store::open(f.dir.path().join("projects.db"), &DATABASE_KEY).unwrap(),
    );
    let gate = competing.store.dispatch_guard().unwrap();
    let mut inspection = competing
        .store
        .prepare_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::ProviderConnections,
        )
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if inspection.progress().complete {
            break;
        }
        competing
            .store
            .advance_native_namespace_current_with_dispatch(&gate, &mut inspection)
            .unwrap();
    }
    assert!(inspection.progress().complete);
    drop(gate);
    let disconnect = ConnectionCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: connected.revision,
        actor: Actor::User,
        operation: ConnectionOperation::Disconnect {
            provider: ProviderKind::Codex,
        },
    };
    assert!(f.service.connection_receipt(&disconnect).unwrap().is_none());
    let recorded = competing.update_connection(&disconnect, None).unwrap();
    let before = f.counts();
    assert!(f.service.connections().is_err());
    // Exercise precisely the post-first-lookup branch without a scheduler race.
    match f
        .service
        .connection_current_or_original(&disconnect)
        .unwrap()
    {
        CurrentOrOriginal::Original(original) => assert_eq!(original, recorded),
        CurrentOrOriginal::Current(_) => panic!("stale native proof became current"),
    }
    assert_eq!(
        f.service.preflight_connection(&disconnect).unwrap(),
        Some(recorded.clone())
    );
    assert_eq!(
        f.service.update_connection(&disconnect, None).unwrap(),
        recorded
    );
    assert_eq!(
        f.service.update_connection(&command, None).unwrap(),
        connected
    );
    let mut changed = disconnect.clone();
    changed.expected_revision += 1;
    assert!(f.service.connection_current_or_original(&changed).is_err());
    let mut fresh = disconnect;
    fresh.command_id = Uuid::new_v4().to_string();
    assert!(f.service.connection_current_or_original(&fresh).is_err());
    assert!(f.service.preflight_connection(&fresh).is_err());
    assert!(f.service.update_connection(&fresh, None).is_err());
    assert!(
        f.service.connections().is_err(),
        "readback never heals current proof"
    );
    assert_eq!(f.counts(), before);
}
