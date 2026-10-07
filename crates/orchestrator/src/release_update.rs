//! Inert release metadata verification and planning. No API in this module
//! downloads, executes, installs, activates a backup, or grants such authority.
mod planning;
mod signature;
mod storage;

pub use planning::{
    inspect_rollback_backup, AuthenticatedBackupObservation, BackupObservation, Eligibility,
    NativeInstallation, RollbackRequirement, UpdatePlan,
};
pub use signature::{
    ArtifactFormat, NativeReleaseKey, NativeReleaseTrust, ReleaseArtifact, ReleaseChannel,
    ReleaseManifest, ReleasePlatform, ReleaseVersion, SchemaCompatibility, SignedReleaseManifest,
};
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
mod tests;
