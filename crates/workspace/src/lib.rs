//! Application-owned workspace snapshots and encrypted APFS volume lifecycle.
//! These primitives do not qualify native-agent containment or authorize execution.

pub mod agent_copy;
mod git_refs;
mod helper;
mod project_diff;
pub mod source_control;
pub use project_diff::{
    inspect_project_diff, inspect_project_file_diff, ProjectDiffChange, ProjectDiffContent,
    ProjectDiffEntry, ProjectDiffInspection, ProjectDiffLayer, ProjectDiffLimits, ProjectFileDiff,
};
mod qualification_fixture;
pub use qualification_fixture::{
    BoundaryCanariesV1, ExperimentConfigurationObservation,
    ExperimentConfigurationRuntimeObservation, ExperimentRuntimeNode, ExperimentRuntimeNodeKind,
    HeldExperimentConfiguration, HeldMetadataConfiguration, HeldQualificationCanaryAnchor,
    HeldQualificationDirectory, HeldQualificationParent, MaterializedQualificationFixture,
    QualificationCanaryIdentities, QualificationFixtureFile, QualificationFixtureKind,
    QualificationFixtureManifest, QualificationFixtureNode, QualificationFixtureRecord,
    QualificationPhysicalIdentity, EXPERIMENT_CONFIGURATION_CHILD,
    EXPERIMENT_CONFIGURATION_MAX_BYTES, EXPERIMENT_RUNTIME_MAX_DECLARED_BYTES,
    EXPERIMENT_RUNTIME_MAX_DEPTH, EXPERIMENT_RUNTIME_MAX_NODES, EXPERIMENT_RUNTIME_MAX_PATH_BYTES,
    METADATA_CONFIGURATION_CHILD,
};
mod review_timers;
pub use review_timers::{NativeReviewTimers, ReviewDeadline, ReviewTimerScope};
mod safe_fs;
mod snapshot;
mod volume;

pub use helper::{HelperInterruption, VolumeCancellation, VolumeOperationOptions};
pub use snapshot::{
    capture, capture_worker_output, classify_candidate_application,
    classify_candidate_application_with_journal, materialize, merge_snapshots,
    observe_candidate_destination, observe_edited_tree, observe_worker_output_tree,
    prepare_candidate_application, reopen_baseline, ApplicationAccessibleXattrs, ApplicationChange,
    ApplicationClaim, ApplicationDirectoryObservation, ApplicationEffectKind,
    ApplicationFileObservation, ApplicationIdentity, ApplicationJournal, ApplicationManifest,
    ApplicationObservation, ApplicationProgress, ApplicationRecovery, ApplicationRecoveryEntry,
    ApplicationRecoveryKind, CandidateDestinationChange, CandidateDestinationEntry,
    CandidateDestinationIndexEntry, CandidateDestinationIssue, CandidateDestinationKind,
    CandidateDestinationLimits, CandidateDestinationObservation, CandidateDestinationRecord,
    CapturedWorkerOutput, ClaimedApplicationEffect, DriftReport, EditedTreeLimits,
    EditedTreeObservation, EditedTreeRecord, FileFingerprint, GitIndexEntry, HeadObservation,
    ManagedRepository, MergedCheckPhase, MergedSnapshotMaterializationObservation,
    MergedSnapshotTree, MergedSnapshotTreeRecord, ObservedDirectoryIdentity, ObservedPath,
    PathChange, RetainedCandidateApplication, RetainedDependencySnapshotMaterializer,
    RetainedMergedSnapshotMaterializer, RetainedSnapshotMaterializer, Snapshot, SnapshotLimits,
    SnapshotMaterializationIdentity, SnapshotMaterializationObservation,
    SnapshotMaterializationPolicy, SnapshotMaterializationRetention, SnapshotMerge,
    SnapshotMergeConflict, SnapshotMergeConflictKind, SnapshotMergeInput, SnapshotMergeLimits,
    SnapshotMergeRecord, SnapshotMutationGate, SnapshotMutationGuard, SnapshotMutationKind,
    SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES, SNAPSHOT_ARCHIVE_VERSION,
};
pub use volume::{
    ExperimentRootObservation, ExperimentVolumeRoot, ExperimentVolumeRootFailure, MountedVolume,
    RetainedVolumeFailure, VolumeFailureStage, VolumeLifecycleState, VolumeMutation,
    VolumeReconciliation, VolumeRetention, VolumeStatus, WorkspaceVolume,
};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("workspace I/O operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("Git object operation failed: {0}")]
    Git(#[from] git2::Error),
    #[error("invalid serialized workspace metadata: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid property list: {0}")]
    Plist(#[from] plist::Error),
    #[error("unsafe or unsupported workspace path: {0}")]
    UnsafePath(String),
    #[error("source changed while the snapshot was being captured")]
    SourceChanged,
    #[error("snapshot exceeds configured size limits")]
    SizeLimit,
    #[error("snapshot integrity check failed")]
    Integrity,
    #[error("workspace destination already exists")]
    DestinationExists,
    #[error("unsupported workspace object or repository: {0}")]
    Unsupported(String),
    #[error("volume ownership or mount identity could not be verified")]
    VolumeIdentity,
    #[error("encrypted workspace volume command failed: {0}")]
    VolumeCommand(String),
    #[error("workspace helper interrupted: {0:?}; a started operation may require reconciliation")]
    HelperInterrupted(HelperInterruption),
    #[error("workspace volume has an unresolved lifecycle operation; reconcile before use")]
    ReconciliationRequired,
}
