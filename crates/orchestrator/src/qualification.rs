//! Authenticated qualification evidence and a fail-closed enrollment boundary.
//! The implemented native producer measures launch files only. Its observations
//! do not satisfy account, permissions, lifecycle or tool-scope qualification.
//! No renderer DTO, restored report or synthetic receipt can create eligibility.
use crate::{
    admission::{
        self, AdmissionRole, AdmissionService, NativeExecutionProfile, NativeProfileObservation,
        RegisteredExecutionProfile,
    },
    connections::{self, ConnectionStatus},
    context_delivery::AcknowledgmentCapability,
    execution::{self, ConnectionBinding, CoreSession, ExecutionAuthority, PhysicalScope},
    native_worker::WorkerLaunchConfiguration,
    service::CoordinatorService,
    worker_request::TrustedWorkerConfiguration,
    Error, Result,
};
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable,
    qualification::{measure_launch_files, verify_file_identity},
    ChargeExposure, ConnectionAuthMode, ProviderKind,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent, ProjectionGuard, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "qualification_current.rs"]
mod current;
pub use current::QualificationCurrentInspection;

#[path = "qualification_reviewer.rs"]
mod reviewer;
pub use reviewer::QualifiedReviewerRegistration;

const SCOPE: &str = "application:native-qualification";
const MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationGate {
    RuntimeFileMeasured,
    RunnerHelperMeasured,
    ExactInvocationIdentity,
    EffectiveConfiguration,
    OfficialAccountIdentity,
    CredentialPrecedence,
    SubscriptionBillingPath,
    StartupBeforeProfileRpc,
    CommandToolContainment,
    FileToolContainment,
    ProtectedPathsAndRedirects,
    CacheAndTemporaryPaths,
    NetworkBoundary,
    OptionalSurfaceControls,
    DescendantLifecycle,
    NativeBuildTools,
    PriorUserToolScope,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionSurface {
    CommandTool,
    FileTool,
    Hooks,
    Mcp,
    Browser,
    NativeChildren,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationProvenance {
    NativeFileMeasurement,
    Synthetic,
}

/// Trusted Rust selection, not evidence or permission. No Deserialize/IPC input.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationTarget {
    pub id: Uuid,
    pub profile_id: Uuid,
    pub job_id: Uuid,
    pub project_id: Uuid,
    pub policy_revision: u64,
    pub connection: ConnectionBinding,
    pub role: AdmissionRole,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
    pub valid_for_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationBinding {
    pub profile_id: Uuid,
    pub job_id: Uuid,
    pub project_id: Uuid,
    pub policy_revision: u64,
    pub connection: ConnectionBinding,
    pub role: AdmissionRole,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
    pub protocol_digest: String,
    pub launch_digest: String,
    pub working_directory: PhysicalScope,
    pub workspace_write: bool,
    pub runtime: MeasuredExecutable,
    pub helper: MeasuredExecutable,
    pub app_version: String,
    pub handshake_timeout_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationReference {
    pub id: Uuid,
    pub measurement_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationRecord {
    pub id: Uuid,
    pub revision: u64,
    pub command_id: String,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub binding: QualificationBinding,
    pub measured_at_ms: u64,
    pub expires_at_ms: u64,
    pub provenance: QualificationProvenance,
    pub observed_gates: BTreeSet<QualificationGate>,
    pub measurement_digest: String,
    pub revoked: bool,
    pub revocation_command: Option<String>,
}
/// Source references are reconstructed from authenticated original receipts.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationSource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
    pub event_digest: String,
    pub project_ownership_authenticated: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationIssue {
    Revoked,
    Expired,
    Synthetic,
    AccountChanged,
    PolicyChanged,
    FilesChanged,
    ScopeChanged,
    MissingNativeEvidence,
    UnprovenLegacyOwnership,
    CurrentInspectionUnavailable,
    ProviderInspectionUnavailable,
    AdmissionInspectionUnavailable,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationReadiness {
    pub record: QualificationRecord,
    pub sources: Vec<QualificationSource>,
    pub missing_gates: Vec<QualificationGate>,
    pub issues: Vec<QualificationIssue>,
    pub execution_eligible: bool,
}

/// Sealed completion of one local measurement; retry persistence using this
/// retained owner. Its fields cannot be supplied through JSON or restored data.
pub struct QualificationObservation {
    record: QualificationRecord,
}

/// Only the qualification service can construct a production registration.
/// It is not serializable and is empty after restart along with WorkerDispatch.
#[derive(Clone)]
pub struct QualifiedWorkerRegistration {
    pub(crate) reference: QualificationReference,
    job_id: Uuid,
    configuration: TrustedWorkerConfiguration,
}
impl QualifiedWorkerRegistration {
    pub fn job_id(&self) -> Uuid {
        self.job_id
    }
    pub fn configuration(&self) -> &TrustedWorkerConfiguration {
        &self.configuration
    }
}

/// Sealed trusted supervisor registration. The legacy measured job ID stays in
/// the qualification record; it grants no job, volume or writer authority here.
#[derive(Clone)]
pub struct QualifiedSupervisorRegistration {
    reference: QualificationReference,
    project_id: Uuid,
    policy_revision: u64,
    profile_id: Uuid,
    launch: WorkerLaunchConfiguration,
    acknowledgment_capability: AcknowledgmentCapability,
}
impl QualifiedSupervisorRegistration {
    pub(crate) fn reference(&self) -> &QualificationReference {
        &self.reference
    }
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
    pub fn profile_id(&self) -> Uuid {
        self.profile_id
    }
    pub(crate) fn launch(&self) -> &WorkerLaunchConfiguration {
        &self.launch
    }
    pub(crate) fn policy_revision(&self) -> u64 {
        self.policy_revision
    }
    pub(crate) fn acknowledgment_capability(&self) -> AcknowledgmentCapability {
        self.acknowledgment_capability
    }
}

pub struct QualificationService<'a> {
    store: &'a Store,
}
impl CoordinatorService {
    pub fn qualification(&self) -> QualificationService<'_> {
        QualificationService::new(&self.store)
    }
}
impl<'a> QualificationService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Concrete native producer: reads the exact runtime/helper files only.
    /// It invokes no processes, account RPCs, model turns or credential readers.
    pub fn measure_launch(
        &self,
        session: &CoreSession,
        command_id: &str,
        target: &QualificationTarget,
        launch: &WorkerLaunchConfiguration,
    ) -> Result<QualificationObservation> {
        valid_command(command_id)?;
        self.current(session)?;
        validate_target(target, launch)?;
        self.current_binding(
            &target.connection,
            target.project_id,
            target.policy_revision,
            target.profile_id,
        )?;
        let working_directory = PhysicalScope::observe(launch.profile.cwd())?;
        if working_directory.canonical_path != launch.profile.cwd() {
            return Err(denied(
                "Qualification requires the canonical native working directory",
            ));
        }
        let files = measure_launch_files(&launch.command.program, &launch.helper_path)
            .map_err(|_| denied("Exact native launch files could not be measured"))?;
        self.current(session)?;
        self.current_binding(
            &target.connection,
            target.project_id,
            target.policy_revision,
            target.profile_id,
        )?;
        working_directory.verify()?;
        let mut record = QualificationRecord {
            id: target.id,
            revision: 1,
            command_id: command_id.into(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            binding: QualificationBinding {
                profile_id: target.profile_id,
                job_id: target.job_id,
                project_id: target.project_id,
                policy_revision: target.policy_revision,
                connection: target.connection.clone(),
                role: target.role,
                enabled_surfaces: target.enabled_surfaces.clone(),
                protocol_digest: launch.profile.digest(),
                launch_digest: admission::launch_command_digest(&launch.command, &launch.policy)?,
                working_directory,
                workspace_write: launch.profile.access()
                    == codeswitch_providers::session::SessionAccess::WorkspaceWrite,
                runtime: files.runtime().clone(),
                helper: files.helper().clone(),
                app_version: launch.app_version.clone(),
                handshake_timeout_ms: launch.handshake_timeout.as_millis() as u64,
            },
            measured_at_ms: files.observed_at_ms(),
            expires_at_ms: files.observed_at_ms().saturating_add(target.valid_for_ms),
            provenance: QualificationProvenance::NativeFileMeasurement,
            observed_gates: measured_gates(),
            measurement_digest: String::new(),
            revoked: false,
            revocation_command: None,
        };
        record.measurement_digest = measurement_digest(&record)?;
        Ok(QualificationObservation { record })
    }

    pub fn record_measurement(
        &self,
        session: &CoreSession,
        observation: &QualificationObservation,
    ) -> Result<QualificationReadiness> {
        let record = &observation.record;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let execution = self.current(session)?;
        if record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(denied("Measurement belongs to a fenced core"));
        }
        validate_record(record)?;
        if let Some((stored, _)) = self.read_record(record.id)? {
            // Repeated persistence never remeasures, refreshes expiry or revives revocation.
            if stored.measurement_digest != record.measurement_digest
                || stored.command_id != record.command_id
            {
                return Err(invalid());
            }
            drop(gate);
            return self.inspect(session, record.id);
        }
        if record.expires_at_ms <= now() {
            return Err(denied("Native measurement expired before persistence"));
        }
        let published = (|| {
            let mut guards = self.current_binding(
                &record.binding.connection,
                record.binding.project_id,
                record.binding.policy_revision,
                record.binding.profile_id,
            )?;
            verify_files(&record.binding)?;
            record.binding.working_directory.verify()?;
            guards.push(execution);
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &key(record.id),
                    0,
                    &record.command_id,
                    &value(record)?,
                    &[event(record)?],
                    &[],
                    &guards,
                    &qualification_inventory(record.binding.project_id),
                )
                .map_err(persist)
        })();
        if let Err(error) = published {
            // Another actual Store may have published this same original after
            // our first read, invalidating current sources. Authenticate only
            // its original result; never repeat the write or rebuild authority.
            let Some((stored, _)) = self.read_record(record.id)? else {
                return Err(error);
            };
            if stored.measurement_digest != record.measurement_digest
                || stored.command_id != record.command_id
            {
                return Err(invalid());
            }
        }
        drop(gate);
        self.inspect(session, record.id)
    }

    pub fn inspect(&self, session: &CoreSession, id: Uuid) -> Result<QualificationReadiness> {
        self.current(session)?;
        let (record, sources) = self.read_record(id)?.ok_or_else(invalid)?;
        let result = self.readiness(record, sources)?;
        self.current(session)?;
        Ok(result)
    }

    pub fn revoke(
        &self,
        session: &CoreSession,
        id: Uuid,
        expected_revision: u64,
        command_id: &str,
    ) -> Result<QualificationReadiness> {
        valid_command(command_id)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let execution = self.current(session)?;
        let (mut record, _) = self.read_record(id)?.ok_or_else(invalid)?;
        if record.revocation_command.as_deref() == Some(command_id) {
            if expected_revision != 1 {
                return Err(invalid());
            }
            drop(gate);
            return self.inspect(session, id);
        }
        if record.revision != expected_revision || record.revoked {
            return Err(denied(
                "Qualification revision changed or was already revoked",
            ));
        }
        record.revision = 2;
        record.revoked = true;
        record.revocation_command = Some(command_id.into());
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(id),
                expected_revision,
                command_id,
                &value(&record)?,
                &[event(&record)?],
                &[],
                &[execution],
                &qualification_inventory(record.binding.project_id),
            )
            .map_err(persist)?;
        drop(gate);
        self.inspect(session, id)
    }

    /// Resolves retained evidence first; file measurements and synthetic fixtures
    /// cannot reach profile enrollment. Full native gate producers are pending.
    pub fn enroll_worker(
        &self,
        session: &CoreSession,
        id: Uuid,
        command_id: &str,
        expected_admission_revision: u64,
        launch: WorkerLaunchConfiguration,
        acknowledgment_capability: AcknowledgmentCapability,
    ) -> Result<QualifiedWorkerRegistration> {
        valid_command(command_id)?;
        let ready = self.inspect(session, id)?;
        if !ready.execution_eligible {
            return Err(denied(
                "Native qualification is incomplete; production enrollment remains unavailable",
            ));
        }
        let record = ready.record;
        self.match_launch(&record, &launch)?;
        if record.binding.role != AdmissionRole::Worker
            || record.binding.connection.provider != ProviderKind::Codex
        {
            return Err(denied(
                "Only the qualified fresh Codex worker path can enroll here",
            ));
        }
        let reference = QualificationReference {
            id,
            measurement_digest: record.measurement_digest.clone(),
        };
        let profile = NativeExecutionProfile {
            id: record.binding.profile_id,
            connection: record.binding.connection.clone(),
            role: record.binding.role,
            profile_hash: record.binding.protocol_digest.clone(),
            charge_exposure: ChargeExposure::Unknown,
            expires_at_ms: record.expires_at_ms,
            credential_precedence_evidence: id,
            containment_evidence: id,
            runtime_profile_evidence: id,
            revoked: false,
        };
        let observation = NativeProfileObservation::observed_launch(
            profile,
            &launch.profile,
            &launch.command,
            &launch.policy,
        )?
        .with_qualification(reference.clone());
        AdmissionService::new(self.store).record_profile(
            session,
            command_id,
            expected_admission_revision,
            observation,
        )?;
        let registration = QualifiedWorkerRegistration {
            reference,
            job_id: record.binding.job_id,
            configuration: TrustedWorkerConfiguration {
                profile_id: record.binding.profile_id,
                launch,
                acknowledgment_capability,
            },
        };
        self.validate_registration(session, &registration)?;
        Ok(registration)
    }

    /// Consumes complete evidence for the restricted supervisor role. Native
    /// build capability is not required; every execution boundary still is.
    /// File-only measurements remain ineligible; this adds no evidence producer.
    pub fn enroll_supervisor(
        &self,
        session: &CoreSession,
        id: Uuid,
        command_id: &str,
        expected_admission_revision: u64,
        launch: WorkerLaunchConfiguration,
        acknowledgment_capability: AcknowledgmentCapability,
    ) -> Result<QualifiedSupervisorRegistration> {
        valid_command(command_id)?;
        let ready = self.inspect(session, id)?;
        if !ready.execution_eligible {
            return Err(denied("Native supervisor qualification is incomplete"));
        }
        let record = ready.record;
        self.match_launch(&record, &launch)?;
        if record.binding.role != AdmissionRole::Supervisor
            || record.binding.connection.provider != ProviderKind::Codex
            || record.binding.workspace_write
            || launch.profile.access() != codeswitch_providers::session::SessionAccess::ReadOnly
        {
            return Err(denied(
                "Supervisor enrollment requires the qualified read-only Codex scope",
            ));
        }
        let reference = QualificationReference {
            id,
            measurement_digest: record.measurement_digest.clone(),
        };
        let profile = NativeExecutionProfile {
            id: record.binding.profile_id,
            connection: record.binding.connection.clone(),
            role: AdmissionRole::Supervisor,
            profile_hash: record.binding.protocol_digest.clone(),
            charge_exposure: ChargeExposure::Unknown,
            expires_at_ms: record.expires_at_ms,
            credential_precedence_evidence: id,
            containment_evidence: id,
            runtime_profile_evidence: id,
            revoked: false,
        };
        let observation = NativeProfileObservation::observed_launch(
            profile,
            &launch.profile,
            &launch.command,
            &launch.policy,
        )?
        .with_qualification(reference.clone());
        AdmissionService::new(self.store).record_profile(
            session,
            command_id,
            expected_admission_revision,
            observation,
        )?;
        let registration = QualifiedSupervisorRegistration {
            reference,
            project_id: record.binding.project_id,
            policy_revision: record.binding.policy_revision,
            profile_id: record.binding.profile_id,
            launch,
            acknowledgment_capability,
        };
        self.validate_supervisor_registration(session, &registration)?;
        Ok(registration)
    }

    pub fn validate_supervisor_registration(
        &self,
        session: &CoreSession,
        registration: &QualifiedSupervisorRegistration,
    ) -> Result<()> {
        let ready = self.inspect(session, registration.reference.id)?;
        let binding = &ready.record.binding;
        if !ready.execution_eligible
            || ready.record.measurement_digest != registration.reference.measurement_digest
            || binding.project_id != registration.project_id
            || binding.policy_revision != registration.policy_revision
            || binding.profile_id != registration.profile_id
            || binding.role != AdmissionRole::Supervisor
            || binding.workspace_write
            || registration.launch.profile.access()
                != codeswitch_providers::session::SessionAccess::ReadOnly
        {
            return Err(denied("Supervisor qualification is no longer current"));
        }
        self.match_launch(&ready.record, &registration.launch)?;
        let admission = AdmissionService::new(self.store).snapshot()?;
        let profile = admission
            .profiles
            .get(&registration.profile_id)
            .ok_or_else(invalid)?;
        if profile.qualification.as_ref() != Some(&registration.reference) {
            return Err(denied("Supervisor profile qualification binding changed"));
        }
        validate_registered_profile(self.store, profile)
    }

    pub fn validate_registration(
        &self,
        session: &CoreSession,
        registration: &QualifiedWorkerRegistration,
    ) -> Result<()> {
        let ready = self.inspect(session, registration.reference.id)?;
        if !ready.execution_eligible
            || ready.record.measurement_digest != registration.reference.measurement_digest
            || ready.record.binding.job_id != registration.job_id
            || ready.record.binding.profile_id != registration.configuration.profile_id
        {
            return Err(denied("Worker qualification is no longer current"));
        }
        self.match_launch(&ready.record, &registration.configuration.launch)?;
        let admission = AdmissionService::new(self.store).snapshot()?;
        let profile = admission
            .profiles
            .get(&registration.configuration.profile_id)
            .ok_or_else(invalid)?;
        if profile.qualification.as_ref() != Some(&registration.reference) {
            return Err(denied("Worker profile qualification binding changed"));
        }
        validate_registered_profile(self.store, profile)
    }

    fn match_launch(
        &self,
        record: &QualificationRecord,
        launch: &WorkerLaunchConfiguration,
    ) -> Result<()> {
        if record.binding.protocol_digest != launch.profile.digest()
            || record.binding.launch_digest
                != admission::launch_command_digest(&launch.command, &launch.policy)?
            || record.binding.runtime.path != launch.command.program
            || record.binding.helper.path != launch.helper_path
            || record.binding.app_version != launch.app_version
            || record.binding.handshake_timeout_ms as u128 != launch.handshake_timeout.as_millis()
        {
            return Err(denied(
                "Worker launch differs from its exact native qualification",
            ));
        }
        verify_files(&record.binding)
    }

    fn readiness(
        &self,
        record: QualificationRecord,
        sources: Vec<QualificationSource>,
    ) -> Result<QualificationReadiness> {
        self.readiness_at(record, sources, now())
    }

    fn readiness_at(
        &self,
        record: QualificationRecord,
        sources: Vec<QualificationSource>,
        observed_at_ms: u64,
    ) -> Result<QualificationReadiness> {
        let mut issues = Vec::new();
        if record.revoked {
            issues.push(QualificationIssue::Revoked);
        }
        if record.expires_at_ms <= observed_at_ms {
            issues.push(QualificationIssue::Expired);
        }
        if record.provenance == QualificationProvenance::Synthetic {
            issues.push(QualificationIssue::Synthetic);
        }
        if sources
            .iter()
            .any(|source| !source.project_ownership_authenticated)
        {
            issues.push(QualificationIssue::UnprovenLegacyOwnership);
        }
        if !self.current_record_matches(&record).unwrap_or(false) {
            issues.push(QualificationIssue::CurrentInspectionUnavailable);
        }
        // The original record and event recipes were authenticated before
        // reaching this view. Unavailable current sources restrict readiness;
        // they cannot erase historical evidence or synthesize default policy.
        match connections::load_registry(self.store) {
            Ok(registry) if !connection_matches(&registry, &record.binding.connection) => {
                issues.push(QualificationIssue::AccountChanged);
            }
            Err(_) => issues.push(QualificationIssue::ProviderInspectionUnavailable),
            Ok(_) => {}
        }
        match AdmissionService::new(self.store).snapshot() {
            Ok(admission) if !policy_matches(&admission, &record.binding) => {
                issues.push(QualificationIssue::PolicyChanged);
            }
            Err(_) => issues.push(QualificationIssue::AdmissionInspectionUnavailable),
            Ok(_) => {}
        }
        if verify_files(&record.binding).is_err() {
            issues.push(QualificationIssue::FilesChanged);
        }
        if record.binding.working_directory.verify().is_err() {
            issues.push(QualificationIssue::ScopeChanged);
        }
        let missing_gates: Vec<_> = required_gates_for(&record.binding)
            .difference(&record.observed_gates)
            .copied()
            .collect();
        if !missing_gates.is_empty() {
            issues.push(QualificationIssue::MissingNativeEvidence);
        }
        let execution_eligible = issues.is_empty();
        Ok(QualificationReadiness {
            record,
            sources,
            missing_gates,
            issues,
            execution_eligible,
        })
    }

    pub(crate) fn current_binding(
        &self,
        connection: &ConnectionBinding,
        project_id: Uuid,
        policy_revision: u64,
        profile_id: Uuid,
    ) -> Result<Vec<ProjectionGuard>> {
        let registry = connections::load_registry(self.store)?;
        if !connection_matches(&registry, connection) {
            return Err(denied("Current subscription account binding changed"));
        }
        let admission = AdmissionService::new(self.store).snapshot()?;
        if !admission.policies.get(&project_id).is_some_and(|policy| {
            policy.revision == policy_revision && policy.allowed_profiles.contains(&profile_id)
        }) {
            return Err(denied(
                "Current project policy does not select this native profile",
            ));
        }
        Ok(vec![
            ProjectionGuard {
                key: connections::KEY.into(),
                expected_revision: registry.revision,
            },
            ProjectionGuard {
                key: admission::KEY.into(),
                expected_revision: admission.revision,
            },
        ])
    }
    fn current(&self, session: &CoreSession) -> Result<ProjectionGuard> {
        let snapshot = ExecutionAuthority::new(self.store).snapshot()?;
        if snapshot.core_instance != Some(session.instance())
            || snapshot.core_generation != session.generation()
        {
            return Err(denied("Native qualification belongs to a fenced core"));
        }
        Ok(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: snapshot.revision,
        })
    }
    fn read_record(
        &self,
        id: Uuid,
    ) -> Result<Option<(QualificationRecord, Vec<QualificationSource>)>> {
        if id.is_nil() {
            return Err(invalid());
        }
        let Some(projection) = self.store.load_projection(&key(id)).map_err(persist)? else {
            return Ok(None);
        };
        let record: QualificationRecord =
            serde_json::from_value(projection.value).map_err(|_| invalid())?;
        validate_record(&record)?;
        if record.id != id || record.revision != projection.revision {
            return Err(invalid());
        }
        let mut original = record.clone();
        original.revision = 1;
        original.revoked = false;
        original.revocation_command = None;
        let mut sources = vec![self.authenticate(&original, &record.command_id)?];
        if let Some(command) = &record.revocation_command {
            sources.push(self.authenticate(&record, command)?);
        }
        Ok(Some((record, sources)))
    }
    fn authenticate(
        &self,
        record: &QualificationRecord,
        command: &str,
    ) -> Result<QualificationSource> {
        let proof = self
            .store
            .read_native_qualification_original(
                record.binding.project_id,
                record.id,
                command,
                record.revision,
            )
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let project_ownership_authenticated = proof.project_owned;
        let proof = proof.evidence;
        let expected = event(record)?;
        if proof.result.revision != record.revision
            || proof.projection != value(record)?
            || proof.events.len() != 1
        {
            return Err(invalid());
        }
        let source = &proof.events[0];
        if source.project_id != SCOPE
            || source.kind != expected.kind
            || source.payload != expected.payload
        {
            return Err(invalid());
        }
        Ok(QualificationSource {
            command_id: command.into(),
            event_id: source.id.clone(),
            event_sequence: source.sequence,
            revision: record.revision,
            event_digest: digest(source)?,
            project_ownership_authenticated,
        })
    }
}

