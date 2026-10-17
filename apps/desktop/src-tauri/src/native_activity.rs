//! Initial app-instance admission ledger. This observes native scopes only;
//! it never proves all producers are covered or grants backup/activation.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

#[path = "native_activity_census.rs"]
mod census;
pub(crate) use census::MissingCoverage;
#[path = "native_activity_archive_identities.rs"]
pub(crate) mod archive_identities;

#[path = "native_activity_archive_backfill.rs"]
pub(crate) mod archive_backfill;
#[path = "native_activity_resources.rs"]
pub(crate) mod resources;
#[path = "native_activity_workbench.rs"]
pub(crate) mod workbench;

#[path = "native_activity_archive_publications.rs"]
pub(crate) mod archive_publications;
#[path = "native_activity_release_update.rs"]
pub(crate) mod release_update;
#[path = "native_activity_startup_worker.rs"]
pub(crate) mod startup_worker;
#[path = "native_activity_supervisor_task.rs"]
pub(crate) mod supervisor_task;

#[path = "native_activity_workspace_task.rs"]
pub(crate) mod workspace_task;

#[path = "native_activity_runtime_inspection.rs"]
pub(crate) mod runtime_inspection;

#[path = "native_activity_experiment_task.rs"]
pub(crate) mod experiment_task;

#[path = "native_activity_candidate_task.rs"]
pub(crate) mod candidate_task;

#[path = "native_activity_ide_service.rs"]
pub(crate) mod ide_service;

#[path = "native_activity_scm_read.rs"]
pub(crate) mod scm_read;
#[path = "native_activity_scm_recovery.rs"]
pub(crate) mod scm_recovery;
#[path = "native_activity_scm_task.rs"]
pub(crate) mod scm_task;

#[path = "native_activity_candidate_read.rs"]
pub(crate) mod candidate_read;

#[path = "native_activity_chat_export.rs"]
pub(crate) mod chat_export;

#[path = "native_activity_project_capture.rs"]
pub(crate) mod project_capture;

#[path = "native_activity_external_credential.rs"]
pub(crate) mod external_credential;
#[path = "native_activity_github_publication_credential.rs"]
pub(crate) mod github_publication_credential;
#[path = "native_activity_github_publication_grant.rs"]
pub(crate) mod github_publication_grant;

#[path = "native_activity_consent_join.rs"]
mod consent_join;
#[path = "native_activity_external_broker.rs"]
pub(crate) mod external_broker;
#[path = "native_activity_external_grant.rs"]
pub(crate) mod external_grant;
#[path = "native_activity_external_history.rs"]
pub(crate) mod external_history;

#[path = "native_activity_external_publication.rs"]
pub(crate) mod external_publication;
#[path = "native_activity_github_publication_workflow.rs"]
pub(crate) mod github_publication_workflow;
#[allow(dead_code)] // Native owner is integrated by the explicit evaluation IPC adapter.
#[path = "native_activity_learning_evaluation_prepare.rs"]
pub(crate) mod learning_evaluation_prepare;
#[path = "native_activity_learning_memory.rs"]
pub(crate) mod learning_memory;
// No IPC start or genuine restricted qualifier issuer is installed yet.
#[path = "native_activity_learning_review.rs"]
pub(crate) mod learning_review;
#[allow(dead_code)]
#[path = "native_activity_learning_reviewer.rs"]
pub(crate) mod learning_reviewer;

#[path = "native_activity_github_issue_task.rs"]
pub(crate) mod github_issue_task;

#[path = "native_activity_simulation_command.rs"]
pub(crate) mod simulation_command;

#[path = "native_activity_provider_connections.rs"]
pub(crate) mod provider_connections;

#[path = "native_activity_direct_chat_preparation.rs"]
pub(crate) mod direct_chat_preparation;

#[path = "native_activity_project_selection.rs"]
pub(crate) mod project_selection;

