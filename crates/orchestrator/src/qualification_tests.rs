//! Explicit synthetic files/account/policy fixtures. No provider executes and no
//! fixture can construct a production WorkerDispatch registration.
use super::*;
use crate::{
    admission::{AdmissionSetting, ProjectAdmissionPolicy},
    connections::{ConnectionCommand, ConnectionOperation},
    Actor,
};
use codeswitch_providers::{
    session::{SessionAccess, SessionProfile},
    AuthenticationState, BillingSource, ConnectionObservation,
};
use codeswitch_runner::{RunnerCommand, RunnerIoMode, RunnerPolicy};
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
const KEY: [u8; 32] = [149; 32];
struct Fixture {
    directory: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    target: QualificationTarget,
    launch: WorkerLaunchConfiguration,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let service =
            CoordinatorService::new(Store::open(root.join("qualification.db"), &KEY).unwrap());
        let session = ExecutionAuthority::new(&service.store)
            .begin_core("fixture-core", 0)
            .unwrap()
            .session;
        crate::admission::initialization::initialize_fixture(&service, &session);
        let observation = ConnectionObservation {
            provider: ProviderKind::Codex,
            installed: true,
            version: Some("0.153.4".into()),
            authentication: AuthenticationState::Authenticated,
            auth_mode: ConnectionAuthMode::Subscription,
            account_fingerprint: Some("a".repeat(64)),
            account_label: None,
            observed_at: chrono::Utc::now().to_rfc3339(),
            billing_source: BillingSource::Unknown,
            credential_precedence_verified: false,
            execution_eligible: false,
            detail: "Synthetic qualification fixture".into(),
        };
        let registry = service
            .update_connection(
                &ConnectionCommand {
                    command_id: "fixture-connect".into(),
                    expected_revision: 0,
                    actor: Actor::User,
                    operation: ConnectionOperation::Connect {
                        provider: observation.provider,
                        expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                        expected_runtime_version: "0.153.4".into(),
                    },
                },
                Some(&observation),
            )
            .unwrap();
        let connection = &registry.connections[0];
        let binding = ConnectionBinding {
            id: connection.id.parse().unwrap(),
            generation: connection.generation,
            provider: connection.provider,
            account_fingerprint: connection.account_fingerprint.clone(),
            runtime_version: connection.version.clone(),
            configuration_digest: "b".repeat(64),
        };
        let project_id = Uuid::new_v4();
        let profile_id = Uuid::new_v4();
        AdmissionService::new(&service.store)
            .update_setting(
                &session,
                "fixture-policy",
                1,
                &Actor::User,
                AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                    project_id,
                    revision: 1,
                    allowed_profiles: [profile_id].into(),
                    allow_unattended: false,
                    max_active_attempts: 1,
                    max_total_attempts: 1,
                }),
            )
            .unwrap();
        let cwd = root.join("workspace");
        std::fs::create_dir(&cwd).unwrap();
        let program = root.join("synthetic-runtime");
        let helper_path = root.join("synthetic-helper");
        for path in [&program, &helper_path] {
            // If mistakenly executed this exits unsuccessfully; tests only hash.
            std::fs::write(
                path,
                b"#!/bin/sh\nexit 99\n# Synthetic file, never provider qualification.\n",
            )
            .unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let launch = WorkerLaunchConfiguration {
            helper_path,
            command: RunnerCommand {
                program,
                arguments: vec!["app-server".into()],
                working_directory: cwd.clone(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 5000,
                max_runtime_ms: 60_000,
                stop_grace_ms: 100,
                max_output_bytes: 8192,
                io_mode: RunnerIoMode::Duplex,
            },
            profile: SessionProfile::new(
                ProviderKind::Codex,
                "0.153.4".into(),
                binding.configuration_digest.clone(),
                cwd,
                "test-model".into(),
                SessionAccess::WorkspaceWrite,
            )
            .unwrap(),
            app_version: "0.1.0".into(),
            client_message_id: Uuid::new_v4(),
            handshake_timeout: Duration::from_secs(3),
        };
        let target = QualificationTarget {
            id: Uuid::new_v4(),
            profile_id,
            job_id: Uuid::new_v4(),
            project_id,
            policy_revision: 1,
            connection: binding,
            role: AdmissionRole::Worker,
            enabled_surfaces: [ExecutionSurface::CommandTool, ExecutionSurface::FileTool].into(),
            valid_for_ms: 60_000,
        };
        Self {
            directory,
            service,
            session,
            target,
            launch,
        }
    }
    fn observe(&self) -> QualificationObservation {
        self.service
            .qualification()
            .measure_launch(
                &self.session,
                "measure-exact-launch",
                &self.target,
                &self.launch,
            )
            .unwrap()
    }
    fn save(&self) -> QualificationReadiness {
        self.service
            .qualification()
            .record_measurement(&self.session, &self.observe())
            .unwrap()
    }
}

