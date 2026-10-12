//! Fixed missing coverage for the initial live admission slice. This list is
//! native source, not caller-selected input; even an empty observation is partial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MissingCoverage {
    ExternalConnectionsAndBrokerQualification,
    ReleaseVerificationAndInstallation,
    ExactRuntimeAndSourceBinding,
    ForegroundAndDetachedWriters,
    PendingPublicationsAndAdmissions,
    LegacyChatAndDemo,
    WorkspaceAndDependencies,
    WorkerSupervisorAndApprovalQueues,
    TerminalServiceAndFileEffects,
    SourceControlAndCapture,
    CandidateReviewAndEvaluation,
    RecoveryAndInboxPauseAcknowledgments,
    AuthOriginalProcessSettlement,
    ProbeExperimentAndInspection,
    MaintenanceAndSelection,
    ExportHistorySkillsAndDiscovery,
}

pub(crate) const MISSING: &[MissingCoverage] = &[
    MissingCoverage::ExternalConnectionsAndBrokerQualification,
    MissingCoverage::ReleaseVerificationAndInstallation,
    MissingCoverage::ExactRuntimeAndSourceBinding,
    MissingCoverage::ForegroundAndDetachedWriters,
    MissingCoverage::PendingPublicationsAndAdmissions,
    MissingCoverage::LegacyChatAndDemo,
    MissingCoverage::WorkspaceAndDependencies,
    MissingCoverage::WorkerSupervisorAndApprovalQueues,
    MissingCoverage::TerminalServiceAndFileEffects,
    MissingCoverage::SourceControlAndCapture,
    MissingCoverage::CandidateReviewAndEvaluation,
    MissingCoverage::RecoveryAndInboxPauseAcknowledgments,
    MissingCoverage::AuthOriginalProcessSettlement,
    MissingCoverage::ProbeExperimentAndInspection,
    MissingCoverage::MaintenanceAndSelection,
    MissingCoverage::ExportHistorySkillsAndDiscovery,
];