const LIMIT: usize = 4096;
const UNAVAILABLE: &str = "Original native activity is unavailable; recovery is required";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Family {
    ProjectSelection,
    DirectChatPreparation,
    SimulationCommand,
    LearningEvaluationPrepare,
    ProviderConnections,
    LearningReview,
    LearningReviewer,
    GithubIssueTask,
    ExternalPublication,
    ExternalHistory,
    LearningMemory,
    ExternalBroker,
    ExternalCredentialSetup,
    GithubPublicationCredential,
    GithubPublicationGrant,
    GithubPublicationWorkflow,
    ExternalProjectGrant,
    CandidateRead,
    CandidateCreate,
    CandidateReview,
    IdeService,
    ChatExport,
    ProjectCapture,
    ManagedProbe,
    Experiment,
    RuntimeInspection,
    ReleaseIdentity,
    ReleaseDownload,
    Startup,
    ClaudeLogin,
    CodexLogin,
    Recovery,
    Inbox,
    Worker,
    Supervisor,
    WorkspacePreparation,
    FileEntry,
    FileSave,
    Terminal,
    TerminalInput,
    Scm,
    ScmRead,
    ScmRecovery,
    ArchiveBackfill,
    ArchiveIdentities,
    ArchivePublications,
    SkillsSave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Held,
    /// The original scope returned, but child/effect settlement is unproven.
    ReturnedRecoveryRequired,
    /// The original ticket was lost/dropped; it cannot be reminted.
    LostRecoveryRequired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub family: Family,
    pub original: Uuid,
    pub generation: u64,
    pub state: State,
    pub attempted: bool,
}

struct Inner {
    project_selections: BTreeMap<Uuid, Arc<project_selection::Task>>,
    project_selections_retired: BTreeMap<Uuid, (String, Uuid)>,
    direct_chat_preparations: BTreeMap<Uuid, Arc<direct_chat_preparation::Task>>,
    direct_chat_preparations_retired: BTreeMap<Uuid, (String, Uuid)>,
    simulation_tasks: BTreeMap<Uuid, Arc<simulation_command::Task>>,
    learning_evaluation_preparations: BTreeMap<Uuid, Arc<learning_evaluation_prepare::Task>>,
    provider_connection_tasks: BTreeMap<Uuid, Arc<provider_connections::Task>>,
    learning_review_tasks: BTreeMap<Uuid, Arc<learning_review::Task>>,
    learning_reviewer_tasks: BTreeMap<Uuid, Arc<learning_reviewer::Task>>,
    github_issue_tasks: BTreeMap<Uuid, Arc<github_issue_task::Task>>,
    external_publication_tasks: BTreeMap<Uuid, Arc<external_publication::Task>>,
    external_publication_retired: std::collections::VecDeque<external_publication::View>,
    external_history_tasks: BTreeMap<Uuid, Arc<external_history::Task>>,
    external_history_retired: std::collections::VecDeque<external_history::View>,
    learning_memory_tasks: BTreeMap<Uuid, Arc<learning_memory::Task>>,
    external_broker_tasks: BTreeMap<Uuid, Arc<external_broker::Task>>,
    external_grant_tasks: BTreeMap<Uuid, Arc<external_grant::Task>>,
    github_publication_workflow_tasks: BTreeMap<Uuid, Arc<github_publication_workflow::Task>>,
    github_publication_grant_tasks: BTreeMap<Uuid, Arc<github_publication_grant::Task>>,
    external_credential_tasks: BTreeMap<Uuid, Arc<external_credential::Task>>,
    github_publication_credential_tasks: BTreeMap<Uuid, Arc<github_publication_credential::Task>>,
    scm_reads: BTreeMap<Uuid, Arc<scm_read::Task>>,
    scm_recoveries: BTreeMap<Uuid, Arc<scm_recovery::Task>>,
    scm_reads_retired: u64,
    scm_reads_latest_retired_generation: u64,
    archive_identities: BTreeMap<Uuid, Arc<archive_identities::Task>>,
    candidate_reads: BTreeMap<(Family, Uuid), Arc<candidate_read::Task>>,
    scm_tasks: BTreeMap<Uuid, Arc<scm_task::Task>>,
    candidate_tasks: BTreeMap<(Family, Uuid), Arc<candidate_task::Task>>,
    ide_services: BTreeMap<Uuid, Arc<crate::ide_workspace::services::owner::Owner>>,
    export_tasks: BTreeMap<Uuid, Arc<chat_export::Task>>,
    export_controls: BTreeMap<Uuid, chat_export::Control>,
    capture_active: Option<Uuid>,
    capture_keys: BTreeMap<String, Uuid>,
    project_captures: BTreeMap<Uuid, Arc<project_capture::Task>>,
    skills_saves: BTreeMap<Uuid, Arc<skills_save::Task>>,
    managed_probes: BTreeMap<Uuid, Arc<managed_probe::Task>>,
    experiment_tasks: BTreeMap<Uuid, Arc<experiment_task::Task>>,
    runtime_inspections: BTreeMap<Uuid, Arc<runtime_inspection::Task>>,
    workspace_tasks: BTreeMap<Uuid, Arc<workspace_task::Task>>,
    generation: u64,
    capture: Option<Uuid>,
    entries: BTreeMap<(Family, Uuid), Entry>,
    resources: BTreeMap<(Family, Uuid), Arc<resources::Resources>>,
    startup_workers: BTreeMap<Uuid, Arc<startup_worker::Task>>,
    supervisor_tasks: BTreeMap<Uuid, Arc<supervisor_task::Task>>,
}