#[test]
fn sealed_native_file_measurement_is_durable_bounded_and_never_qualifies_execution() {
    let f = Fixture::new();
    let observation = f.observe();
    let before = AdmissionService::new(&f.service.store).snapshot().unwrap();
    let ready = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert!(!ready.execution_eligible);
    assert_eq!(ready.record.observed_gates, measured_gates());
    assert_eq!(ready.record.binding.runtime.path, f.launch.command.program);
    assert_eq!(ready.record.binding.helper.path, f.launch.helper_path);
    assert_eq!(
        ready.record.binding.protocol_digest,
        f.launch.profile.digest()
    );
    assert_eq!(ready.missing_gates.len(), required_gates().len() - 2);
    assert!(ready
        .missing_gates
        .contains(&QualificationGate::CredentialPrecedence));
    assert!(ready
        .missing_gates
        .contains(&QualificationGate::StartupBeforeProfileRpc));
    assert_eq!(ready.sources.len(), 1);
    let retry = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert_eq!(value(&ready.record).unwrap(), value(&retry.record).unwrap());
    assert_eq!(ready.sources[0].event_id, retry.sources[0].event_id);
    assert!(f
        .service
        .qualification()
        .enroll_worker(
            &f.session,
            f.target.id,
            "no-enroll",
            before.revision,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable
        )
        .is_err());
    let after = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(value(&before).unwrap(), value(&after).unwrap());
    assert!(after.profiles.is_empty());
    assert!(after.attempts.is_empty());
}

#[test]
fn complete_synthetic_coverage_cannot_enroll_or_record_a_production_profile() {
    let f = Fixture::new();
    let mut observation = f.observe();
    observation.record.provenance = QualificationProvenance::Synthetic;
    observation.record.observed_gates = required_gates();
    observation.record.measurement_digest = measurement_digest(&observation.record).unwrap();
    let ready = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert!(ready.missing_gates.is_empty());
    assert_eq!(
        ready.issues,
        vec![
            QualificationIssue::Synthetic,
            QualificationIssue::CurrentInspectionUnavailable
        ]
    );
    assert!(!ready.execution_eligible);
    assert!(f
        .service
        .qualification()
        .enroll_worker(
            &f.session,
            f.target.id,
            "synthetic-enroll-refused",
            2,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable
        )
        .is_err());
    let profile = NativeExecutionProfile {
        id: f.target.profile_id,
        connection: f.target.connection.clone(),
        role: AdmissionRole::Worker,
        profile_hash: f.launch.profile.digest(),
        charge_exposure: ChargeExposure::Unknown,
        expires_at_ms: observation.record.expires_at_ms,
        credential_precedence_evidence: f.target.id,
        containment_evidence: f.target.id,
        runtime_profile_evidence: f.target.id,
        revoked: false,
    };
    let claim = NativeProfileObservation::observed_launch(
        profile,
        &f.launch.profile,
        &f.launch.command,
        &f.launch.policy,
    )
    .unwrap()
    .with_qualification(QualificationReference {
        id: f.target.id,
        measurement_digest: observation.record.measurement_digest.clone(),
    });
    assert!(AdmissionService::new(&f.service.store)
        .record_profile(&f.session, "synthetic-profile-refused", 2, claim)
        .is_err());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
}

#[test]
fn synthetic_passes_cannot_be_relabelled_as_native_file_observations() {
    let f = Fixture::new();
    let mut observation = f.observe();
    observation.record.observed_gates = required_gates();
    observation.record.measurement_digest = measurement_digest(&observation.record).unwrap();
    assert!(f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .is_err());
    assert!(f
        .service
        .qualification()
        .read_record(f.target.id)
        .unwrap()
        .is_none());
}

