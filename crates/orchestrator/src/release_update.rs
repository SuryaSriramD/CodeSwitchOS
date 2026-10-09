//! Signed release planning, original-owner staging and bounded public download.
//! Only an explicitly driven live download owner performs DNS/HTTPS. No API
//! executes/installs a bundle or activates a backup.
mod bundle;
mod bundle_archive;
mod bundle_commands;
mod bundle_fs;
mod bundle_journal;
mod bundle_policy;
mod compatibility;
mod download;
mod download_binding;
mod download_dns;
mod download_http;
mod download_policy;
mod planning;
mod preservation_source;
mod signature;
mod staging;
mod staging_fs;
mod staging_journal;
mod storage;

pub(crate) use bundle::InstallCoordinatorSlot;
pub use bundle::{
    BundlePreparation, BundlePreparationFailure, BundlePreparationReceipt, BundlePreparationStatus,
    ExternalInstallJournal, FrozenInstallPublicationInput, InertInstallIntent,
    InstallExclusionInspection, InstallExclusionLease, InstallExclusionReceipt,
    InstallExclusionState, InstallInputCompatibilityBlocker, InstallInputObservation,
    InstallIntentAcknowledgment, InstallIntentBlocker, InstallIntentPreview, InstallIntentReceipt,
    InstallIntentState, InstallJournalInspection, InstallJournalObservedState,
    InstallJournalReceipt, InstallLaunchHealth, InstallReplacementState, OriginalInstallIntent,
    PreparedInstallExclusion, PreparedInstallInputs, PreservedPreviousBundle,
    PreviousBundlePreservation, PreviousBundleReceipt, PreviousBundleStatus,
};
pub use bundle_fs::PreparedTreeObservation;
pub use bundle_policy::{BundlePublisherObservation, NativeBundlePublisher, NativeBundleTrust};
pub use compatibility::{
    compiled_application_capabilities, BinaryCompatibilityObservation,
    BundleCompatibilityObservation,
};
pub use download::ReleaseDownload;
pub use download_binding::ReleaseDownloadProvenance;
pub use download_policy::GitHubReleaseAsset;
pub use planning::{
    inspect_rollback_backup, AuthenticatedBackupObservation, BackupObservation, Eligibility,
    NativeInstallation, RollbackRequirement, UpdatePlan,
};
pub use preservation_source::InstalledBundleObservation;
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
pub const PRODUCTION_BUNDLE_TRUST: NativeBundleTrust = NativeBundleTrust::unprovisioned();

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
mod candidate_handoff_tests;
#[cfg(test)]
mod download_tests;
#[cfg(test)]
mod staging_tests;
#[cfg(test)]
mod tests;

mod installed_identity;
mod installed_identity_resource;
mod installed_image;
pub use installed_identity::{
    InstalledIdentityVerifier, InstalledReleaseObservation, VerifiedInstalledRelease,
};

pub use installed_identity::download_owned::OriginalReleaseDownload;
