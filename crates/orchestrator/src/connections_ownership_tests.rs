//! Native connection metadata only; no official runtime or inference is invoked.
use super::*;
use codeswitch_providers::BillingSource;
use codeswitch_storage::{NativeNamespaceSelection, Store};

const DATABASE_KEY: [u8; 32] = [177; 32];
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(dir.path().join("connections.db"), &DATABASE_KEY).unwrap(),
        );
        Self { dir, service }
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
            expected_revision: 0,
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
        let db = rusqlite::Connection::open(self.dir.path().join("connections.db")).unwrap();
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
        Store::open(f.dir.path().join("connections.db"), &DATABASE_KEY).unwrap(),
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
fn original_unowned_connection_retry_keeps_exact_recipe_after_new_owned_disconnect() {
    let template = Fixture::new();
    let (command, registry) = template.connect();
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
    let f = Fixture::new();
    f.service
        .store
        .commit(KEY, 0, &command.command_id, &original.projection, &events)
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
    let disconnected = f.service.update_connection(&next, None).unwrap();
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
