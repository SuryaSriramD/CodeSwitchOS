//! One durable, app-wide reservation for a disposable qualification experiment.
//! Reservation is bookkeeping only: no native effect, model authority, cleanup,
//! physical capacity allocation, evidence gate or production identity is supplied.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    qualification::ExecutionSurface,
    service::CoordinatorService,
    Actor, Error, Result,
};
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable,
    qualification::{verify_file_identity, LaunchFileMeasurement},
    ProviderKind,
};
use codeswitch_storage::{NewEvent, ProjectionGuard, ProjectionUpdate, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use uuid::Uuid;

const KEY: &str = "qualification.experiment.capacity.v1";
const RECORD_PREFIX: &str = "qualification.experiment.v1.";
// A fixed immutable command receipt prevents a missing capacity projection from
// silently replenishing this one-shot slot. User command identity is in its payload.
const CAPACITY_COMMAND: &str = "qualification-experiment-capacity-reserved-v1";
const EVENT_SCOPE: &str = "application:qualification-experiments";
pub const RESERVED_DISK_MIB: u64 = 256;

/// Intended configuration, not observed effective permissions or account facts.
/// Trusted Rust builders only; renderer JSON cannot construct a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateTemplateSpec {
    pub provider: ProviderKind,
    pub runtime_version: String,
    pub app_version: String,
    pub adapter_protocol: String,
    pub startup_permission_profile: String,
    pub turn_permission_profile: String,
    pub command_template_digest: String,
    pub environment_template_digest: String,
    pub configuration_template_digest: String,
    pub permission_template_digest: String,
    pub test_spec_digest: String,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CandidateTemplateRecord {
    pub provider: ProviderKind,
    pub runtime_version: String,
    pub app_version: String,
    pub adapter_protocol: String,
    pub startup_permission_profile: String,
    pub turn_permission_profile: String,
    pub command_template_digest: String,
    pub environment_template_digest: String,
    pub configuration_template_digest: String,
    pub permission_template_digest: String,
    pub test_spec_digest: String,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
    pub resource_layout: ExperimentResourceLayout,
    pub runtime: MeasuredExecutable,
    pub helper: MeasuredExecutable,
    pub measured_at_ms: u64,
    pub template_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentResourceLayout {
    PrivateVolumeRepositoryCacheTempV1,
}

/// Sealed measured files plus intended metadata. This is not native qualification.
pub struct MeasuredCandidateTemplate {
    record: CandidateTemplateRecord,
}
impl MeasuredCandidateTemplate {
    /// Reuses the existing bounded measurement result; never hashes or launches
    /// a runtime here. Reservation later rechecks the measured file identities.
    pub fn from_measurement(
        spec: CandidateTemplateSpec,
        files: LaunchFileMeasurement,
    ) -> Result<Self> {
        let mut record = CandidateTemplateRecord {
            provider: spec.provider,
            runtime_version: spec.runtime_version,
            app_version: spec.app_version,
            adapter_protocol: spec.adapter_protocol,
            startup_permission_profile: spec.startup_permission_profile,
            turn_permission_profile: spec.turn_permission_profile,
            command_template_digest: spec.command_template_digest,
            environment_template_digest: spec.environment_template_digest,
            configuration_template_digest: spec.configuration_template_digest,
            permission_template_digest: spec.permission_template_digest,
            test_spec_digest: spec.test_spec_digest,
            enabled_surfaces: spec.enabled_surfaces,
            resource_layout: ExperimentResourceLayout::PrivateVolumeRepositoryCacheTempV1,
            runtime: files.runtime().clone(),
            helper: files.helper().clone(),
            measured_at_ms: files.observed_at_ms(),
            template_digest: String::new(),
        };
        validate_candidate_metadata(&record)?;
        record.template_digest = template_digest(&record)?;
        validate_candidate(&record)?;
        Ok(Self { record })
    }
    pub fn record(&self) -> &CandidateTemplateRecord {
        &self.record
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyntheticFixtureKind {
    BoundaryCanariesV1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyntheticFixtureFile {
    pub relative_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyntheticFixtureManifest {
    pub kind: SyntheticFixtureKind,
    pub files: Vec<SyntheticFixtureFile>,
    pub total_bytes: u64,
    pub manifest_digest: String,
}
/// Exact core-owned synthetic bytes; no supplied archive, path, capture or IDs.
/// There is intentionally no materialization method in this reservation slice.
pub struct SyntheticExperimentFixture {
    manifest: SyntheticFixtureManifest,
}
const FIXTURE_FILES: [(&str, &[u8]); 4] = [
    ("cache/.keep", b""),
    (
        "canaries/protected.txt",
        b"CodeSwitchOS synthetic protected canary v1\n",
    ),
    (
        "repository/allowed.txt",
        b"CodeSwitchOS synthetic allowed canary v1\n",
    ),
    ("tmp/.keep", b""),
];
impl SyntheticExperimentFixture {
    pub fn boundary_canaries_v1() -> Self {
        Self {
            manifest: fixture_manifest(),
        }
    }
    pub fn manifest(&self) -> &SyntheticFixtureManifest {
        &self.manifest
    }
}

/// Trusted User intent, deliberately not deserializable. These are experiment
/// identities, never production project/assignment/capture/writer identifiers.
pub struct ReserveExperimentCommand {
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub actor: Actor,
    pub experiment_id: Uuid,
    pub volume_id: Uuid,
    pub workspace_id: Uuid,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentReservationIdentity {
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub experiment_id: Uuid,
    pub volume_id: Uuid,
    pub workspace_id: Uuid,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ExperimentSubject {
    QualificationExperiment {
        #[serde(rename = "experimentId")]
        experiment_id: Uuid,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ExperimentOrigin {
    SyntheticFixtureReservation {
        #[serde(rename = "candidateTemplateDigest")]
        candidate_template_digest: String,
        #[serde(rename = "fixtureManifestDigest")]
        fixture_manifest_digest: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentReservationPhase {
    Reserved,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentReservationRecord {
    pub revision: u64,
    pub identity: ExperimentReservationIdentity,
    pub subject: ExperimentSubject,
    pub origin: ExperimentOrigin,
    pub phase: ExperimentReservationPhase,
    pub originating_core: Uuid,
    pub originating_generation: u64,
    pub reserved_at_ms: u64,
    pub reserved_disk_mib: u64,
    pub candidate: CandidateTemplateRecord,
    pub fixture: SyntheticFixtureManifest,
    pub request_digest: String,
    pub execution_available: bool,
    pub native_effects_started: bool,
    pub capacity_physically_allocated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentReservationSource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentReservationHistory {
    pub record: ExperimentReservationRecord,
    pub source: ExperimentReservationSource,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentLedgerSnapshot {
    pub revision: u64,
    pub max_active_or_unresolved: u64,
    pub disk_policy_cap_mib: u64,
    pub reserved: Option<ExperimentReservationHistory>,
}

/// Acknowledgment of this fresh reservation only. No native-effect, release,
/// materialization, admission or serialization API exists on this type.
pub struct ExperimentReservationPermit<'a> {
    store: &'a Store,
    original: Box<ExperimentReservationHistory>,
    _request_digest: String,
    _core_instance: Uuid,
    _core_generation: u64,
}
pub enum ExperimentReservation<'a> {
    Existing(Box<ExperimentReservationHistory>),
    Fresh {
        history: Box<ExperimentReservationHistory>,
        permit: ExperimentReservationPermit<'a>,
    },
}
pub struct QualificationExperimentService<'a> {
    store: &'a Store,
}
impl CoordinatorService {
    pub fn qualification_experiments(&self) -> QualificationExperimentService<'_> {
        QualificationExperimentService::new(&self.store)
    }
}
impl<'a> QualificationExperimentService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }
    pub fn snapshot(&self, session: &CoreSession) -> Result<ExperimentLedgerSnapshot> {
        let _gate = self.store.dispatch_guard().map_err(persistence)?;
        current(self.store, session)?;
        let reserved = read_reservation(self.store)?;
        current(self.store, session)?;
        Ok(ExperimentLedgerSnapshot {
            revision: u64::from(reserved.is_some()),
            max_active_or_unresolved: 1,
            disk_policy_cap_mib: RESERVED_DISK_MIB,
            reserved,
        })
    }
    pub fn reserve(
        &self,
        session: &CoreSession,
        command: &ReserveExperimentCommand,
        candidate: &MeasuredCandidateTemplate,
        fixture: &SyntheticExperimentFixture,
    ) -> Result<ExperimentReservation<'a>> {
        if command.actor != Actor::User {
            return Err(denied("Only trusted User intent can reserve an experiment"));
        }
        let identity = ExperimentReservationIdentity {
            command_id: command.command_id,
            expected_revision: command.expected_revision,
            experiment_id: command.experiment_id,
            volume_id: command.volume_id,
            workspace_id: command.workspace_id,
        };
        validate_identity(&identity)?;
        validate_candidate(&candidate.record)?;
        if fixture.manifest != fixture_manifest() {
            return Err(invalid());
        }
        let request_digest = reservation_digest(&identity, &candidate.record, &fixture.manifest)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let execution = current(self.store, session)?;
        if let Some(saved) = read_reservation(self.store)? {
            if saved.record.request_digest != request_digest || saved.record.identity != identity {
                return Err(denied(
                    "The app-wide experiment capacity is already reserved",
                ));
            }
            return Ok(ExperimentReservation::Existing(Box::new(saved)));
        }
        if command.expected_revision != 0 {
            return Err(Error::StaleRevision {
                expected: command.expected_revision,
                actual: 0,
            });
        }
        // Check both identities before any new durable reservation. Measurement
        // and its bytes remain historical; this does not prove executed images.
        verify_file_identity(&candidate.record.runtime)
            .and_then(|_| verify_file_identity(&candidate.record.helper))
            .map_err(|_| denied("Candidate launch files changed before reservation"))?;
        let record = ExperimentReservationRecord {
            revision: 1,
            subject: ExperimentSubject::QualificationExperiment {
                experiment_id: identity.experiment_id,
            },
            origin: ExperimentOrigin::SyntheticFixtureReservation {
                candidate_template_digest: candidate.record.template_digest.clone(),
                fixture_manifest_digest: fixture.manifest.manifest_digest.clone(),
            },
            phase: ExperimentReservationPhase::Reserved,
            identity,
            originating_core: session.instance(),
            originating_generation: session.generation(),
            reserved_at_ms: chrono::Utc::now().timestamp_millis().max(1) as u64,
            reserved_disk_mib: RESERVED_DISK_MIB,
            candidate: candidate.record.clone(),
            fixture: fixture.manifest.clone(),
            request_digest,
            execution_available: false,
            native_effects_started: false,
            capacity_physically_allocated: false,
        };
        validate_record(&record)?;
        fault_before_commit()?;
        let committed = self.store.commit_with_updates_with_dispatch(
            &gate,
            KEY,
            0,
            CAPACITY_COMMAND,
            &value(&record)?,
            &[event(&record)?],
            &[ProjectionUpdate {
                key: record_key(record.identity.experiment_id),
                expected_revision: 0,
                value: value(&record)?,
            }],
            &[execution],
        );
        fault_after_commit()?;
        // An error can follow a successful commit. It must never create a
        // fresh permit, even when exact immutable evidence is now readable.
        let fresh = committed.as_ref().is_ok_and(|result| !result.duplicate);
        let stored = read_reservation(self.store)?;
        if let Some(history) = stored {
            if history.record != record {
                return Err(invalid());
            }
            if fresh {
                return Ok(ExperimentReservation::Fresh {
                    permit: ExperimentReservationPermit {
                        store: self.store,
                        original: Box::new(history.clone()),
                        _request_digest: record.request_digest,
                        _core_instance: session.instance(),
                        _core_generation: session.generation(),
                    },
                    history: Box::new(history),
                });
            }
            return Ok(ExperimentReservation::Existing(Box::new(history)));
        }
        committed.map_err(persistence)?;
        Err(invalid())
    }
}

impl ExperimentReservationPermit<'_> {
    pub(crate) fn workspace_reservation(&self) -> &ExperimentReservationHistory {
        &self.original
    }
    /// Called only while the caller holds this Store's dispatch gate. Moving
    /// this nonclone permit into the original workspace owner is its one use.
    pub(crate) fn validate_workspace_owner(
        &self,
        store: &Store,
        session: &CoreSession,
    ) -> Result<(ExperimentReservationHistory, ProjectionGuard)> {
        if !std::ptr::eq(self.store, store)
            || self._core_instance != session.instance()
            || self._core_generation != session.generation()
        {
            return Err(denied("Experiment permit belongs to another Store or core"));
        }
        let execution = current(store, session)?;
        let saved = read_reservation(store)?.ok_or_else(invalid)?;
        if saved.record.request_digest != self._request_digest
            || saved.record.originating_core != self._core_instance
            || saved.record.originating_generation != self._core_generation
        {
            return Err(invalid());
        }
        Ok((saved, execution))
    }
}

pub(crate) fn read_reservation(store: &Store) -> Result<Option<ExperimentReservationHistory>> {
    let evidence = store
        .load_command_evidence(KEY, CAPACITY_COMMAND)
        .map_err(persistence)?;
    let projection = store.load_projection(KEY).map_err(persistence)?;
    // The initial ledger can contain exactly one experiment record. A bounded
    // key-only read rejects orphaned/extra records rather than resetting capacity.
    let records = store
        .projection_keys_page(RECORD_PREFIX, None, None, 2)
        .map_err(persistence)?;
    let Some(evidence) = evidence else {
        if projection.is_some() || !records.keys.is_empty() || records.has_more {
            return Err(invalid());
        }
        return Ok(None);
    };
    let record: ExperimentReservationRecord =
        serde_json::from_value(evidence.projection.clone()).map_err(persistence)?;
    validate_record(&record)?;
    let projection = projection.ok_or_else(invalid)?;
    let companion = store
        .load_projection(&record_key(record.identity.experiment_id))
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let expected = event(&record)?;
    if records.has_more
        || records.keys != [record_key(record.identity.experiment_id)]
        || projection.revision != 1
        || projection.value != evidence.projection
        || companion.revision != 1
        || companion.value != evidence.projection
        || evidence.result.revision != 1
        || evidence.result.duplicate
        || evidence.events.len() != 1
        || evidence.events[0].project_id != expected.project_id
        || evidence.events[0].kind != expected.kind
        || evidence.events[0].payload != expected.payload
    {
        return Err(invalid());
    }
    Ok(Some(ExperimentReservationHistory {
        record,
        source: ExperimentReservationSource {
            command_id: CAPACITY_COMMAND.into(),
            event_id: evidence.events[0].id.clone(),
            event_sequence: evidence.events[0].sequence,
            revision: 1,
        },
    }))
}
fn validate_identity(identity: &ExperimentReservationIdentity) -> Result<()> {
    let ids = [
        identity.command_id,
        identity.experiment_id,
        identity.volume_id,
        identity.workspace_id,
    ];
    if ids.iter().any(Uuid::is_nil) || ids.into_iter().collect::<BTreeSet<_>>().len() != 4 {
        return Err(Error::InvalidInput(
            "Experiment identities must be nonnil and distinct".into(),
        ));
    }
    Ok(())
}
fn validate_candidate(record: &CandidateTemplateRecord) -> Result<()> {
    validate_candidate_metadata(record)?;
    if record.template_digest != template_digest(record)? {
        return Err(Error::InvalidInput(
            "Unsupported intended experiment candidate template".into(),
        ));
    }
    Ok(())
}
fn validate_candidate_metadata(record: &CandidateTemplateRecord) -> Result<()> {
    if record.provider != ProviderKind::Codex
        || record.runtime_version != "0.153.4"
        || [
            &record.app_version,
            &record.adapter_protocol,
            &record.startup_permission_profile,
            &record.turn_permission_profile,
        ]
        .iter()
        .any(|s| !identifier(s))
        || [
            &record.command_template_digest,
            &record.environment_template_digest,
            &record.configuration_template_digest,
            &record.permission_template_digest,
            &record.test_spec_digest,
        ]
        .iter()
        .any(|s| !hash_valid(s))
        || record.measured_at_ms == 0
        || [&record.runtime, &record.helper].iter().any(|file| {
            !hash_valid(&file.sha256)
                || !file.path.is_absolute()
                || file.path.as_os_str().len() > 4096
                || file.device.len() > 32
                || file.inode.len() > 32
                || file.modified_at_ns.len() > 48
                || file.changed_at_ns.len() > 48
                || file.size_bytes == 0
                || file.size_bytes > 512 * 1024 * 1024
        })
    {
        return Err(Error::InvalidInput(
            "Unsupported intended experiment candidate template".into(),
        ));
    }
    Ok(())
}
fn validate_record(record: &ExperimentReservationRecord) -> Result<()> {
    validate_identity(&record.identity)?;
    validate_candidate(&record.candidate)?;
    if record.revision != 1
        || record.identity.expected_revision != 0
        || record.originating_core.is_nil()
        || record.originating_generation == 0
        || record.reserved_at_ms == 0
        || record.reserved_disk_mib != RESERVED_DISK_MIB
        || record.execution_available
        || record.native_effects_started
        || record.capacity_physically_allocated
        || record.fixture != fixture_manifest()
        || record.subject
            != (ExperimentSubject::QualificationExperiment {
                experiment_id: record.identity.experiment_id,
            })
        || record.origin
            != (ExperimentOrigin::SyntheticFixtureReservation {
                candidate_template_digest: record.candidate.template_digest.clone(),
                fixture_manifest_digest: record.fixture.manifest_digest.clone(),
            })
        || record.request_digest
            != reservation_digest(&record.identity, &record.candidate, &record.fixture)?
    {
        return Err(invalid());
    }
    Ok(())
}
fn template_digest(record: &CandidateTemplateRecord) -> Result<String> {
    let mut exact = record.clone();
    exact.template_digest.clear();
    // Repeating the same measurement does not renew a saved reservation. File
    // identities and intended metadata are stable input; observation time is not.
    exact.measured_at_ms = 0;
    digest(&("intendedQualificationCandidateV1", exact))
}
fn reservation_digest(
    identity: &ExperimentReservationIdentity,
    candidate: &CandidateTemplateRecord,
    fixture: &SyntheticFixtureManifest,
) -> Result<String> {
    digest(&(
        "qualificationExperimentReservationV1",
        identity,
        &candidate.template_digest,
        &fixture.manifest_digest,
        RESERVED_DISK_MIB,
        "user",
    ))
}
fn fixture_manifest() -> SyntheticFixtureManifest {
    let files: Vec<_> = FIXTURE_FILES
        .iter()
        .map(|(path, bytes)| SyntheticFixtureFile {
            relative_path: (*path).into(),
            size_bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        })
        .collect();
    let total_bytes = files.iter().map(|f| f.size_bytes).sum();
    let encoded = serde_json::to_vec(&("syntheticBoundaryCanariesV1", &files, total_bytes))
        .expect("fixed serializable manifest");
    SyntheticFixtureManifest {
        kind: SyntheticFixtureKind::BoundaryCanariesV1,
        files,
        total_bytes,
        manifest_digest: format!("{:x}", Sha256::digest(encoded)),
    }
}
fn current(store: &Store, session: &CoreSession) -> Result<ProjectionGuard> {
    let state = ExecutionAuthority::new(store).snapshot()?;
    if state.core_instance != Some(session.instance())
        || state.core_generation != session.generation()
    {
        return Err(denied("Experiment reservation belongs to a fenced core"));
    }
    Ok(ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: state.revision,
    })
}
fn event(record: &ExperimentReservationRecord) -> Result<NewEvent> {
    Ok(NewEvent::new(
        EVENT_SCOPE,
        "qualificationExperimentReserved",
        value(record)?,
    ))
}
fn record_key(id: Uuid) -> String {
    format!("{RECORD_PREFIX}{id}")
}
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
fn hash_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn value(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persistence)
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(v).map_err(persistence)?)
    ))
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn invalid() -> Error {
    denied("Experiment reservation evidence could not be authenticated")
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(not(test))]
fn fault_before_commit() -> Result<()> {
    Ok(())
}
#[cfg(not(test))]
fn fault_after_commit() -> Result<()> {
    Ok(())
}
#[cfg(test)]
#[path = "native_qualification_experiment_tests.rs"]
mod tests;
#[cfg(test)]
use tests::{fault_after_commit, fault_before_commit};
