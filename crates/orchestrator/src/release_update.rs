//! Inert release metadata planning and original-owner artifact staging. No API
//! opens a network connection, executes/installs a bundle, or activates a backup.
mod planning;
mod signature;
mod staging;
mod staging_fs;
mod staging_journal;
mod storage;

pub use planning::{
    inspect_rollback_backup, AuthenticatedBackupObservation, BackupObservation, Eligibility,
    NativeInstallation, RollbackRequirement, UpdatePlan,
};
pub use signature::{
    ArtifactFormat, NativeReleaseKey, NativeReleaseTrust, ReleaseArtifact, ReleaseChannel,
    ReleaseManifest, ReleasePlatform, ReleaseVersion, SchemaCompatibility, SignedReleaseManifest,
};
pub use staging::{
    ArtifactStage, ArtifactStageChunkReceipt, ArtifactStageInspection, ArtifactStageStop,
    RollbackReferenceObservation, RollbackReferences,
};
pub use staging_fs::{
    ArtifactStagingDirectory, StagedFileObservation, StagingDirectoryObservation,
};
pub use staging_journal::{ArtifactStageReceipt, ArtifactStageStatus};
pub use storage::{ReleaseReceipt, ReleaseUpdateService};

/// Release signing is a separate authority from runtime restriction signing.
/// Test keys must never be provisioned here, even in all-features builds.
pub const PRODUCTION_RELEASE_TRUST: NativeReleaseTrust = NativeReleaseTrust::pinned(&[]);

fn refusal(message: &str) -> crate::Error {
    crate::Error::Permission(format!("Release update unavailable: {message}"))
}
fn persist(error: impl std::fmt::Display) -> crate::Error {
    crate::Error::Persistence(error.to_string())
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

#[cfg(test)]
mod staging_tests;
#[cfg(test)]
mod tests;
