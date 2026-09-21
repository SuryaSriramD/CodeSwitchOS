//! Bounded, path-free historical reservation facts for the desktop.
//! No candidate measurement, reservation, provider action or capacity release.
use crate::{
    execution::CoreSession,
    native_qualification_experiment::{ExperimentReservationPhase, ExperimentReservationSource},
    service::CoordinatorService,
    Result,
};
use codeswitch_providers::ProviderKind;
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationExperimentView {
    pub revision: u64,
    pub max_active_or_unresolved: u64,
    pub disk_policy_cap_mib: u64,
    pub reserved: Option<ExperimentReservationView>,
}

/// These are facts at reservation time, not a current physical-workspace status.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentReservationView {
    pub experiment_id: Uuid,
    pub command_id: Uuid,
    pub volume_id: Uuid,
    pub workspace_id: Uuid,
    pub phase: ExperimentReservationPhase,
    pub reserved_at_ms: u64,
    pub reserved_disk_mib: u64,
    pub provider: ProviderKind,
    pub runtime_version: String,
    pub candidate_template_digest: String,
    pub fixture_manifest_digest: String,
    pub execution_available: bool,
    pub native_effects_started: bool,
    pub capacity_physically_allocated: bool,
    pub source: ExperimentReservationSource,
}

impl CoordinatorService {
    /// Authenticates the original immutable receipt and both projections under
    /// the current core gate. Returns no paths, candidate arguments or account data.
    pub fn qualification_experiment_view(
        &self,
        session: &CoreSession,
    ) -> Result<QualificationExperimentView> {
        let snapshot = self.qualification_experiments().snapshot(session)?;
        Ok(QualificationExperimentView {
            revision: snapshot.revision,
            max_active_or_unresolved: snapshot.max_active_or_unresolved,
            disk_policy_cap_mib: snapshot.disk_policy_cap_mib,
            reserved: snapshot.reserved.map(|history| {
                let record = history.record;
                ExperimentReservationView {
                    experiment_id: record.identity.experiment_id,
                    command_id: record.identity.command_id,
                    volume_id: record.identity.volume_id,
                    workspace_id: record.identity.workspace_id,
                    phase: record.phase,
                    reserved_at_ms: record.reserved_at_ms,
                    reserved_disk_mib: record.reserved_disk_mib,
                    provider: record.candidate.provider,
                    runtime_version: record.candidate.runtime_version,
                    candidate_template_digest: record.candidate.template_digest,
                    fixture_manifest_digest: record.fixture.manifest_digest,
                    execution_available: record.execution_available,
                    native_effects_started: record.native_effects_started,
                    capacity_physically_allocated: record.capacity_physically_allocated,
                    source: history.source,
                }
            }),
        })
    }
}

#[cfg(test)]
#[path = "qualification_experiment_desktop_tests.rs"]
mod tests;