#[test]
fn revocation_is_authenticated_idempotent_and_measurement_retry_cannot_revive_it() {
    let f = Fixture::new();
    let observation = f.observe();
    f.service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    let revoked = f
        .service
        .qualification()
        .revoke(&f.session, f.target.id, 1, "revoke-exact")
        .unwrap();
    assert!(revoked.record.revoked);
    assert_eq!(revoked.sources.len(), 2);
    assert!(revoked.issues.contains(&QualificationIssue::Revoked));
    let retry = f
        .service
        .qualification()
        .revoke(&f.session, f.target.id, 1, "revoke-exact")
        .unwrap();
    assert_eq!(
        value(&retry.record).unwrap(),
        value(&revoked.record).unwrap()
    );
    assert!(
        f.service
            .qualification()
            .record_measurement(&f.session, &observation)
            .unwrap()
            .record
            .revoked
    );
    assert!(f
        .service
        .qualification()
        .revoke(&f.session, f.target.id, 2, "other-revoke")
        .is_err());
}

#[test]
fn restart_preserves_evidence_but_never_reconstructs_registration_or_measurement_owner() {
    let f = Fixture::new();
    let observation = f.observe();
    let saved = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    let path = f.directory.path().join("qualification.db");
    let store = Store::open(path, &KEY).unwrap();
    let revision = ExecutionAuthority::new(&store).snapshot().unwrap().revision;
    let session = ExecutionAuthority::new(&store)
        .begin_core("replacement-core", revision)
        .unwrap()
        .session;
    assert!(f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .is_err());
    assert!(QualificationService::new(&store)
        .record_measurement(&session, &observation)
        .is_err());
    let reopened = QualificationService::new(&store)
        .inspect(&session, f.target.id)
        .unwrap();
    assert_eq!(
        value(&saved.record).unwrap(),
        value(&reopened.record).unwrap()
    );
    assert!(!reopened.execution_eligible);
    assert!(AdmissionService::new(&store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
}

#[test]
fn runtime_helper_scope_account_and_policy_changes_invalidate_readiness() {
    for changed in ["runtime", "helper", "scope", "account", "policy"] {
        let f = Fixture::new();
        f.save();
        let expected = match changed {
            "runtime" | "helper" => {
                let path = if changed == "runtime" {
                    &f.launch.command.program
                } else {
                    &f.launch.helper_path
                };
                std::fs::write(path, b"changed file bytes").unwrap();
                QualificationIssue::FilesChanged
            }
            "scope" => {
                std::fs::rename(
                    f.launch.profile.cwd(),
                    f.directory.path().join("old-workspace"),
                )
                .unwrap();
                std::fs::create_dir(f.launch.profile.cwd()).unwrap();
                QualificationIssue::ScopeChanged
            }
            "account" => {
                f.service
                    .update_connection(
                        &ConnectionCommand {
                            command_id: "disconnect".into(),
                            expected_revision: 1,
                            actor: Actor::User,
                            operation: ConnectionOperation::Disconnect {
                                provider: ProviderKind::Codex,
                            },
                        },
                        None,
                    )
                    .unwrap();
                QualificationIssue::AccountChanged
            }
            _ => {
                AdmissionService::new(&f.service.store)
                    .update_setting(
                        &f.session,
                        "policy-change",
                        1,
                        &Actor::User,
                        AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
                            project_id: f.target.project_id,
                            revision: 2,
                            allowed_profiles: [f.target.profile_id].into(),
                            allow_unattended: false,
                            max_active_attempts: 1,
                            max_total_attempts: 1,
                        }),
                    )
                    .unwrap();
                QualificationIssue::PolicyChanged
            }
        };
        let ready = f
            .service
            .qualification()
            .inspect(&f.session, f.target.id)
            .unwrap();
        assert!(ready.issues.contains(&expected), "{changed}");
        assert!(!ready.execution_eligible);
    }
}

#[test]
fn exact_launch_rejects_changed_environment_protocol_helper_or_policy() {
    let f = Fixture::new();
    let ready = f.save();
    for variant in 0..5 {
        let mut launch = f.launch.clone();
        match variant {
            0 => {
                launch
                    .command
                    .environment
                    .insert("FIXTURE_SETTING".into(), "changed".into());
            }
            1 => launch.policy.max_runtime_ms += 1,
            2 => launch.helper_path = launch.command.program.clone(),
            3 => launch.handshake_timeout += Duration::from_secs(1),
            _ => {
                launch.profile = SessionProfile::new(
                    ProviderKind::Codex,
                    "0.153.4".into(),
                    "c".repeat(64),
                    launch.profile.cwd().into(),
                    "test-model".into(),
                    SessionAccess::WorkspaceWrite,
                )
                .unwrap()
            }
        }
        assert!(f
            .service
            .qualification()
            .match_launch(&ready.record, &launch)
            .is_err());
    }
}