/// Created once by native app setup, before startup and independent auth brokers.
/// This is not a global path map and has no serialized or restart constructor.
pub(crate) struct NativeActivity {
    project_selection_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    direct_chat_preparation_session: Uuid,
    direct_chat_preparation_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    simulation_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    learning_evaluation_prepare_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    provider_connection_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    learning_review_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    learning_reviewer_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    github_issue_controls: Mutex<BTreeMap<Uuid, codeswitch_workspace::VolumeCancellation>>,
    external_publication_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    external_history_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    learning_memory_controls: Mutex<BTreeMap<Uuid, Arc<std::sync::atomic::AtomicBool>>>,
    external_broker_controls:
        Mutex<BTreeMap<Uuid, codeswitch_orchestrator::external_connections::broker::BrokerStop>>,
    github_publication_workflow_controls:
        Mutex<BTreeMap<Uuid, github_publication_workflow::Control>>,
    github_publication_grant_controls: Mutex<
        BTreeMap<Uuid, codeswitch_orchestrator::external_connections::publication_grant::GrantStop>,
    >,
    external_grant_controls:
        Mutex<BTreeMap<Uuid, codeswitch_orchestrator::external_connections::grant::GrantStop>>,
    github_publication_credential_controls: Mutex<
        BTreeMap<
            Uuid,
            codeswitch_orchestrator::external_connections::publication_setup::SetupControl,
        >,
    >,
    external_credential_controls:
        Mutex<BTreeMap<Uuid, codeswitch_orchestrator::external_connections::setup::SetupControl>>,
    inner: Mutex<Inner>,
}

/// One original scope. Moving it transfers custody; copying IDs cannot do so.
pub(crate) struct Ticket {
    owner: Arc<NativeActivity>,
    family: Family,
    original: Uuid,
    generation: u64,
    returned: bool,
}

/// Closes only the explicitly integrated admission roots. Missing families stay
/// incomplete; this must never be accepted by a backup or activation API.
pub(crate) struct Collection {
    owner: Arc<NativeActivity>,
    id: Uuid,
}

/// Read-only original scope observation, not a live owner or settlement proof.
pub(crate) struct Observation {
    owner: Arc<NativeActivity>,
    capture: Uuid,
    generation: u64,
    entries: Vec<Entry>,
    resources: BTreeMap<(Family, Uuid), Arc<resources::Resources>>,
    startup_workers: BTreeMap<Uuid, Arc<startup_worker::Task>>,
}

