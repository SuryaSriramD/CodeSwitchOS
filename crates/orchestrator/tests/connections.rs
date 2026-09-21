use codeswitch_orchestrator::{connections::*, service::CoordinatorService, Actor, Error};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};
use codeswitch_storage::Store;

fn service() -> (tempfile::TempDir, CoordinatorService) {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("registry.db"), &[19; 32]).unwrap(),
    );
    (directory, service)
}

fn observed(provider: ProviderKind, fingerprint: char) -> ConnectionObservation {
    ConnectionObservation {
        provider,
        installed: true,
        version: Some("fixture-runtime-1".into()),
        authentication: AuthenticationState::Authenticated,
        auth_mode: ConnectionAuthMode::Subscription,
        account_fingerprint: Some(fingerprint.to_string().repeat(64)),
        account_label: Some("f***@example.test".into()),
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Fixture status".into(),
    }
}

fn connect(revision: u64, observation: &ConnectionObservation) -> ConnectionCommand {
    ConnectionCommand {
        command_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: revision,
        actor: Actor::User,
        operation: ConnectionOperation::Connect {
            provider: observation.provider,
            expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
            expected_runtime_version: observation.version.clone().unwrap(),
        },
    }
}

#[test]
fn connecting_does_not_create_project_history_or_enable_execution() {
    let (_directory, service) = service();
    assert!(service.connections().unwrap().connections.is_empty());
    let mut observation = observed(ProviderKind::Claude, 'a');
    // A provider-returned flag cannot grant execution authority through this metadata path.
    observation.execution_eligible = true;
    observation.credential_precedence_verified = true;
    let registry = service
        .update_connection(&connect(0, &observation), Some(&observation))
        .unwrap();
    assert_eq!(registry.revision, 1);
    assert_eq!(registry.connections[0].status, ConnectionStatus::Connected);
    assert!(!registry.connections[0].execution_eligible);
    assert_eq!(registry.connections[0].generation, 1);
    assert!(service.snapshot().unwrap().project.is_none());
    assert!(service.snapshot().unwrap().events.is_empty());
}

#[test]
fn preview_identity_version_authentication_and_freshness_are_rechecked() {
    let (_directory, service) = service();
    let baseline = observed(ProviderKind::Codex, 'b');
    let command = connect(0, &baseline);
    for case in 0..8 {
        let mut changed = baseline.clone();
        match case {
            0 => changed.account_fingerprint = Some("c".repeat(64)),
            1 => changed.version = Some("updated-runtime".into()),
            2 => changed.auth_mode = ConnectionAuthMode::ApiOrCloud,
            3 => changed.authentication = AuthenticationState::Unauthenticated,
            4 => changed.account_fingerprint = None,
            5 => {
                changed.observed_at =
                    (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339()
            }
            6 => {
                changed.observed_at =
                    (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339()
            }
            _ => changed.installed = false,
        }
        assert!(
            service.update_connection(&command, Some(&changed)).is_err(),
            "case {case}"
        );
        assert_eq!(service.connections().unwrap().revision, 0);
    }
    assert!(service.update_connection(&command, None).is_err());
}

#[test]
fn account_replacement_preserves_old_binding_evidence_and_disconnect_is_app_only() {
    let (directory, service) = service();
    let first_observation = observed(ProviderKind::Claude, 'a');
    let first = service
        .update_connection(&connect(0, &first_observation), Some(&first_observation))
        .unwrap();
    let second_observation = observed(ProviderKind::Claude, 'b');
    let second = service
        .update_connection(&connect(1, &second_observation), Some(&second_observation))
        .unwrap();
    assert_eq!(second.connections.len(), 1);
    assert_eq!(second.connections[0].generation, 2);
    assert_ne!(first.connections[0].id, second.connections[0].id);
    let disconnected = service
        .update_connection(
            &ConnectionCommand {
                command_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: 2,
                actor: Actor::User,
                operation: ConnectionOperation::Disconnect {
                    provider: ProviderKind::Claude,
                },
            },
            None,
        )
        .unwrap();
    assert_eq!(
        disconnected.connections[0].status,
        ConnectionStatus::Disconnected
    );
    assert_eq!(disconnected.connections[0].id, second.connections[0].id);
    assert_eq!(disconnected.connections[0].generation, 3);
    drop(service);
    let store = Store::open(directory.path().join("registry.db"), &[19; 32]).unwrap();
    let history = store.replay("application:connections", 0, 100).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[1].payload["previous"]["id"],
        first.connections[0].id
    );
    assert_eq!(history[2].payload["providerLogout"], false);
    let reopened = CoordinatorService::new(store);
    assert_eq!(reopened.connections().unwrap(), disconnected);
}

#[test]
fn stale_nonuser_and_duplicate_requests_cannot_rebind_accounts() {
    let (_directory, service) = service();
    let observation = observed(ProviderKind::Claude, 'a');
    let request = connect(0, &observation);
    let connected = service
        .update_connection(&request, Some(&observation))
        .unwrap();
    assert_eq!(
        service.update_connection(&request, None).unwrap(),
        connected
    );
    let mut stale = request.clone();
    stale.command_id = uuid::Uuid::new_v4().to_string();
    assert!(matches!(
        service.update_connection(&stale, Some(&observation)),
        Err(Error::StaleRevision { .. })
    ));
    stale.expected_revision = 1;
    stale.actor = Actor::Supervisor {
        team_id: "untrusted".into(),
        generation: 1,
    };
    assert!(matches!(
        service.preflight_connection(&stale),
        Err(Error::Permission(_))
    ));
    let mut reused = request;
    reused.operation = ConnectionOperation::Disconnect {
        provider: ProviderKind::Claude,
    };
    assert!(service.update_connection(&reused, None).is_err());
    assert_eq!(service.connections().unwrap(), connected);
}

#[test]
fn both_provider_bindings_remain_separate() {
    let (_directory, service) = service();
    let a = observed(ProviderKind::Claude, 'a');
    let b = observed(ProviderKind::Codex, 'a');
    service
        .update_connection(&connect(0, &a), Some(&a))
        .unwrap();
    let registry = service
        .update_connection(&connect(1, &b), Some(&b))
        .unwrap();
    assert_eq!(registry.connections.len(), 2);
    assert!(registry.connections.iter().all(|binding| binding.status
        == ConnectionStatus::Connected
        && !binding.execution_eligible));
}

#[test]
fn concurrent_identical_commands_across_store_handles_return_one_receipt() {
    use std::sync::{Arc, Barrier};
    let (directory, service) = service();
    let observation = observed(ProviderKind::Claude, 'a');
    let request = connect(0, &observation);
    let services: Vec<_> = (0..8)
        .map(|_| {
            CoordinatorService::new(
                Store::open(directory.path().join("registry.db"), &[19; 32]).unwrap(),
            )
        })
        .collect();
    let barrier = Arc::new(Barrier::new(services.len()));
    let threads: Vec<_> = services
        .into_iter()
        .map(|service| {
            let barrier = barrier.clone();
            let request = request.clone();
            let observation = observation.clone();
            std::thread::spawn(move || {
                barrier.wait();
                service.update_connection(&request, Some(&observation))
            })
        })
        .collect();
    let results: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap().unwrap())
        .collect();
    assert!(results.iter().all(|result| result == &results[0]));
    assert_eq!(service.connections().unwrap().revision, 1);
    let store = Store::open(directory.path().join("registry.db"), &[19; 32]).unwrap();
    assert_eq!(
        store
            .replay("application:connections", 0, 100)
            .unwrap()
            .len(),
        1
    );
}
