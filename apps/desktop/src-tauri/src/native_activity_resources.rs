//! Exact native resource custody for integrated live families. No path, stored
//! receipt, digest or status can construct these owners or release their scopes.
use super::*;
use crate::application_lock::ApplicationLockLease;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::BlobStore;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    ProjectSelection {
        original: Uuid,
        request_digest: String,
    },
    DirectChatPreparation {
        original: Uuid,
        project: Uuid,
        request_digest: String,
    },
    SimulationCommand {
        original: Uuid,
        request_digest: String,
    },
    LearningEvaluationPrepare {
        project: Uuid,
        evaluation: Uuid,
    },
    LearningReviewer {
        original: Uuid,
        project: Uuid,
        job: Uuid,
    },
    ProviderConnections {
        original: Uuid,
    },
    GithubIssueTask {
        original: Uuid,
        project: Uuid,
    },
    ExternalPublication {
        original: Uuid,
        project: Uuid,
    },
    ExternalHistory {
        original: Uuid,
        project: Uuid,
    },
    ExternalBroker {
        original: Uuid,
        project: Uuid,
    },
    ExternalProjectGrant {
        original: Uuid,
        project: Uuid,
    },
    LearningReview {
        original: Uuid,
        project: Uuid,
    },
    GithubPublicationWorkflow {
        original: Uuid,
        project: Uuid,
    },
    GithubPublicationGrant {
        original: Uuid,
        project: Uuid,
    },
    GithubPublicationCredential {
        original: Uuid,
        connection: Uuid,
    },
    LearningMemory {
        original: Uuid,
        project: Uuid,
    },
    ExternalCredentialSetup {
        original: Uuid,
        connection: Uuid,
    },
    CandidateRead {
        project: Uuid,
        original: Uuid,
    },
    CandidateTask {
        project: Uuid,
        original: Uuid,
        family: Family,
    },
    IdeService {
        project: Uuid,
        request_digest: String,
    },
    ChatExport {
        project: Uuid,
        original: Uuid,
    },
    ProjectCapture {
        project: Uuid,
        original: Uuid,
    },
    ManagedProbe {
        command: Uuid,
        probe: Uuid,
        job: Uuid,
        revision: u64,
    },
    Experiment {
        command: Uuid,
        experiment: Uuid,
    },
    RuntimeInspection {
        command: Uuid,
    },
    SkillsSave {
        project: Uuid,
        request_digest: String,
    },
    Startup,
    ReleaseIdentity,
    ReleaseDownload,
    ArchivePublications,
    WorkspacePreparation {
        project: Uuid,
        request_digest: String,
    },
    Recovery,
    Inbox,
    Worker {
        job: Uuid,
        request_digest: String,
    },
    Supervisor {
        project: Uuid,
        team: Uuid,
        request_digest: String,
    },
    ArchiveIdentities {
        epoch: Uuid,
        manifest_digest: String,
    },
    ArchiveBackfill {
        project: Uuid,
        epoch: Uuid,
        manifest_digest: String,
    },
    Workbench {
        family: Family,
        project: Uuid,
        request_digest: String,
    },
}
impl Scope {
    pub(crate) fn ide_service(request: &crate::ide_workspace::ServiceStart) -> Result<Self> {
        Ok(Self::IdeService {
            project: request.scope.expected_project_id,
            request_digest: digest(request)?,
        })
    }
    pub(crate) fn skills_save(
        request: &codeswitch_orchestrator::skills::SkillSaveRequest,
    ) -> Result<Self> {
        Ok(Self::SkillsSave {
            project: request.scope.expected_project_id,
            request_digest: digest(request)?,
        })
    }
    pub(crate) fn workspace(
        request: &codeswitch_orchestrator::workspace_jobs::PrepareAssignmentWorkspaceRequest,
    ) -> Result<Self> {
        Ok(Self::WorkspacePreparation {
            project: request.selection.expected_project_id,
            request_digest: digest(request)?,
        })
    }
    pub(crate) fn worker(
        request: &codeswitch_orchestrator::worker_request::PrepareAssignmentWorkerRequest,
    ) -> Result<Self> {
        Ok(Self::Worker {
            job: request.job_id,
            request_digest: digest(request)?,
        })
    }
    pub(crate) fn supervisor(
        request: &codeswitch_orchestrator::supervisor_request::PrepareSupervisorRequest,
    ) -> Result<Self> {
        Ok(Self::Supervisor {
            project: request.selection.expected_project_id,
            team: request.selection.expected_team_id,
            request_digest: digest(request)?,
        })
    }
    fn matches(&self, family: Family) -> bool {
        match (self, family) {
            (
                Self::ProjectSelection {
                    original,
                    request_digest,
                },
                Family::ProjectSelection,
            ) => !original.is_nil() && request_digest.len() == 64,
            (
                Self::DirectChatPreparation {
                    original,
                    project,
                    request_digest,
                },
                Family::DirectChatPreparation,
            ) => !original.is_nil() && !project.is_nil() && request_digest.len() == 64,

            (
                Self::SimulationCommand {
                    original,
                    request_digest,
                },
                Family::SimulationCommand,
            ) => !original.is_nil() && request_digest.len() == 64,
            (
                Self::LearningEvaluationPrepare {
                    project,
                    evaluation,
                },
                Family::LearningEvaluationPrepare,
            ) => !project.is_nil() && !evaluation.is_nil(),
            (
                Self::LearningReviewer {
                    original,
                    project,
                    job,
                },
                Family::LearningReviewer,
            ) => !original.is_nil() && !project.is_nil() && !job.is_nil(),
            (Self::ProviderConnections { original }, Family::ProviderConnections) => {
                !original.is_nil()
            }
            (Self::GithubIssueTask { original, project }, Family::GithubIssueTask) => {
                !original.is_nil() && !project.is_nil()
            }
            (
                Self::GithubPublicationWorkflow { original, project },
                Family::GithubPublicationWorkflow,
            ) => !original.is_nil() && !project.is_nil(),
            (
                Self::GithubPublicationGrant { original, project },
                Family::GithubPublicationGrant,
            ) => !original.is_nil() && !project.is_nil(),
            (
                Self::GithubPublicationCredential {
                    original,
                    connection,
                },
                Family::GithubPublicationCredential,
            ) => !original.is_nil() && !connection.is_nil(),
            (Self::ExternalPublication { original, project }, Family::ExternalPublication) => {
                !original.is_nil() && !project.is_nil()
            }
            (Self::ExternalHistory { original, project }, Family::ExternalHistory) => {
                !original.is_nil() && !project.is_nil()
            }
            (Self::ExternalBroker { original, project }, Family::ExternalBroker) => {
                !original.is_nil() && !project.is_nil()
            }
            (Self::ExternalProjectGrant { original, project }, Family::ExternalProjectGrant) => {
                !original.is_nil() && !project.is_nil()
            }
            (Self::LearningMemory { original, project }, Family::LearningMemory) => {
                !original.is_nil() && !project.is_nil()
            }
            (Self::LearningReview { original, project }, Family::LearningReview) => {
                !original.is_nil() && !project.is_nil()
            }
            (
                Self::ExternalCredentialSetup {
                    original,
                    connection,
                },
                Family::ExternalCredentialSetup,
            ) => !original.is_nil() && !connection.is_nil(),
            (
                Self::ArchiveIdentities {
                    epoch,
                    manifest_digest,
                },
                Family::ArchiveIdentities,
            ) => {
                !epoch.is_nil()
                    && manifest_digest.len() == 64
                    && manifest_digest
                        .bytes()
                        .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
            }
            (Self::CandidateRead { project, original }, Family::CandidateRead) => {
                !project.is_nil() && !original.is_nil()
            }
            (
                Self::CandidateTask {
                    project,
                    original,
                    family: original_family,
                },
                family,
            ) => {
                !project.is_nil()
                    && !original.is_nil()
                    && *original_family == family
                    && matches!(family, Family::CandidateCreate | Family::CandidateReview)
            }
            (
                Self::IdeService {
                    project,
                    request_digest,
                },
                Family::IdeService,
            ) => !project.is_nil() && request_digest.len() == 64,
            (Self::ChatExport { project, original }, Family::ChatExport) => {
                !project.is_nil() && !original.is_nil()
            }
            (Self::ProjectCapture { project, original }, Family::ProjectCapture) => {
                !project.is_nil() && !original.is_nil()
            }
            (
                Self::ManagedProbe {
                    command,
                    probe,
                    job,
                    revision,
                },
                Family::ManagedProbe,
            ) => !command.is_nil() && !probe.is_nil() && !job.is_nil() && *revision > 0,
            (
                Self::Experiment {
                    command,
                    experiment,
                },
                Family::Experiment,
            ) => !command.is_nil() && !experiment.is_nil(),
            (Self::RuntimeInspection { command }, Family::RuntimeInspection) => !command.is_nil(),
            (
                Self::WorkspacePreparation {
                    project,
                    request_digest,
                },
                Family::WorkspacePreparation,
            ) => !project.is_nil() && request_digest.len() == 64,
            (
                Self::SkillsSave {
                    project,
                    request_digest,
                },
                Family::SkillsSave,
            ) => !project.is_nil() && request_digest.len() == 64,
            (Self::ReleaseIdentity, Family::ReleaseIdentity) => true,
            (Self::ReleaseDownload, Family::ReleaseDownload) => true,
            (Self::ArchivePublications, Family::ArchivePublications) => true,
            (Self::Recovery, Family::Recovery) | (Self::Inbox, Family::Inbox) => true,
            (
                Self::ArchiveBackfill {
                    project,
                    epoch,
                    manifest_digest,
                },
                Family::ArchiveBackfill,
            ) => {
                !project.is_nil()
                    && !epoch.is_nil()
                    && manifest_digest.len() == 64
                    && manifest_digest
                        .bytes()
                        .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            }
            (
                Self::Worker {
                    job,
                    request_digest,
                },
                Family::Worker,
            ) => !job.is_nil() && request_digest.len() == 64,
            (
                Self::Supervisor {
                    project,
                    team,
                    request_digest,
                },
                Family::Supervisor,
            ) => !project.is_nil() && !team.is_nil() && request_digest.len() == 64,
            (
                Self::Workbench {
                    family: expected,
                    project,
                    request_digest,
                },
                family,
            ) => {
                family == *expected
                    && super::workbench::family_supported(family)
                    && !project.is_nil()
                    && request_digest.len() == 64
            }
            _ => false,
        }
    }
}

