//! Production connection DTO/digest codecs against the closed lower history
//! adapter. These are synthetic account metadata, not authentication/readiness.
use super::*;
use codeswitch_storage::{RetainedApplicationLock, Store};
use std::os::unix::fs::PermissionsExt;
#[test]
fn exact_owned_user_registry_history_is_metadata_but_an_unrelated_effect_is_not() {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let lock = RetainedApplicationLock::acquire(root.path()).unwrap();
    let lease = lock.lease().unwrap();
    let store = Store::open(root.path().join("projects.db"), &[222; 32]).unwrap();
    let blobs = BlobStore::open(root.path().join("blobs"), &[222; 32]).unwrap();
    let gate = store.dispatch_guard().unwrap();
    let creation = store.take_fresh_creation(&gate).unwrap();
    let base = store.release_base_with_dispatch(&gate, &lease).unwrap();
    store
        .prepare_release_cohort_enrollment(&gate, base, creation)
        .unwrap()
        .persist(&gate)
        .unwrap();
    drop(gate);
    let service =
        CoordinatorService::new_for_application(store, root.path().join("workspaces")).unwrap();
    let session = service.begin_execution_lifecycle().unwrap();
    let mut registry = ConnectionRegistry::default();
    for (i, provider) in [ProviderKind::Claude, ProviderKind::Codex]
        .into_iter()
        .enumerate()
    {
        let connection=ProviderConnection {id:Uuid::new_v4().to_string(),provider,account_fingerprint:format!("{:064x}",i+1),account_label:None,auth_mode:ConnectionAuthMode::Subscription,version:"fixture-version".into(),connected_at:"2026-10-13T00:00:00Z".into(),last_observed_at:"2026-10-13T00:00:00Z".into(),status:ConnectionStatus::Connected,generation:1,execution_eligible:false,detail:"Application binding saved. Billing precedence, sandbox controls and native execution remain unqualified.".into()};
        let command = ConnectionCommand {
            command_id: format!("old-connect-{i}"),
            expected_revision: registry.revision,
            actor: Actor::User,
            operation: ConnectionOperation::Connect {
                provider,
                expected_fingerprint: connection.account_fingerprint.clone(),
                expected_runtime_version: connection.version.clone(),
            },
        };
        registry.connections.push(connection.clone());
        registry.revision += 1;
        // Exactly the pre-activation owned publisher recipe, using production
        // DTOs and command digest. No current registry or grant is manufactured.
        service.store.commit_with_inventory(KEY,command.expected_revision,&command.command_id,&serde_json::to_value(Receipt{registry:registry.clone(),digest:command_digest(&command).unwrap()}).unwrap(),&[NewEvent::new(EVENTS_SCOPE,"providerConnectionBound",serde_json::json!({"previous":null,"connection":connection,"inferenceCalls":0,"historyImported":0}))],&[],&[],&connection_inventory()).unwrap();
    }
    let previous = registry.connections[0].clone();
    registry.connections[0].generation += 1;
    registry.connections[0].status = ConnectionStatus::Disconnected;
    registry.connections[0].detail =
        "Disconnected from CodeSwitchOS. Official runtime login and history were not changed."
            .into();
    let command = ConnectionCommand {
        command_id: "old-disconnect-first-provider".into(),
        expected_revision: registry.revision,
        actor: Actor::User,
        operation: ConnectionOperation::Disconnect {
            provider: ProviderKind::Claude,
        },
    };
    registry.revision += 1;
    service.store.commit_with_inventory(KEY,command.expected_revision,&command.command_id,&serde_json::to_value(Receipt{registry:registry.clone(),digest:command_digest(&command).unwrap()}).unwrap(),&[NewEvent::new(EVENTS_SCOPE,"providerConnectionDisconnected",serde_json::json!({"previous":previous,"connection":registry.connections[0],"providerLogout":false,"inferenceCalls":0}))],&[],&[],&connection_inventory()).unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    let proof = service
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(
            &gate,
            &blobs,
            (session.instance(), session.generation()),
        )
        .unwrap();
    proof
        .revalidate_with_dispatch(&service.store, &gate)
        .unwrap();
    assert!(service
        .store
        .read_provider_connections_current_with_dispatch(&gate)
        .is_err());
    service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            "unknown-effect.v1",
            0,
            "unrelated-native-original",
            &serde_json::json!({"completed":true}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: connection_inventory().primary,
                command: connection_inventory().command,
                events: vec![],
                companions: Default::default(),
            },
        )
        .unwrap();
    assert!(proof
        .revalidate_with_dispatch(&service.store, &gate)
        .is_err());
    assert!(service
        .store
        .prepare_provider_metadata_backup_cut_with_dispatch(
            &gate,
            &blobs,
            (session.instance(), session.generation())
        )
        .is_err());
}