impl NativeActivity {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            project_selection_controls: Mutex::new(BTreeMap::new()),
            direct_chat_preparation_session: Uuid::new_v4(),
            direct_chat_preparation_controls: Mutex::new(BTreeMap::new()),
            simulation_controls: Mutex::new(BTreeMap::new()),
            provider_connection_controls: Mutex::new(BTreeMap::new()),
            learning_review_controls: Mutex::new(BTreeMap::new()),
            learning_reviewer_controls: Mutex::new(BTreeMap::new()),
            learning_evaluation_prepare_controls: Mutex::new(BTreeMap::new()),
            github_issue_controls: Mutex::new(BTreeMap::new()),
            external_publication_controls: Mutex::new(BTreeMap::new()),
            external_history_controls: Mutex::new(BTreeMap::new()),
            learning_memory_controls: Mutex::new(BTreeMap::new()),
            external_broker_controls: Mutex::new(BTreeMap::new()),
            external_grant_controls: Mutex::new(BTreeMap::new()),
            github_publication_workflow_controls: Mutex::new(BTreeMap::new()),
            github_publication_grant_controls: Mutex::new(BTreeMap::new()),
            external_credential_controls: Mutex::new(BTreeMap::new()),
            github_publication_credential_controls: Mutex::new(BTreeMap::new()),
            inner: Mutex::new(Inner {
                project_selections: BTreeMap::new(),
                project_selections_retired: BTreeMap::new(),
                direct_chat_preparations: BTreeMap::new(),
                direct_chat_preparations_retired: BTreeMap::new(),
                simulation_tasks: BTreeMap::new(),
                provider_connection_tasks: BTreeMap::new(),
                learning_review_tasks: BTreeMap::new(),
                learning_reviewer_tasks: BTreeMap::new(),
                learning_evaluation_preparations: BTreeMap::new(),
                github_issue_tasks: BTreeMap::new(),
                external_publication_tasks: BTreeMap::new(),
                external_publication_retired: std::collections::VecDeque::new(),
                external_history_tasks: BTreeMap::new(),
                external_history_retired: std::collections::VecDeque::new(),
                learning_memory_tasks: BTreeMap::new(),
                external_broker_tasks: BTreeMap::new(),
                external_grant_tasks: BTreeMap::new(),
                github_publication_workflow_tasks: BTreeMap::new(),
                github_publication_grant_tasks: BTreeMap::new(),
                external_credential_tasks: BTreeMap::new(),
                github_publication_credential_tasks: BTreeMap::new(),
                scm_reads: BTreeMap::new(),
                scm_recoveries: BTreeMap::new(),
                scm_reads_retired: 0,
                scm_reads_latest_retired_generation: 0,
                archive_identities: BTreeMap::new(),
                candidate_reads: BTreeMap::new(),
                scm_tasks: BTreeMap::new(),
                candidate_tasks: BTreeMap::new(),
                ide_services: BTreeMap::new(),
                export_tasks: BTreeMap::new(),
                export_controls: BTreeMap::new(),
                capture_active: None,
                capture_keys: BTreeMap::new(),
                project_captures: BTreeMap::new(),
                skills_saves: BTreeMap::new(),
                experiment_tasks: BTreeMap::new(),
                managed_probes: BTreeMap::new(),
                runtime_inspections: BTreeMap::new(),
                workspace_tasks: BTreeMap::new(),
                generation: 0,
                capture: None,
                entries: BTreeMap::new(),
                resources: BTreeMap::new(),
                startup_workers: BTreeMap::new(),
                supervisor_tasks: BTreeMap::new(),
            }),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| UNAVAILABLE.into())
    }

    pub(crate) fn admit(self: &Arc<Self>, family: Family, original: Uuid) -> Result<Ticket> {
        let mut inner = self.lock()?;
        if matches!(
            family,
            Family::ScmRead
                | Family::LearningReviewer
                | Family::LearningEvaluationPrepare
                | Family::SimulationCommand
        ) || original.is_nil()
            || inner.capture.is_some()
            || inner.entries.len() >= LIMIT
            || inner.entries.contains_key(&(family, original))
            || (family == Family::ExternalProjectGrant
                && inner
                    .entries
                    .keys()
                    .filter(|(f, _)| *f == Family::ExternalProjectGrant)
                    .count()
                    >= 32)
            || (matches!(
                family,
                Family::ExternalCredentialSetup | Family::GithubPublicationCredential
            ) && inner.entries.keys().filter(|(f, _)| *f == family).count() >= 16)
            || (family == Family::SkillsSave
                && inner
                    .entries
                    .keys()
                    .filter(|(f, _)| *f == Family::SkillsSave)
                    .count()
                    >= skills_save::LIVE)
        {
            return Err(UNAVAILABLE.into());
        }
        let generation = next(&mut inner)?;
        inner.entries.insert(
            (family, original),
            Entry {
                family,
                original,
                generation,
                state: State::Held,
                attempted: false,
            },
        );
        Ok(Ticket {
            owner: Arc::clone(self),
            family,
            original,
            generation,
            returned: false,
        })
    }

    // No production caller yet: the root must wire every mandatory family and
    // compose exact Store/Core/blob/lock custody before any positive barrier.
    #[allow(dead_code)]
    pub(crate) fn collect(self: &Arc<Self>) -> Result<Collection> {
        let mut inner = self.lock()?;
        if inner.capture.is_some() {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        let id = Uuid::new_v4();
        inner.capture = Some(id);
        Ok(Collection {
            owner: Arc::clone(self),
            id,
        })
    }
}