#[test]
fn original_command_receipts_reject_projection_substitution_even_with_recomputed_digest() {
    let f = Fixture::new();
    let mut record = f.save().record;
    record.binding.protocol_digest = "c".repeat(64);
    record.revision = 2;
    record.revoked = true;
    record.revocation_command = Some("fixture-forged-projection".into());
    record.measurement_digest = measurement_digest(&record).unwrap();
    // Fixture commits a replacement projection but cannot replace the original
    // measurement command receipt or impersonate its authenticated source.
    f.service
        .store
        .commit_guarded(
            &key(record.id),
            1,
            "fixture-forged-projection",
            &value(&record).unwrap(),
            &[],
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .qualification()
        .inspect(&f.session, f.target.id)
        .is_err());
}

#[test]
fn immutable_measurement_identity_rejects_changed_target_under_the_same_id() {
    let f = Fixture::new();
    let original = f.observe();
    f.service
        .qualification()
        .record_measurement(&f.session, &original)
        .unwrap();
    let mut changed = f.observe();
    changed.record.binding.job_id = Uuid::new_v4();
    changed.record.measurement_digest = measurement_digest(&changed.record).unwrap();
    assert!(f
        .service
        .qualification()
        .record_measurement(&f.session, &changed)
        .is_err());
}

#[test]
fn concurrent_exact_measurement_commits_one_authenticated_record() {
    let f = Fixture::new();
    let observation = Arc::new(f.observe());
    let path = f.directory.path().join("qualification.db");
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let observation = Arc::clone(&observation);
                let session = f.session.clone();
                let path = path.clone();
                scope.spawn(move || {
                    let store = Store::open(path, &KEY).unwrap();
                    QualificationService::new(&store)
                        .record_measurement(&session, &observation)
                        .unwrap()
                        .sources[0]
                        .event_id
                        .clone()
                })
            })
            .collect();
        let values: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(values[0], values[1]);
    });
}

#[test]
fn expired_observation_and_unbounded_lifetime_are_refused_before_writes() {
    let f = Fixture::new();
    let mut expired = f.observe();
    expired.record.provenance = QualificationProvenance::Synthetic;
    expired.record.measured_at_ms = now() - 2000;
    expired.record.expires_at_ms = now() - 1000;
    expired.record.measurement_digest = measurement_digest(&expired.record).unwrap();
    assert!(f
        .service
        .qualification()
        .record_measurement(&f.session, &expired)
        .is_err());
    assert!(f
        .service
        .qualification()
        .read_record(f.target.id)
        .unwrap()
        .is_none());
    let saved = f.save();
    let expires = saved.record.expires_at_ms;
    let expired_readiness = f
        .service
        .qualification()
        .readiness_at(saved.record, saved.sources, expires)
        .unwrap();
    assert!(expired_readiness
        .issues
        .contains(&QualificationIssue::Expired));
    assert!(!expired_readiness.execution_eligible);
    let mut target = f.target.clone();
    target.valid_for_ms = MAX_AGE_MS + 1;
    assert!(f
        .service
        .qualification()
        .measure_launch(&f.session, "unbounded-measurement", &target, &f.launch)
        .is_err());
}

#[test]
fn incomplete_qualification_reference_is_rejected_at_the_profile_write_gate() {
    let f = Fixture::new();
    let measured = f.save();
    let profile = NativeExecutionProfile {
        id: f.target.profile_id,
        connection: f.target.connection.clone(),
        role: AdmissionRole::Worker,
        profile_hash: f.launch.profile.digest(),
        charge_exposure: ChargeExposure::Unknown,
        expires_at_ms: measured.record.expires_at_ms,
        credential_precedence_evidence: f.target.id,
        containment_evidence: f.target.id,
        runtime_profile_evidence: f.target.id,
        revoked: false,
    };
    let observation = NativeProfileObservation::observed_launch(
        profile,
        &f.launch.profile,
        &f.launch.command,
        &f.launch.policy,
    )
    .unwrap()
    .with_qualification(QualificationReference {
        id: f.target.id,
        measurement_digest: measured.record.measurement_digest,
    });
    assert!(AdmissionService::new(&f.service.store)
        .record_profile(&f.session, "incomplete-reference", 2, observation)
        .is_err());
    let admission = AdmissionService::new(&f.service.store).snapshot().unwrap();
    assert_eq!(admission.revision, 2);
    assert!(admission.profiles.is_empty());
}