/// Called by admission beneath the existing dispatch gate for initialization,
/// claim and every later input chunk. Legacy component fixtures have no reference;
/// the production WorkerDispatch registry accepts only sealed registrations.
pub(crate) fn validate_registered_profile(
    store: &Store,
    profile: &RegisteredExecutionProfile,
) -> Result<()> {
    let Some(reference) = &profile.qualification else {
        return Ok(());
    };
    let service = QualificationService::new(store);
    let (record, sources) = service.read_record(reference.id)?.ok_or_else(invalid)?;
    if profile.revoked
        || profile.expires_at_ms <= now()
        || record.measurement_digest != reference.measurement_digest
        || record.binding.profile_id != profile.id
        || record.binding.connection != profile.connection
        || record.binding.role != profile.role
        || record.binding.protocol_digest != profile.profile_hash
        || record.binding.working_directory != profile.working_directory
        || record.binding.workspace_write != profile.workspace_write
        || profile.launch_command_digest.as_ref() != Some(&record.binding.launch_digest)
        || profile.expires_at_ms > record.expires_at_ms
        || profile.credential_precedence_evidence != record.id
        || profile.containment_evidence != record.id
        || profile.runtime_profile_evidence != record.id
    {
        return Err(denied("Native profile qualification binding changed"));
    }
    if !service.readiness(record, sources)?.execution_eligible {
        return Err(denied(
            "Native profile qualification was revoked, expired, changed or remains incomplete",
        ));
    }
    Ok(())
}
pub(crate) fn profile_guard(
    store: &Store,
    profile: &RegisteredExecutionProfile,
) -> Result<Option<ProjectionGuard>> {
    let Some(reference) = &profile.qualification else {
        return Ok(None);
    };
    validate_registered_profile(store, profile)?;
    let (record, _) = QualificationService::new(store)
        .read_record(reference.id)?
        .ok_or_else(invalid)?;
    // Revalidate this exact revision before returning its transaction guard.
    if record.revoked || record.measurement_digest != reference.measurement_digest {
        return Err(invalid());
    }
    Ok(Some(ProjectionGuard {
        key: key(record.id),
        expected_revision: record.revision,
    }))
}
pub(crate) fn validate_target(
    target: &QualificationTarget,
    launch: &WorkerLaunchConfiguration,
) -> Result<()> {
    if [
        target.id,
        target.profile_id,
        target.job_id,
        target.project_id,
        target.connection.id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || target.policy_revision == 0
        || target.connection.generation == 0
        || target.valid_for_ms == 0
        || target.valid_for_ms > MAX_AGE_MS
        || target.connection.provider != launch.profile.provider()
        || target.connection.runtime_version != launch.profile.runtime_version()
        || target.connection.configuration_digest != launch.profile.configuration_digest()
        || launch.command.working_directory != launch.profile.cwd()
        || (matches!(
            target.role,
            AdmissionRole::Supervisor | AdmissionRole::LearningReview
        ) && launch.profile.access() != codeswitch_providers::session::SessionAccess::ReadOnly)
        || (target.role == AdmissionRole::LearningReview && !target.enabled_surfaces.is_empty())
        || launch.app_version.is_empty()
        || launch.app_version.len() > 128
        || launch.handshake_timeout.is_zero()
        || launch.handshake_timeout.as_millis() > 30_000
        || !launch.command.program.is_absolute()
        || !launch.helper_path.is_absolute()
    {
        return Err(denied(
            "Qualification target does not match the exact native launch",
        ));
    }
    admission::launch_command_digest(&launch.command, &launch.policy)?;
    Ok(())
}
fn validate_record(record: &QualificationRecord) -> Result<()> {
    if record.id.is_nil()
        || record.revision != if record.revoked { 2 } else { 1 }
        || record.revoked != record.revocation_command.is_some()
        || record.core_instance.is_nil()
        || record.core_generation == 0
        || record.measured_at_ms == 0
        || record.expires_at_ms <= record.measured_at_ms
        || record.expires_at_ms - record.measured_at_ms > MAX_AGE_MS
        || record.measurement_digest != measurement_digest(record)?
        || (record.provenance == QualificationProvenance::NativeFileMeasurement
            && record.observed_gates != measured_gates())
        || !record.observed_gates.is_subset(&required_gates())
    {
        return Err(invalid());
    }
    valid_command(&record.command_id)?;
    if let Some(command) = &record.revocation_command {
        valid_command(command)?;
    }
    Ok(())
}
fn measurement_digest(record: &QualificationRecord) -> Result<String> {
    digest(&(
        "nativeQualificationMeasurementV1",
        record.id,
        &record.command_id,
        record.core_instance,
        record.core_generation,
        &record.binding,
        record.measured_at_ms,
        record.expires_at_ms,
        record.provenance,
        &record.observed_gates,
    ))
}
fn connection_matches(
    registry: &connections::ConnectionRegistry,
    binding: &ConnectionBinding,
) -> bool {
    registry.connections.iter().any(|connection| {
        connection.id == binding.id.to_string()
            && connection.generation == binding.generation
            && connection.provider == binding.provider
            && connection.account_fingerprint == binding.account_fingerprint
            && connection.version == binding.runtime_version
            && connection.status == ConnectionStatus::Connected
            && connection.auth_mode == ConnectionAuthMode::Subscription
    })
}
fn policy_matches(
    admission: &admission::AdmissionSnapshot,
    binding: &QualificationBinding,
) -> bool {
    admission
        .policies
        .get(&binding.project_id)
        .is_some_and(|policy| {
            policy.revision == binding.policy_revision
                && policy.allowed_profiles.contains(&binding.profile_id)
        })
}
fn verify_files(binding: &QualificationBinding) -> Result<()> {
    verify_file_identity(&binding.runtime)
        .and_then(|_| verify_file_identity(&binding.helper))
        .map_err(|_| denied("Measured launch files changed"))
}
fn measured_gates() -> BTreeSet<QualificationGate> {
    [
        QualificationGate::RuntimeFileMeasured,
        QualificationGate::RunnerHelperMeasured,
    ]
    .into()
}
pub(crate) fn required_gates() -> BTreeSet<QualificationGate> {
    use QualificationGate::*;
    [
        RuntimeFileMeasured,
        RunnerHelperMeasured,
        ExactInvocationIdentity,
        EffectiveConfiguration,
        OfficialAccountIdentity,
        CredentialPrecedence,
        SubscriptionBillingPath,
        StartupBeforeProfileRpc,
        CommandToolContainment,
        FileToolContainment,
        ProtectedPathsAndRedirects,
        CacheAndTemporaryPaths,
        NetworkBoundary,
        OptionalSurfaceControls,
        DescendantLifecycle,
        NativeBuildTools,
        PriorUserToolScope,
    ]
    .into()
}

/// Role applicability only, never evidence that a native surface is disabled.
/// Preserve the full catalog for historical record validation and workers;
/// native build qualification remains a product requirement.
fn required_gates_for(binding: &QualificationBinding) -> BTreeSet<QualificationGate> {
    let mut gates = required_gates();
    if binding.role == AdmissionRole::Supervisor && !binding.workspace_write {
        gates.remove(&QualificationGate::NativeBuildTools);
    }
    gates
}

fn event(record: &QualificationRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        SCOPE,
        if record.revoked {
            "nativeQualificationRevoked"
        } else {
            "nativeLaunchFilesMeasured"
        },
        value(record)?,
    ))
}
fn key(id: Uuid) -> String {
    format!("native.qualification.v1.{id}")
}
fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn valid_command(command: &str) -> Result<()> {
    if command.is_empty()
        || command.len() > 128
        || !command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn invalid() -> Error {
    Error::Permission("Native qualification evidence could not be authenticated".into())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}

// The event's historical scope remains byte-stable; its complete payload is
// bound to exactly this project, independently of that scope label.
fn qualification_inventory(project: Uuid) -> CommitInventory {
    let owned = InventoryAttribution {
        ownership: InventoryOwnership::project(project.to_string()),
        resources: vec![],
    };
    CommitInventory {
        primary: owned.clone(),
        command: owned.clone(),
        events: vec![owned],
        companions: Default::default(),
    }
}

#[cfg(test)]
#[path = "qualification_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "qualification_supervisor_tests.rs"]
pub(crate) mod supervisor_tests;
