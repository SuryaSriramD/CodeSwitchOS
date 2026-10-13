use super::*;
use codeswitch_providers::{BillingSource, ConnectionObservation};
use std::cell::Cell;

struct Fixture {
    _directory: tempfile::TempDir,
    _provider_lock: codeswitch_storage::RetainedApplicationLock,
    service: CoordinatorService,
    session: CoreSession,
    project: Uuid,
    runtime: codeswitch_providers::qualification::RuntimeFileMeasurement,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let (service, session, provider_lock) =
            crate::connections::current::tests::fixture_service(directory.path(), &[41; 32]);
        service
            .install_runtime_policy(
                Uuid::new_v4(),
                &crate::runtime_policy::tests::sign(crate::runtime_policy::tests::payload(1, true)),
            )
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        let runtime_path = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("synthetic-runtime");
        std::fs::write(&runtime_path, b"#!/bin/sh\nexit 99\n").unwrap();
        std::fs::set_permissions(&runtime_path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runtime =
            codeswitch_providers::qualification::measure_runtime_file(&runtime_path).unwrap();
        let project = service
            .execute(crate::Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: crate::Operation::CreateProject {
                    name: "Submission policy fixture".into(),
                    root_path: directory.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let project = Uuid::parse_str(&project.id).unwrap();
        Self {
            project,
            runtime,
            _directory: directory,
            _provider_lock: provider_lock,
            service,
            session,
        }
    }
    fn prepare(&self, provider: ProviderKind) -> Result<ProviderSubmissionBinding> {
        self.service.prepare_provider_submission(
            &self.session,
            provider,
            Uuid::new_v4(),
            self.project,
            "fixture-runtime",
            &self.runtime,
        )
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
fn signed_policy_does_not_implicitly_enroll_an_existing_chat() {
    let f = Fixture::new();
    let binding = f.prepare(ProviderKind::Codex).unwrap();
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
        let binding = f.prepare(provider).unwrap();
        let writes = Cell::new(0);
        f.service
            .with_provider_submission(&f.session, &binding, || {
                writes.set(1);
                Ok(())
            })
            .unwrap();
        f.disconnect(provider);
        assert!(f.prepare(provider).is_err());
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
    let binding = f.prepare(ProviderKind::Codex).unwrap();
    f.disconnect(ProviderKind::Codex);
    f.connect(ProviderKind::Codex, 'a');
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("old input submitted"))
        .is_err());
    let fresh = f.prepare(ProviderKind::Codex).unwrap();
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
        let binding = f.prepare(ProviderKind::Claude).unwrap();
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
    let binding = f.prepare(ProviderKind::Codex).unwrap();
    f.connect(ProviderKind::Claude, 'b');
    f.disconnect(ProviderKind::Claude);
    f.service
        .with_provider_submission(&f.session, &binding, || Ok(()))
        .unwrap();
}

#[test]
fn restart_invalidates_even_a_never_enrolled_in_memory_binding() {
    let f = Fixture::new();
    let binding = f.prepare(ProviderKind::Codex).unwrap();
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
        let binding = f.prepare(ProviderKind::Codex).unwrap();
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
        // Activated provider state refuses generic writes. Corrupt the actual
        // SQLCipher projection directly; do not manufacture a native receipt.
        let database = rusqlite::Connection::open(f._directory.path().join("projects.db")).unwrap();
        database
            .pragma_update(None, "key", format!("x'{}'", "29".repeat(32)))
            .unwrap();
        let commands: u64 = database
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            database
                .execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    rusqlite::params![
                        row.revision + 1,
                        serde_json::to_string(&value).unwrap(),
                        KEY
                    ],
                )
                .unwrap(),
            1
        );
        assert!(f.prepare(ProviderKind::Codex).is_err(), "{corruption}");
        assert!(
            f.service
                .with_provider_submission::<()>(&f.session, &binding, || panic!(
                    "corrupt binding wrote input"
                ))
                .is_err(),
            "{corruption}"
        );
        assert_eq!(
            database
                .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            commands
        );
    }
}

#[test]
fn signed_disable_fences_queued_binding_and_later_allow_cannot_revive_it() {
    use crate::runtime_policy::tests::{payload, sign};
    let f = Fixture::new();
    let binding = f.prepare(ProviderKind::Codex).unwrap();
    f.service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(2, false)))
        .unwrap();
    assert!(f.prepare(ProviderKind::Codex).is_err());
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("disabled input"))
        .is_err());
    f.service
        .install_runtime_policy(Uuid::new_v4(), &sign(payload(3, true)))
        .unwrap();
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("old generation revived"))
        .is_err());
    let fresh = f.prepare(ProviderKind::Codex).unwrap();
    f.service
        .with_provider_submission(&f.session, &fresh, || Ok(()))
        .unwrap();
}
#[test]
fn measured_runtime_replacement_and_original_request_rebinding_are_refused() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let binding = f
        .service
        .prepare_provider_submission(
            &f.session,
            ProviderKind::Codex,
            id,
            f.project,
            "fixture-runtime",
            &f.runtime,
        )
        .unwrap();
    f.connect(ProviderKind::Codex, 'a');
    assert!(f
        .service
        .prepare_provider_submission(
            &f.session,
            ProviderKind::Codex,
            id,
            f.project,
            "fixture-runtime",
            &f.runtime
        )
        .is_err());
    std::fs::write(&f.runtime.runtime().path, b"replacement").unwrap();
    assert!(f
        .service
        .with_provider_submission::<()>(&f.session, &binding, || panic!("changed runtime"))
        .is_err());
    assert!(f.prepare(ProviderKind::Codex).is_err());
}

#[test]
fn missing_or_reverted_registry_never_submits_signed_in_original_and_keeps_history() {
    for missing in [false, true] {
        let f = Fixture::new();
        f.connect(ProviderKind::Codex, 'a');
        let binding = f.prepare(ProviderKind::Codex).unwrap();
        let c = rusqlite::Connection::open(f._directory.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "29".repeat(32)))
            .unwrap();
        let saved: (u64, String) = c
            .query_row(
                "SELECT revision,value_json FROM projections WHERE projection_key=?1",
                [KEY],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let index:(String,String,String)=c.query_row("SELECT content_hash,ownership_json,origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[KEY],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        f.disconnect(ProviderKind::Codex);
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if missing {
            assert_eq!(
                c.execute("DELETE FROM projections WHERE projection_key=?1", [KEY])
                    .unwrap(),
                1
            );
            assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[KEY]).unwrap(),1);
        } else {
            assert_eq!(
                c.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    rusqlite::params![saved.0, saved.1, KEY]
                )
                .unwrap(),
                1
            );
            assert_eq!(c.execute("UPDATE data_inventory_records SET content_hash=?1,ownership_json=?2,origin_command_id=?3 WHERE record_kind='projection' AND record_id=?4",rusqlite::params![index.0,index.1,index.2,KEY]).unwrap(),1);
        }
        let count: usize = c
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap();
        let writes = Cell::new(0);
        assert!(f
            .service
            .with_provider_submission(&f.session, &binding, || {
                writes.set(writes.get() + 1);
                Ok(())
            })
            .is_err());
        assert!(f.prepare(ProviderKind::Codex).is_err());
        assert_eq!(writes.get(), 0);
        let history = f
            .service
            .connection_history(ConnectionHistoryRequest::default())
            .unwrap();
        assert!(history.historical);
        assert_eq!(history.entries.len(), 3);
        assert_eq!(
            history.entries.last().unwrap().registry.connections[0].status,
            ConnectionStatus::Disconnected
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM commands", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            count
        );
    }
}