impl Ticket {
    fn exact<'a>(&self, inner: &'a mut Inner) -> Result<&'a mut Entry> {
        inner
            .entries
            .get_mut(&(self.family, self.original))
            .filter(|e| e.generation == self.generation && e.state == State::Held)
            .ok_or_else(|| UNAVAILABLE.into())
    }

    /// Call before the first spawn, persistence attempt or native effect. A
    /// collection may have closed new admission after this scope was admitted;
    /// its already-held original remains visible and cannot be declared absent.
    pub(crate) fn begin(&mut self) -> Result<()> {
        let mut inner = self.owner.lock()?;
        if (matches!(
            self.family,
            Family::ArchiveIdentities
                | Family::ScmRead
                | Family::CandidateRead
                | Family::CandidateCreate
                | Family::CandidateReview
                | Family::IdeService
                | Family::ChatExport
                | Family::ExternalCredentialSetup
                | Family::GithubPublicationCredential
                | Family::ExternalProjectGrant
                | Family::ProjectCapture
                | Family::ManagedProbe
                | Family::WorkspacePreparation
                | Family::RuntimeInspection
                | Family::Experiment
                | Family::SkillsSave
        ) && inner.capture.is_some())
            || self.exact(&mut inner)?.attempted
            || (matches!(
                self.family,
                Family::CandidateRead
                    | Family::CandidateCreate
                    | Family::CandidateReview
                    | Family::IdeService
                    | Family::ChatExport
                    | Family::ExternalCredentialSetup
                    | Family::GithubPublicationCredential
                    | Family::ExternalProjectGrant
                    | Family::ProjectCapture
                    | Family::ManagedProbe
                    | Family::Experiment
                    | Family::RuntimeInspection
                    | Family::ReleaseIdentity
                    | Family::ReleaseDownload
                    | Family::Recovery
                    | Family::Inbox
                    | Family::Worker
                    | Family::WorkspacePreparation
                    | Family::Supervisor
                    | Family::FileEntry
                    | Family::FileSave
                    | Family::Terminal
                    | Family::TerminalInput
                    | Family::Scm
                    | Family::ScmRead
                    | Family::ScmRecovery
                    | Family::ArchiveBackfill
                    | Family::ArchiveIdentities
                    | Family::ArchivePublications
                    | Family::SkillsSave
            ) && !inner.resources.contains_key(&(self.family, self.original)))
        {
            return Err(UNAVAILABLE.into());
        }
        if self.family == Family::ReleaseIdentity
            && !inner
                .resources
                .get(&(self.family, self.original))
                .is_some_and(|resources| {
                    resources.release_identity.get().is_some_and(|slot| {
                        slot.request_id() == self.original
                            && slot.matches_sources(
                                resources.service(),
                                resources.session(),
                                resources.blobs(),
                            )
                    })
                })
        {
            return Err(UNAVAILABLE.into());
        }
        if self.family == Family::ReleaseDownload
            && !inner
                .resources
                .get(&(self.family, self.original))
                .is_some_and(|resources| {
                    resources.release_download.get().is_some_and(|slot| {
                        slot.request_id() == self.original
                            && slot.matches_sources(
                                resources.service(),
                                resources.session(),
                                resources.blobs(),
                            )
                    })
                })
        {
            return Err(UNAVAILABLE.into());
        }
        if self.family == Family::ArchivePublications
            && inner
                .resources
                .get(&(self.family, self.original))
                .and_then(|r| r.archive_publications.get())
                .is_none()
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        self.exact(&mut inner)?.attempted = true;
        Ok(())
    }

    /// Native pre-effect rejection only. No attempted operation can use this
    /// branch, even if no durable record was found afterward.
    #[allow(dead_code)]
    pub(crate) fn refuse_before_effect(mut self) -> Result<()> {
        {
            let mut inner = self.owner.lock()?;
            if self.exact(&mut inner)?.attempted {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner.entries.remove(&(self.family, self.original));
            inner.resources.remove(&(self.family, self.original));
        }
        self.returned = true;
        Ok(())
    }

    /// Returning a closure is evidence about that scope only. It does not
    /// remove its record, release a child/lease, or make the collection complete.
    pub(crate) fn scope_returned(mut self) -> Result<()> {
        {
            let mut inner = self.owner.lock()?;
            self.exact(&mut inner)?;
            next(&mut inner)?;
            self.exact(&mut inner)?.state = State::ReturnedRecoveryRequired;
        }
        self.returned = true;
        Ok(())
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.returned {
            return;
        }
        // Poison never permits erasure. The entire collection then refuses.
        if let Ok(mut inner) = self.owner.lock() {
            if self.exact(&mut inner).is_ok() && next(&mut inner).is_ok() {
                if let Ok(entry) = self.exact(&mut inner) {
                    entry.state = State::LostRecoveryRequired;
                }
            }
        }
    }
}

