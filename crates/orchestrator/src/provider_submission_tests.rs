use super::*;
use codeswitch_providers::{BillingSource, ConnectionObservation};
use codeswitch_storage::Store;
use std::cell::Cell;

struct Fixture {
    _directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = CoordinatorService::new(
            Store::open(directory.path().join("binding.db"), &[41; 32]).unwrap(),
        );
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            _directory: directory,
            service,
            session,
        }
    }
    fn connect(&self, provider: ProviderKind, fingerprint: char) {
        let observation = ConnectionObservation {
            provider,
            installed: true,
            version: Some("fixture-runtime".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some(fingerprint.to_string().repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic signed-in CLI".into(),
        };
        let registry = self.service.connections().unwrap();
        self.service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: registry.revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: observation.version.clone().unwrap(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
    }
    fn disconnect(&self, provider: ProviderKind) {
        let registry = self.service.connections().unwrap();
        self.service
            .update_connection(
                &ConnectionCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: registry.revision,
                    actor: Actor::User,
                    operation: ConnectionOperation::Disconnect { provider },
                },
                None,
            )
            .unwrap();
    }
}

#[test]
fn never_enrolled_existing_chat_keeps_its_behavior_without_creating_a_binding() {
    let f = Fixture::new();
    let binding = f
        .service
        .prepare_provider_submission(&f.session, ProviderKind::Codex)
        .unwrap();
    assert_eq!(
        f.service
            .with_provider_submission(&f.session, &binding, || Ok(7))
            .unwrap(),
        7
    );
    assert!(f.service.connections().unwrap().connections.is_empty());
}

#[test]
fn explicit_disconnect_blocks_new_and_already_queued_input_despite_signed_in_cli() {
    for provider in [ProviderKind::Codex, ProviderKind::Claude] {
        let f = Fixture::new();
        f.connect(provider, 'a');
        let binding = f
            .service
            .prepare_provider_submission(&f.session, provider)
            .unwrap();
        let writes = Cell::new(0);
        f.service
            .with_provider_submission(&f.session, &binding, || {
                writes.set(1);
                Ok(())
            })
            .unwrap();
        f.disconnect(provider);
        assert!(f
            .service
            .prepare_provider_submission(&f.session, provider)
            .is_err());
        assert!(f
            .service
            .with_provider_submission(&f.session, &binding, || {
                writes.set(2);
                Ok(())
            })
            .is_err());
        assert_eq!(writes.get(), 1);
        let registry = f.service.connections().unwrap();
        assert_eq!(
            registry.connections[0].status,
            ConnectionStatus::Disconnected
        );
        assert!(!registry.connections[0].execution_eligible);
    }
}

#[test]
fn explicit_reconnect_never_revives_an_original_queued_binding() {
    let f = Fixture::new();
    f.connect(ProviderKind::Codex, 'a');
    let binding = f
        .service
        .prepare_provider_submission(&f.session, ProviderKind::Codex)
        .unwrap();
    f.disconnect(ProviderKind::Codex);
    f.connect(ProviderKind::Codex, 'a');
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("old input submitted"))
        .is_err());
    let fresh = f
        .service
        .prepare_provider_submission(&f.session, ProviderKind::Codex)
        .unwrap();
    f.service
        .with_provider_submission(&f.session, &fresh, || Ok(()))
        .unwrap();
}

#[test]
fn account_replacement_and_first_enrollment_fence_old_turns() {
    for existing in [false, true] {
        let f = Fixture::new();
        if existing {
            f.connect(ProviderKind::Claude, 'a');
        }
        let binding = f
            .service
            .prepare_provider_submission(&f.session, ProviderKind::Claude)
            .unwrap();
        f.connect(ProviderKind::Claude, 'b');
        assert!(f
            .service
            .with_provider_submission::<()>(&f.session, &binding, || panic!(
                "changed account input"
            ))
            .is_err());
    }
}

#[test]
fn other_provider_changes_do_not_rebind_the_original_turn() {
    let f = Fixture::new();
    let binding = f
        .service
        .prepare_provider_submission(&f.session, ProviderKind::Codex)
        .unwrap();
    f.connect(ProviderKind::Claude, 'b');
    f.disconnect(ProviderKind::Claude);
    f.service
        .with_provider_submission(&f.session, &binding, || Ok(()))
        .unwrap();
}

#[test]
fn restart_invalidates_even_a_never_enrolled_in_memory_binding() {
    let f = Fixture::new();
    let binding = f
        .service
        .prepare_provider_submission(&f.session, ProviderKind::Codex)
        .unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("stale core input"))
        .is_err());
    assert!(f
        .service
        .with_provider_submission::<()>(&next, &binding, || panic!("reconstructed input"))
        .is_err());
}

#[test]
fn corrupt_or_duplicate_saved_bindings_never_become_never_enrolled_authority() {
    for corruption in [
        "duplicate",
        "identity",
        "generation",
        "account",
        "runtime",
        "shape",
    ] {
        let f = Fixture::new();
        f.connect(ProviderKind::Codex, 'a');
        let binding = f
            .service
            .prepare_provider_submission(&f.session, ProviderKind::Codex)
            .unwrap();
        let row = f.service.store.load_projection(KEY).unwrap().unwrap();
        let mut value = row.value;
        value["registry"]["revision"] = serde_json::json!(row.revision + 1);
        match corruption {
            "duplicate" => {
                let mut disconnected = value["registry"]["connections"][0].clone();
                disconnected["status"] = serde_json::json!("disconnected");
                value["registry"]["connections"]
                    .as_array_mut()
                    .unwrap()
                    .push(disconnected);
            }
            "identity" => {
                value["registry"]["connections"][0]["id"] = serde_json::json!(Uuid::nil())
            }
            "generation" => {
                value["registry"]["connections"][0]["generation"] = serde_json::json!(0)
            }
            "account" => {
                value["registry"]["connections"][0]["accountFingerprint"] =
                    serde_json::json!("invalid")
            }
            "runtime" => value["registry"]["connections"][0]["version"] = serde_json::json!(""),
            "shape" => value["registry"]["connections"] = serde_json::Value::Null,
            _ => unreachable!(),
        }
        f.service
            .store
            .commit(KEY, row.revision, "corrupt-fixture-binding", &value, &[])
            .unwrap();
        assert!(
            f.service
                .prepare_provider_submission(&f.session, ProviderKind::Codex)
                .is_err(),
            "{corruption}"
        );
        assert!(
            f.service
                .with_provider_submission::<()>(&f.session, &binding, || panic!(
                    "corrupt binding wrote input"
                ))
                .is_err(),
            "{corruption}"
        );
    }
}