#[test]
fn legacy_rust_fixture_profile_cannot_create_a_sealed_desktop_registration() {
    let f = Fixture::new();
    let measured = f.save();
    // Existing low-level Rust fixture compatibility remains explicit. This is
    // not a production enrollment API and cannot populate WorkerDispatch.
    let profile = NativeExecutionProfile {
        id: f.target.profile_id,
        connection: f.target.connection.clone(),
        role: AdmissionRole::Worker,
        profile_hash: f.launch.profile.digest(),
        charge_exposure: ChargeExposure::Unknown,
        expires_at_ms: measured.record.expires_at_ms,
        credential_precedence_evidence: Uuid::new_v4(),
        containment_evidence: Uuid::new_v4(),
        runtime_profile_evidence: Uuid::new_v4(),
        revoked: false,
    };
    let legacy = NativeProfileObservation::observed_launch(
        profile,
        &f.launch.profile,
        &f.launch.command,
        &f.launch.policy,
    )
    .unwrap();
    let registered = AdmissionService::new(&f.service.store)
        .record_profile(&f.session, "legacy-fixture-only", 2, legacy)
        .unwrap();
    assert!(registered.profiles[&f.target.profile_id]
        .qualification
        .is_none());
    assert!(f
        .service
        .qualification()
        .enroll_worker(
            &f.session,
            f.target.id,
            "legacy-cannot-register",
            registered.revision,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable
        )
        .is_err());
    assert!(f
        .service
        .qualification()
        .enroll_worker(
            &f.session,
            Uuid::new_v4(),
            "missing-cannot-register",
            registered.revision,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable
        )
        .is_err());
    assert_eq!(
        AdmissionService::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        registered.revision
    );
}

#[test]
fn actual_measurement_and_revocation_are_project_owned_and_close_cold_source_coverage() {
    let f = Fixture::new();
    let first = f.save();
    assert!(first
        .sources
        .iter()
        .all(|source| source.project_ownership_authenticated));
    let revoked = f
        .service
        .qualification()
        .revoke(&f.session, f.target.id, 1, "owned-revocation")
        .unwrap();
    assert!(!revoked.execution_eligible);
    assert!(revoked
        .sources
        .iter()
        .all(|source| source.project_ownership_authenticated));
    let cold = Store::open(f.directory.path().join("qualification.db"), &KEY).unwrap();
    let gate = cold.dispatch_guard().unwrap();
    let mut run = cold
        .prepare_native_namespace_current_with_dispatch(
            &gate,
            codeswitch_storage::NativeNamespaceSelection::Admission,
        )
        .unwrap()
        .unwrap();
    for _ in 0..4096 {
        if run.progress().complete {
            break;
        }
        cold.advance_native_namespace_current_with_dispatch(&gate, &mut run)
            .unwrap();
    }
    assert!(run.progress().complete);
    assert!(cold
        .read_native_namespace_current_with_dispatch(
            &gate,
            codeswitch_storage::NativeNamespaceSelection::Admission
        )
        .unwrap()
        .is_some());
    let original = cold
        .read_native_qualification_original(
            f.target.project_id,
            f.target.id,
            &first.record.command_id,
            1,
        )
        .unwrap()
        .unwrap();
    assert_eq!(original.evidence.projection, value(&first.record).unwrap());
    assert!(original.project_owned);
}

