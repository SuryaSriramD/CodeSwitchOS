use super::{
    refusal, ReleaseArtifact, ReleaseChannel, ReleaseManifest, ReleasePlatform, ReleaseReceipt,
    ReleaseVersion,
};
use crate::Result;
use codeswitch_storage::{inspect_backup, BackupOptions, BackupSummary};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

/// Native composition input, never deserialized from the renderer. Provisioning
/// its actual installed build and stable local rollout identity is a release
/// integration gate. This input and the resulting plan are not capabilities.
#[derive(Debug, Clone)]
pub struct NativeInstallation {
    pub release_sequence: u64,
    pub version: ReleaseVersion,
    pub channel: ReleaseChannel,
    pub platform: ReleasePlatform,
    pub macos_version: ReleaseVersion,
    pub rollout_id: Uuid,
}
impl NativeInstallation {
    pub(super) fn validate(&self) -> Result<()> {
        if self.release_sequence == 0 || self.rollout_id.is_nil() || self.macos_version.major < 14 {
            return Err(refusal(
                "native installation identity has not been provisioned",
            ));
        }
        Ok(())
    }
}

/// An observation of actual package authentication, not a restore capability.
/// Private fields prevent callers passing a fabricated serialized summary.
pub struct AuthenticatedBackupObservation {
    summary: BackupSummary,
    observed_at_ms: u64,
}
pub fn inspect_rollback_backup(
    package: impl AsRef<Path>,
    key: &[u8; 32],
    options: BackupOptions,
) -> Result<AuthenticatedBackupObservation> {
    let summary = inspect_backup(package, key, options).map_err(super::persist)?;
    if summary.execution_available || summary.request_id.is_nil() {
        return Err(refusal(
            "rollback package is not inert authenticated recovery evidence",
        ));
    }
    Ok(AuthenticatedBackupObservation {
        summary,
        observed_at_ms: super::now(),
    })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupObservation {
    pub request_id: Uuid,
    pub database_sha256: String,
    pub schema: u64,
    pub observed_at_ms: u64,
    pub matches_pre_upgrade_schema: bool,
    /// A matching schema cannot establish which upgrade captured this package.
    pub requires_original_upgrade_binding: bool,
    /// Physical authentication must be repeated at any future restore boundary.
    pub requires_reauthentication: bool,
}
pub(super) fn backup_observation(value: &AuthenticatedBackupObservation) -> BackupObservation {
    BackupObservation {
        request_id: value.summary.request_id,
        database_sha256: value.summary.database_sha256.clone(),
        schema: value.summary.schema_version,
        observed_at_ms: value.observed_at_ms,
        matches_pre_upgrade_schema: value.summary.schema_version
            == codeswitch_storage::supported_schema_version() as u64,
        requires_original_upgrade_binding: true,
        requires_reauthentication: true,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Eligibility {
    MetadataEligible,
    NoNewRelease,
    OutsideRollout,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackRequirement {
    /// Schema alone permits the currently running binary to open the data;
    /// actual bundle provenance/health and all record-format gates remain.
    RetainedBinaryAndRecordCompatibility,
    /// Never launch the old binary on data migrated to a newer schema.
    AuthenticatedPreUpgradeBackupRestore,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlan {
    pub manifest: ReleaseReceipt,
    pub version: ReleaseVersion,
    pub artifact: ReleaseArtifact,
    pub eligibility: Eligibility,
    pub rollout_bucket: u16,
    pub current_data_schema: u64,
    pub authenticated_pre_upgrade_backup_required: bool,
    pub rollback_requirement: RollbackRequirement,
    pub backup_observation: Option<BackupObservation>,
    pub artifact_verification_required: bool,
    pub bundle_signature_and_launch_health_required: bool,
    pub execution_available: bool,
}
pub(super) fn validate_candidate(
    manifest: &ReleaseManifest,
    installed: &NativeInstallation,
) -> Result<()> {
    installed.validate()?;
    if manifest.channel != installed.channel || manifest.artifact.platform != installed.platform {
        return Err(refusal(
            "release channel or artifact platform does not match this installation",
        ));
    }
    if manifest.artifact.minimum_macos > installed.macos_version {
        return Err(refusal("this release requires a newer macOS version"));
    }
    if manifest.release_sequence < installed.release_sequence
        || manifest.version < installed.version
        || (manifest.release_sequence == installed.release_sequence
            && manifest.version != installed.version)
    {
        return Err(refusal(
            "release downgrade or conflicting installed build identity is refused",
        ));
    }
    let schema = codeswitch_storage::supported_schema_version() as u64;
    if !manifest.artifact.data_schema.reads(schema) || manifest.artifact.data_schema.writes < schema
    {
        return Err(refusal(
            "the candidate cannot safely read and preserve the current native data schema",
        ));
    }
    Ok(())
}
pub(super) fn plan(
    manifest: &ReleaseManifest,
    receipt: ReleaseReceipt,
    installed: &NativeInstallation,
    backup: Option<&AuthenticatedBackupObservation>,
) -> Result<UpdatePlan> {
    validate_candidate(manifest, installed)?;
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS\0release-rollout\0v1\0");
    hash.update(installed.rollout_id.as_bytes());
    hash.update(manifest.rollout_salt.as_bytes());
    let bytes = hash.finalize();
    let bucket =
        (u64::from_be_bytes(bytes[..8].try_into().expect("fixed SHA-256 length")) % 10_000) as u16;
    let eligibility = if manifest.release_sequence == installed.release_sequence {
        Eligibility::NoNewRelease
    } else if bucket >= manifest.rollout_basis_points {
        Eligibility::OutsideRollout
    } else {
        Eligibility::MetadataEligible
    };
    let current_schema = codeswitch_storage::supported_schema_version() as u64;
    let rollback_requirement = if manifest.artifact.data_schema.writes > current_schema {
        RollbackRequirement::AuthenticatedPreUpgradeBackupRestore
    } else {
        RollbackRequirement::RetainedBinaryAndRecordCompatibility
    };
    Ok(UpdatePlan {
        manifest: receipt,
        version: manifest.version,
        artifact: manifest.artifact.clone(),
        eligibility,
        rollout_bucket: bucket,
        current_data_schema: current_schema,
        authenticated_pre_upgrade_backup_required: true,
        rollback_requirement,
        backup_observation: backup.map(backup_observation),
        artifact_verification_required: true,
        bundle_signature_and_launch_health_required: true,
        execution_available: false,
    })
}