// These methods are deliberately unused until a native collector is wired.
// Keeping annotations here avoids an application-wide dead-code exemption.
#[allow(dead_code)]
impl Collection {
    pub(crate) fn observe(&self) -> Result<Observation> {
        let inner = self.owner.lock()?;
        if inner.capture != Some(self.id) {
            return Err(UNAVAILABLE.into());
        }
        Ok(Observation {
            owner: Arc::clone(&self.owner),
            capture: self.id,
            generation: inner.generation,
            entries: inner.entries.values().cloned().collect(),
            resources: inner.resources.clone(),
            startup_workers: inner.startup_workers.clone(),
        })
    }

    pub(crate) fn revalidate(&self, observation: &Observation) -> Result<()> {
        let inner = self.owner.lock()?;
        if !Arc::ptr_eq(&self.owner, &observation.owner)
            || inner.capture != Some(self.id)
            || observation.capture != self.id
            || observation.generation != inner.generation
            || !inner.entries.values().eq(observation.entries.iter())
            || inner.startup_workers.len() != observation.startup_workers.len()
            || inner.startup_workers.iter().any(|(id, task)| {
                !observation
                    .startup_workers
                    .get(id)
                    .is_some_and(|old| Arc::ptr_eq(old, task))
            })
            || inner.resources.len() != observation.resources.len()
            || inner.resources.iter().any(|(key, owner)| {
                !observation
                    .resources
                    .get(key)
                    .is_some_and(|old| Arc::ptr_eq(old, owner))
            })
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    /// Ends this observation scope only. There is no snapshot capability to
    /// retire in this initial module. Future positive composition must own this
    /// method privately and retain closure through actual capability use.
    pub(crate) fn reopen(self) -> Result<()> {
        let mut inner = self.owner.lock()?;
        if inner.capture != Some(self.id) {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.capture = None;
        Ok(())
    }
}

// Dropping Collection intentionally leaves admission closed. There is no
// constructor that adopts that abandoned capture or reopens from a saved ID.

#[allow(dead_code)]
impl Observation {
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn missing_coverage(&self) -> &'static [MissingCoverage] {
        census::MISSING
    }
}

fn next(inner: &mut Inner) -> Result<u64> {
    let generation = inner.generation.checked_add(1).ok_or(UNAVAILABLE)?;
    inner.generation = generation;
    Ok(generation)
}

#[cfg(test)]
#[path = "native_activity_tests.rs"]
mod tests;

#[path = "native_activity_release_download.rs"]
pub(crate) mod release_download;

#[path = "native_activity_managed_probe.rs"]
pub(crate) mod managed_probe;

#[path = "native_activity_skills_save.rs"]
pub(crate) mod skills_save;