#[test]
fn real_legacy_measurement_retry_after_owned_revocation_preserves_unproven_scope() {
    let f = Fixture::new();
    let observation = f.observe();
    let service = f.service.qualification();
    let gate = f.service.store.dispatch_guard().unwrap();
    let mut guards = service
        .current_binding(
            &observation.record.binding.connection,
            f.target.project_id,
            f.target.policy_revision,
            f.target.profile_id,
        )
        .unwrap();
    guards.push(service.current(&f.session).unwrap());
    f.service
        .store
        .commit_guarded_with_dispatch(
            &gate,
            &key(f.target.id),
            0,
            &observation.record.command_id,
            &value(&observation.record).unwrap(),
            &[event(&observation.record).unwrap()],
            &guards,
        )
        .unwrap();
    drop(gate);
    let legacy = service.inspect(&f.session, f.target.id).unwrap();
    assert!(!legacy.sources[0].project_ownership_authenticated);
    assert!(legacy
        .issues
        .contains(&QualificationIssue::UnprovenLegacyOwnership));
    let revoked = service
        .revoke(&f.session, f.target.id, 1, "revoke-legacy")
        .unwrap();
    let retried = service
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert_eq!(
        value(&retried.record).unwrap(),
        value(&revoked.record).unwrap()
    );
    assert!(!retried.execution_eligible);
    assert!(!retried.sources[0].project_ownership_authenticated);
    assert!(retried.sources[1].project_ownership_authenticated);
}

fn collect_current(f: &Fixture, owner: &mut QualificationCurrentInspection) {
    for _ in 0..4096 {
        if owner.progress().complete {
            return;
        }
        f.service
            .qualification()
            .advance_current_inspection(&f.session, owner)
            .unwrap();
    }
    panic!("bounded qualification source fixture did not complete");
}
#[test]
fn actual_current_inspection_is_read_only_and_cannot_qualify_file_measurements() {
    let f = Fixture::new();
    let saved = f.save();
    assert!(saved
        .issues
        .contains(&QualificationIssue::CurrentInspectionUnavailable));
    let before = f
        .service
        .store
        .command_ids_page(&key(f.target.id), None, None, 128)
        .unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut owner = f
        .service
        .qualification()
        .prepare_current_inspection(&f.session, f.target.id, stop)
        .unwrap();
    collect_current(&f, &mut owner);
    let ready = f
        .service
        .qualification()
        .finish_current_inspection(&f.session, &mut owner)
        .unwrap();
    assert!(!ready.execution_eligible);
    assert!(ready
        .issues
        .contains(&QualificationIssue::MissingNativeEvidence));
    assert!(!ready
        .issues
        .contains(&QualificationIssue::CurrentInspectionUnavailable));
    assert_eq!(
        before,
        f.service
            .store
            .command_ids_page(&key(f.target.id), None, None, 128)
            .unwrap()
    );
    assert!(f
        .service
        .qualification()
        .finish_current_inspection(&f.session, &mut owner)
        .is_err());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
}
#[test]
fn original_qualification_inspection_stop_and_replaced_store_cannot_finish() {
    let f = Fixture::new();
    f.save();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut stopped = f
        .service
        .qualification()
        .prepare_current_inspection(&f.session, f.target.id, Arc::clone(&stop))
        .unwrap();
    stop.store(true, std::sync::atomic::Ordering::Release);
    assert!(f
        .service
        .qualification()
        .advance_current_inspection(&f.session, &mut stopped)
        .is_err());
    assert!(stopped.progress().interrupted);
    assert!(f
        .service
        .qualification()
        .finish_current_inspection(&f.session, &mut stopped)
        .is_err());
    let mut original = f
        .service
        .qualification()
        .prepare_current_inspection(
            &f.session,
            f.target.id,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();
    collect_current(&f, &mut original);
    let replacement = Store::open(f.directory.path().join("qualification.db"), &KEY).unwrap();
    assert!(QualificationService::new(&replacement)
        .finish_current_inspection(&f.session, &mut original)
        .is_err());
    assert!(original.progress().interrupted);
    assert!(
        !f.service
            .qualification()
            .inspect(&f.session, f.target.id)
            .unwrap()
            .execution_eligible
    );
}
#[test]
fn retained_current_inspection_cannot_publish_an_older_result_after_native_revocation() {
    let f = Fixture::new();
    f.save();
    let mut original = f
        .service
        .qualification()
        .prepare_current_inspection(
            &f.session,
            f.target.id,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();
    collect_current(&f, &mut original);
    let revoked = f
        .service
        .qualification()
        .revoke(&f.session, f.target.id, 1, "current-revoke")
        .unwrap();
    assert!(revoked.record.revoked);
    assert!(!revoked
        .issues
        .contains(&QualificationIssue::CurrentInspectionUnavailable));
    assert!(f
        .service
        .qualification()
        .finish_current_inspection(&f.session, &mut original)
        .is_err());
    assert!(
        f.service
            .qualification()
            .inspect(&f.session, f.target.id)
            .unwrap()
            .record
            .revoked
    );
}
