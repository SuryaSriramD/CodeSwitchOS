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
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, time::Duration};
const KEY: [u8; 32] = [149; 32];
pub(crate) struct Fixture {
    directory: tempfile::TempDir,
    _application_lock: codeswitch_storage::RetainedApplicationLock,
    pub(crate) service: CoordinatorService,
    pub(crate) session: CoreSession,
    pub(crate) target: QualificationTarget,
    pub(crate) launch: WorkerLaunchConfiguration,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = directory.path().canonicalize().unwrap();
        let (mut service, session, application_lock) =
            crate::connections::current::tests::fixture_service(&root, &KEY);
        service.runtime_policy_trust = crate::runtime_policy::PRODUCTION_TRUST;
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
                    expected_revision: service.connections().unwrap().revision,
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
        let cwd = root.join("workspace");
        std::fs::create_dir(&cwd).unwrap();
        let project_id = service
            .execute(crate::Command {
                command_id: "qualification-project".into(),
                expected_revision: service.snapshot().unwrap().revision,
                actor: Actor::User,
                operation: crate::Operation::CreateProject {
                    name: "Qualification fixture".into(),
                    root_path: cwd.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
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
                SessionAccess::ReadOnly,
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
            role: AdmissionRole::Supervisor,
            enabled_surfaces: [ExecutionSurface::CommandTool, ExecutionSurface::FileTool].into(),
            valid_for_ms: 60_000,
        };
        Self {
            directory,
            _application_lock: application_lock,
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
    pub(crate) fn save(&self) -> QualificationReadiness {
        self.service
            .qualification()
            .record_measurement(&self.session, &self.observe())
            .unwrap()
    }
}

impl Fixture {
    pub(crate) fn unqualified_registration(&self) -> QualifiedSupervisorRegistration {
        let ready = self.save();
        QualifiedSupervisorRegistration {
            reference: QualificationReference {
                id: self.target.id,
                measurement_digest: ready.record.measurement_digest,
            },
            project_id: self.target.project_id,
            policy_revision: self.target.policy_revision,
            profile_id: self.target.profile_id,
            launch: self.launch.clone(),
            acknowledgment_capability: AcknowledgmentCapability::Unavailable,
        }
    }
}
#[test]
fn supervisor_file_measurement_cannot_enroll_or_register_an_active_run() {
    let f = Fixture::new();
    let ready = f.save();
    let before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(!ready.execution_eligible);
    assert!(f
        .service
        .qualification()
        .enroll_supervisor(
            &f.session,
            f.target.id,
            "no-enrollment",
            2,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable
        )
        .is_err());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
    assert_eq!(
        value(&before).unwrap(),
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
}
#[test]
fn supervisor_legacy_job_is_inert_measurement_metadata() {
    let f = Fixture::new();
    let ready = f.save();
    assert_eq!(ready.record.binding.job_id, f.target.job_id);
    assert_eq!(ready.record.binding.role, AdmissionRole::Supervisor);
    assert!(!ready.record.binding.workspace_write);
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .runs
        .is_empty());
    assert!(ready
        .missing_gates
        .contains(&QualificationGate::DescendantLifecycle));
}
#[test]
fn fake_registration_from_file_only_record_still_fails_validation() {
    let f = Fixture::new();
    let registration = f.unqualified_registration();
    assert!(f
        .service
        .qualification()
        .validate_supervisor_registration(&f.session, &registration)
        .is_err());
    assert!(f.directory.path().exists());
}

#[test]
fn restricted_supervisor_requires_every_gate_except_native_build_tools() {
    let f = Fixture::new();
    let ready = f.save();
    let mut expected = required_gates();
    assert_eq!(expected.len(), 17);
    assert!(expected.remove(&QualificationGate::NativeBuildTools));
    assert_eq!(required_gates_for(&ready.record.binding), expected);
    assert_eq!(ready.record.observed_gates, measured_gates());
    assert_eq!(ready.missing_gates.len(), 14);
    assert_eq!(
        ready.missing_gates,
        expected
            .difference(&measured_gates())
            .copied()
            .collect::<Vec<_>>()
    );
    assert!(ready
        .issues
        .contains(&QualificationIssue::MissingNativeEvidence));
    assert!(!ready.execution_eligible);
}

#[test]
fn worker_and_writable_supervisor_keep_native_build_requirement() {
    let mut worker = Fixture::new();
    worker.target.role = AdmissionRole::Worker;
    let ready = worker.save();
    assert!(!ready.record.binding.workspace_write);
    assert_eq!(required_gates_for(&ready.record.binding), required_gates());
    assert_eq!(ready.missing_gates.len(), 15);
    assert!(ready
        .missing_gates
        .contains(&QualificationGate::NativeBuildTools));
    assert!(!ready.execution_eligible);

    // Exercise the applicability function with inert binding data; a writable
    // supervisor still cannot be measured or enrolled through the real API.
    let supervisor = Fixture::new();
    let mut binding = supervisor.observe().record.binding;
    binding.workspace_write = true;
    assert_eq!(required_gates_for(&binding), required_gates());
    let mut launch = supervisor.launch.clone();
    launch.profile = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        supervisor.target.connection.configuration_digest.clone(),
        launch.command.working_directory.clone(),
        "test-model".into(),
        SessionAccess::WorkspaceWrite,
    )
    .unwrap();
    assert!(supervisor
        .service
        .qualification()
        .measure_launch(
            &supervisor.session,
            "writable-supervisor-refused",
            &supervisor.target,
            &launch,
        )
        .is_err());
}

#[test]
fn supervisor_measurement_retry_and_reopen_preserve_original_evidence() {
    let f = Fixture::new();
    let observation = f.observe();
    let original = value(&observation.record).unwrap();
    let saved = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    let retry = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert_eq!(value(&saved.record).unwrap(), original);
    assert_eq!(value(&retry.record).unwrap(), original);
    assert_eq!(
        value(&retry.sources).unwrap(),
        value(&saved.sources).unwrap()
    );
    assert_eq!(retry.missing_gates, saved.missing_gates);

    let store = Store::open(f.directory.path().join("projects.db"), &KEY).unwrap();
    let revision = ExecutionAuthority::new(&store).snapshot().unwrap().revision;
    let session = ExecutionAuthority::new(&store)
        .begin_core("supervisor-reopened-core", revision)
        .unwrap()
        .session;
    let reopened = QualificationService::new(&store)
        .inspect(&session, f.target.id)
        .unwrap();
    assert_eq!(value(&reopened.record).unwrap(), original);
    assert_eq!(
        value(&reopened.sources).unwrap(),
        value(&saved.sources).unwrap()
    );
    assert_eq!(reopened.missing_gates, saved.missing_gates);
    assert!(!reopened.execution_eligible);
    assert!(reopened
        .issues
        .contains(&QualificationIssue::ProviderInspectionUnavailable));
    assert!(reopened
        .issues
        .contains(&QualificationIssue::AdmissionInspectionUnavailable));
    super::tests::warm_readiness_inputs(&store);
    assert!(AdmissionService::new(&store)
        .snapshot()
        .unwrap()
        .profiles
        .is_empty());
}

#[test]
fn complete_synthetic_supervisor_coverage_cannot_enroll_or_register() {
    let f = Fixture::new();
    let mut observation = f.observe();
    observation.record.provenance = QualificationProvenance::Synthetic;
    observation.record.observed_gates = required_gates_for(&observation.record.binding);
    observation.record.measurement_digest = measurement_digest(&observation.record).unwrap();
    let before = value(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap();
    let ready = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    assert_eq!(ready.record.observed_gates.len(), 16);
    assert!(ready.missing_gates.is_empty());
    assert_eq!(
        ready.issues,
        vec![
            QualificationIssue::Synthetic,
            QualificationIssue::CurrentInspectionUnavailable,
        ]
    );
    assert!(!ready.execution_eligible);
    assert!(f
        .service
        .qualification()
        .enroll_supervisor(
            &f.session,
            f.target.id,
            "synthetic-supervisor-enroll-refused",
            2,
            f.launch.clone(),
            AcknowledgmentCapability::Unavailable,
        )
        .is_err());
    // Deliberately forge only the inert registration wrapper in this private
    // test. Its real validation must still reject synthetic source evidence.
    let registration = QualifiedSupervisorRegistration {
        reference: QualificationReference {
            id: f.target.id,
            measurement_digest: ready.record.measurement_digest,
        },
        project_id: f.target.project_id,
        policy_revision: f.target.policy_revision,
        profile_id: f.target.profile_id,
        launch: f.launch.clone(),
        acknowledgment_capability: AcknowledgmentCapability::Unavailable,
    };
    assert!(f
        .service
        .qualification()
        .validate_supervisor_registration(&f.session, &registration)
        .is_err());
    assert_eq!(
        value(&AdmissionService::new(&f.service.store).snapshot().unwrap()).unwrap(),
        before
    );
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .runs
        .is_empty());
}

#[test]
fn historical_supervisor_build_observations_remain_readable_and_synthetic() {
    let f = Fixture::new();
    let mut observation = f.observe();
    observation.record.provenance = QualificationProvenance::Synthetic;
    // This is the original full catalog, not the new role-derived requirement.
    observation.record.observed_gates = required_gates();
    observation.record.measurement_digest = measurement_digest(&observation.record).unwrap();
    let original = value(&observation.record).unwrap();
    let saved = f
        .service
        .qualification()
        .record_measurement(&f.session, &observation)
        .unwrap();
    let store = Store::open(f.directory.path().join("projects.db"), &KEY).unwrap();
    let reopened = QualificationService::new(&store)
        .inspect(&f.session, f.target.id)
        .unwrap();
    assert_eq!(value(&reopened.record).unwrap(), original);
    assert_eq!(
        value(&reopened.sources).unwrap(),
        value(&saved.sources).unwrap()
    );
    assert!(reopened
        .record
        .observed_gates
        .contains(&QualificationGate::NativeBuildTools));
    assert_eq!(reopened.record.observed_gates.len(), 17);
    assert!(reopened.missing_gates.is_empty());
    assert_eq!(
        reopened.issues,
        vec![
            QualificationIssue::Synthetic,
            QualificationIssue::CurrentInspectionUnavailable,
            QualificationIssue::ProviderInspectionUnavailable,
            QualificationIssue::AdmissionInspectionUnavailable,
        ]
    );
    assert!(!reopened.execution_eligible);
}

#[test]
fn disabled_surface_declarations_do_not_reduce_supervisor_gate_requirements() {
    for surfaces in [
        BTreeSet::new(),
        [ExecutionSurface::CommandTool, ExecutionSurface::FileTool].into(),
        [
            ExecutionSurface::CommandTool,
            ExecutionSurface::FileTool,
            ExecutionSurface::Hooks,
            ExecutionSurface::Mcp,
            ExecutionSurface::Browser,
            ExecutionSurface::NativeChildren,
        ]
        .into(),
    ] {
        let mut f = Fixture::new();
        f.target.enabled_surfaces = surfaces;
        let ready = f.save();
        let mut expected = required_gates();
        assert!(expected.remove(&QualificationGate::NativeBuildTools));
        assert_eq!(required_gates_for(&ready.record.binding), expected);
        assert_eq!(
            ready.missing_gates,
            expected
                .difference(&measured_gates())
                .copied()
                .collect::<Vec<_>>()
        );
        assert!(!ready.execution_eligible);
    }
}

// Only tests can replace an intentionally ineligible fixture reference. This
// never promotes its gates or creates a production-successful registration.
pub(crate) fn changed_reference(
    registration: &QualifiedSupervisorRegistration,
    change_id: bool,
) -> QualifiedSupervisorRegistration {
    let mut changed = registration.clone();
    if change_id {
        changed.reference.id = Uuid::new_v4();
    } else {
        changed.reference.measurement_digest = "f".repeat(64);
    }
    changed
}
