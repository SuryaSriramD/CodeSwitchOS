use codeswitch_orchestrator::{
    connections::*, execution::CoreSession, service::CoordinatorService, Actor, Error,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};
use codeswitch_storage::{RetainedApplicationLock, Store};
#[path = "support/provider_current.rs"]
mod provider_fixture;

fn service() -> (
    tempfile::TempDir,
    CoordinatorService,
    CoreSession,
    RetainedApplicationLock,
) {
    let directory = provider_fixture::directory();
    let (service, core, lock) =
        provider_fixture::service(directory.path(), &[19; 32], CoordinatorService::new);
    (directory, service, core, lock)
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
    let (_directory, service, _core, _lock) = service();
    let initial_revision = service.connections().unwrap().revision;
    assert!(service.connections().unwrap().connections.is_empty());
    let mut observation = observed(ProviderKind::Claude, 'a');
    // A provider-returned flag cannot grant execution authority through this metadata path.
    observation.execution_eligible = true;
    observation.credential_precedence_verified = true;
    let registry = service
        .update_connection(&connect(initial_revision, &observation), Some(&observation))
        .unwrap();
    assert_eq!(registry.revision, initial_revision + 1);
    assert_eq!(registry.connections[0].status, ConnectionStatus::Connected);
    assert!(!registry.connections[0].execution_eligible);
    assert_eq!(registry.connections[0].generation, 1);
    assert!(service.snapshot().unwrap().project.is_none());
    assert!(service.snapshot().unwrap().events.is_empty());
}

#[test]
fn preview_identity_version_authentication_and_freshness_are_rechecked() {
    let (_directory, service, _core, _lock) = service();
    let initial_revision = service.connections().unwrap().revision;
    let baseline = observed(ProviderKind::Codex, 'b');
    let command = connect(initial_revision, &baseline);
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
        assert_eq!(service.connections().unwrap().revision, initial_revision);
    }
    assert!(service.update_connection(&command, None).is_err());
}

#[test]
fn account_replacement_preserves_old_binding_evidence_and_disconnect_is_app_only() {
    let (directory, service, _core, _lock) = service();
    let first_observation = observed(ProviderKind::Claude, 'a');
    let first = service
        .update_connection(
            &connect(service.connections().unwrap().revision, &first_observation),
            Some(&first_observation),
        )
        .unwrap();
    let second_observation = observed(ProviderKind::Claude, 'b');
    let second = service
        .update_connection(
            &connect(first.revision, &second_observation),
            Some(&second_observation),
        )
        .unwrap();
    assert_eq!(second.connections.len(), 1);
    assert_eq!(second.connections[0].generation, 2);
    assert_ne!(first.connections[0].id, second.connections[0].id);
    let disconnected = service
        .update_connection(
            &ConnectionCommand {
                command_id: uuid::Uuid::new_v4().to_string(),
                expected_revision: second.revision,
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
    let store = Store::open(directory.path().join("projects.db"), &[19; 32]).unwrap();
    let history = store.replay("application:connections", 0, 100).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[1].payload["previous"]["id"],
        first.connections[0].id
    );
    assert_eq!(history[2].payload["providerLogout"], false);
    let reopened = CoordinatorService::new(store);
    assert!(reopened.connections().is_err());
    let core = reopened.begin_execution_lifecycle().unwrap();
    provider_fixture::warm_provider(&reopened, &core);
    assert_eq!(reopened.connections().unwrap(), disconnected);
}

#[test]
fn stale_nonuser_and_duplicate_requests_cannot_rebind_accounts() {
    let (_directory, service, _core, _lock) = service();
    let observation = observed(ProviderKind::Claude, 'a');
    let request = connect(service.connections().unwrap().revision, &observation);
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
    stale.expected_revision = connected.revision;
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
    let (_directory, service, _core, _lock) = service();
    let a = observed(ProviderKind::Claude, 'a');
    let b = observed(ProviderKind::Codex, 'a');
    service
        .update_connection(
            &connect(service.connections().unwrap().revision, &a),
            Some(&a),
        )
        .unwrap();
    let registry = service
        .update_connection(
            &connect(service.connections().unwrap().revision, &b),
            Some(&b),
        )
        .unwrap();
    assert_eq!(registry.connections.len(), 2);
    assert!(registry.connections.iter().all(|binding| binding.status
        == ConnectionStatus::Connected
        && !binding.execution_eligible));
}

#[test]
fn concurrent_identical_commands_across_store_handles_return_one_receipt() {
    use std::sync::{Arc, Barrier};
    let (directory, service, core, _lock) = service();
    let observation = observed(ProviderKind::Claude, 'a');
    let request = connect(service.connections().unwrap().revision, &observation);
    let services: Vec<_> = (0..8)
        .map(|_| {
            let store = Store::open(directory.path().join("projects.db"), &[19; 32]).unwrap();
            provider_fixture::warm_store(&store);
            CoordinatorService::new(store)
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
    provider_fixture::warm_provider(&service, &core);
    assert_eq!(
        service.connections().unwrap().revision,
        request.expected_revision + 1
    );
    let store = Store::open(directory.path().join("projects.db"), &[19; 32]).unwrap();
    assert_eq!(
        store
            .replay("application:connections", 0, 100)
            .unwrap()
            .len(),
        1
    );
}