/// Strong original owners retained both by the actual producer and the ledger.
/// There is no Clone/Serde/from-path constructor or public raw lock handle.
pub(crate) struct Resources {
    pub(super) release_download:
        std::sync::OnceLock<Arc<crate::release_update_broker::download::RetainedDownload>>,
    pub(super) release_identity:
        std::sync::OnceLock<Arc<crate::release_update_broker::RetainedIdentity>>,
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _blobs: Arc<BlobStore>,
    _application_lock: ApplicationLockLease,
    _scope: Scope,
    pub(super) archive_publications_ready: std::sync::atomic::AtomicBool,
    pub(super) archive_source_census:
        std::sync::OnceLock<super::archive_backfill::SourceCensusSlot>,
    pub(super) archive_publications:
        std::sync::OnceLock<Arc<Mutex<crate::direct_chat::ArchivePendingPublications>>>,
}
impl Resources {
    pub(super) fn direct_chat_preparation(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
        request_digest: String,
    ) -> Result<Arc<Self>> {
        let scope = Scope::DirectChatPreparation {
            project,
            original,
            request_digest,
        };
        if !scope.matches(Family::DirectChatPreparation) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn project_selection(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        request_digest: String,
    ) -> Result<Arc<Self>> {
        let scope = Scope::ProjectSelection {
            original,
            request_digest,
        };
        if !scope.matches(Family::ProjectSelection) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn simulation_command(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        request_digest: String,
    ) -> Result<Arc<Self>> {
        let scope = Scope::SimulationCommand {
            original,
            request_digest,
        };
        if !scope.matches(Family::SimulationCommand) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn provider_connections(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
    ) -> Result<Arc<Self>> {
        let scope = Scope::ProviderConnections { original };
        if !scope.matches(Family::ProviderConnections) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn learning_memory(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        let scope = Scope::LearningMemory { original, project };
        if !scope.matches(Family::LearningMemory) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn learning_evaluation_prepare(
        runtime: &crate::DesktopRuntime,
        project: Uuid,
        evaluation: Uuid,
    ) -> Result<Arc<Self>> {
        let scope = Scope::LearningEvaluationPrepare {
            project,
            evaluation,
        };
        if !scope.matches(Family::LearningEvaluationPrepare) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn learning_evaluation_prepare_matches(
        &self,
        project: Uuid,
        evaluation: Uuid,
    ) -> bool {
        self._scope
            == Scope::LearningEvaluationPrepare {
                project,
                evaluation,
            }
    }
    pub(super) fn learning_reviewer(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
        job: Uuid,
    ) -> Result<Arc<Self>> {
        let scope = Scope::LearningReviewer {
            original,
            project,
            job,
        };
        if !scope.matches(Family::LearningReviewer) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn learning_reviewer_matches(
        &self,
        original: Uuid,
        project: Uuid,
        job: Uuid,
    ) -> bool {
        self._scope
            == Scope::LearningReviewer {
                original,
                project,
                job,
            }
    }

    pub(super) fn learning_review(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        let scope = Scope::LearningReview { original, project };
        if !scope.matches(Family::LearningReview) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&runtime.service),
            session: Arc::clone(&runtime.execution_session),
            _blobs: Arc::clone(&runtime.blobs),
            _application_lock: runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(super) fn ide_request_matches(
        &self,
        request: &crate::ide_workspace::ServiceStart,
    ) -> Result<bool> {
        Ok(self._scope == Scope::ide_service(request)?)
    }
    pub(super) fn capture_matches(&self, project: Uuid, original: Uuid) -> bool {
        self._scope == Scope::ProjectCapture { project, original }
    }
    pub(crate) fn matches_skill_blobs(&self, blobs: &Arc<BlobStore>) -> bool {
        matches!(self._scope, Scope::SkillsSave { .. }) && Arc::ptr_eq(&self._blobs, blobs)
    }
    pub(super) fn managed_probe_matches(
        &self,
        request: &codeswitch_orchestrator::managed_runtime_probe::StartManagedRuntimeProbeRequest,
    ) -> bool {
        self._scope
            == Scope::ManagedProbe {
                command: request.command_id,
                probe: request.probe_id,
                job: request.job_id,
                revision: request.expected_job_revision,
            }
    }
    pub(super) fn experiment_matches(&self, command: Uuid, experiment: Uuid) -> bool {
        self._scope
            == Scope::Experiment {
                command,
                experiment,
            }
    }
    pub(super) fn inspection_request_matches(&self, command: Uuid) -> bool {
        self._scope == Scope::RuntimeInspection { command }
    }
    pub(super) fn workspace_request_matches(
        &self,
        request: &codeswitch_orchestrator::workspace_jobs::PrepareAssignmentWorkspaceRequest,
    ) -> Result<bool> {
        Ok(self._scope == Scope::workspace(request)?)
    }
    pub(super) fn supervisor_request_matches(
        &self,
        request: &codeswitch_orchestrator::supervisor_request::PrepareSupervisorRequest,
    ) -> Result<bool> {
        Ok(self._scope == Scope::supervisor(request)?)
    }
    pub(super) fn github_issue_task(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        let mut resources = Self::external_publication(runtime, original, project)?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::GithubIssueTask { original, project };
        Ok(resources)
    }
    pub(super) fn external_publication(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        if original.is_nil() || project.is_nil() {
            return Err(UNAVAILABLE.into());
        }
        let mut resources = Self::startup_original(
            &runtime.service,
            &runtime.execution_session,
            &runtime.blobs,
            &runtime._application_lock,
        )?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::ExternalPublication { original, project };
        Ok(resources)
    }
    pub(super) fn external_history(
        runtime: &crate::DesktopRuntime,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        if original.is_nil() || project.is_nil() {
            return Err(UNAVAILABLE.into());
        }
        let mut resources = Self::startup_original(
            &runtime.service,
            &runtime.execution_session,
            &runtime.blobs,
            &runtime._application_lock,
        )?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::ExternalHistory { original, project };
        Ok(resources)
    }
    pub(super) fn startup_original(
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        application_lock: &ApplicationLockLease,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(service),
            session: Arc::clone(session),
            _blobs: Arc::clone(blobs),
            _application_lock: application_lock.try_clone().map_err(|_| UNAVAILABLE)?,
            _scope: Scope::Startup,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub(crate) fn service(&self) -> &Arc<CoordinatorService> {
        &self.service
    }
    pub(crate) fn session(&self) -> &Arc<CoreSession> {
        &self.session
    }
    pub(crate) fn blobs(&self) -> &Arc<BlobStore> {
        &self._blobs
    }
    pub(crate) fn application_lock(&self) -> &ApplicationLockLease {
        &self._application_lock
    }
    pub(super) fn same_native_sources(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.service, &other.service)
            && Arc::ptr_eq(&self.session, &other.session)
            && Arc::ptr_eq(&self._blobs, &other._blobs)
    }
    pub(super) fn external_broker(&self, original: Uuid, project: Uuid) -> Result<Arc<Self>> {
        let mut resources = self.external_consent(original, project)?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::ExternalBroker { original, project };
        Ok(resources)
    }
    pub(super) fn github_publication_workflow(
        &self,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        let mut resources = self.external_consent(original, project)?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::GithubPublicationWorkflow { original, project };
        Ok(resources)
    }
    pub(super) fn github_publication_consent(
        &self,
        original: Uuid,
        project: Uuid,
    ) -> Result<Arc<Self>> {
        let mut resources = self.external_consent(original, project)?;
        Arc::get_mut(&mut resources).ok_or(UNAVAILABLE)?._scope =
            Scope::GithubPublicationGrant { original, project };
        Ok(resources)
    }
    pub(super) fn external_consent(&self, original: Uuid, project: Uuid) -> Result<Arc<Self>> {
        if original.is_nil() || project.is_nil() {
            return Err(UNAVAILABLE.into());
        }
        Ok(Arc::new(Self {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(&self.service),
            session: Arc::clone(&self.session),
            _blobs: Arc::clone(&self._blobs),
            _application_lock: self
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            _scope: Scope::ExternalProjectGrant { original, project },
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        }))
    }
    pub(super) fn bind_ticket(&self, ticket: &mut Ticket, scope: Scope) -> Result<Arc<Self>> {
        ticket.bind_original(
            &self.service,
            &self.session,
            &self._blobs,
            &self._application_lock,
            scope,
        )
    }
}

impl Ticket {
    /// The ticket already exists before the runtime lock exposes any backend.
    /// Only original private native DesktopRuntime resources are captured.
    pub(crate) fn bind_runtime(
        &mut self,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
        scope: Scope,
    ) -> Result<Arc<Resources>> {
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
        self.bind_original(
            &runtime.service,
            &runtime.execution_session,
            &runtime.blobs,
            &runtime._application_lock,
            scope,
        )
    }

    /// Startup owns these exact values before DesktopRuntime exists. This method
    /// accepts only native owners, never reopened paths or deserialized metadata.
    pub(crate) fn bind_original(
        &mut self,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        application_lock: &ApplicationLockLease,
        scope: Scope,
    ) -> Result<Arc<Resources>> {
        let mut inner = self.owner.lock()?;
        if self.exact(&mut inner)?.attempted || !scope.matches(self.family) {
            return Err(UNAVAILABLE.into());
        }
        if inner.resources.contains_key(&(self.family, self.original)) {
            return Err(UNAVAILABLE.into());
        }
        let resources = Arc::new(Resources {
            release_identity: std::sync::OnceLock::new(),
            release_download: std::sync::OnceLock::new(),
            service: Arc::clone(service),
            session: Arc::clone(session),
            _blobs: Arc::clone(blobs),
            _application_lock: application_lock.try_clone().map_err(|_| UNAVAILABLE)?,
            _scope: scope,
            archive_publications: std::sync::OnceLock::new(),
            archive_source_census: std::sync::OnceLock::new(),
            archive_publications_ready: std::sync::atomic::AtomicBool::new(false),
        });
        next(&mut inner)?;
        inner
            .resources
            .insert((self.family, self.original), Arc::clone(&resources));
        Ok(resources)
    }
}

#[cfg(test)]
#[path = "native_activity_resources_tests.rs"]
pub(crate) mod tests;

fn digest(value: &impl serde::Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(|_| UNAVAILABLE)?;
    if bytes.len() > 16 * 1024 {
        return Err(UNAVAILABLE.into());
    }
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/native-activity/request/v1\0");
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
