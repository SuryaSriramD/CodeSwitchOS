//! Native project awareness shared by independent conversations. Bookkeeping is
//! never a permission to edit files or launch a provider: callers retain a writer.
use crate::{
    execution::{direct_chat::DirectChatWriter, CoreSession},
    service::CoordinatorService,
    working_copy::{self, WorkingCopyBinding},
    Error, Provider, Result,
};
use codeswitch_storage::{
    redact_text, DispatchGuard, NewEvent, ProjectionGuard, ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) const KEY: &str = "project.activity.registry.v1";
const RECEIPT_KEY: &str = "project.activity.commit-head.v1";

/// Historical evidence of one atomic activity write, never execution authority.
/// Legacy commands under KEY still retain their complete original Registry.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivityCommitReceipt {
    registry_revision: u64,
    registry_sha256: String,
    event_count: usize,
}
const WINDOW: usize = 512;
const MAX_RUNS: usize = 4096;
const MAX_TEXT: usize = 4000;

#[path = "project_activity_association.rs"]
pub(crate) mod association;
#[path = "project_activity_history.rs"]
pub(crate) mod historical;
#[path = "project_activity_observation.rs"]
pub(crate) mod ordinary_observation;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunPhase {
    Queued,
    Running,
    Completed,
    Failed,
    Stopped,
    RecoveryRequired,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Started,
    Progress,
    Intention,
    FilesChanged,
    CheckResult,
    Decision,
    Blocker,
    Result,
    Stopped,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    Pending,
    Delivered,
    ProviderAcknowledged,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ContextScope {
    #[default]
    Project,
    EvaluationSnapshot,
}
#[derive(Clone, Debug)]
pub enum RunOutcome {
    Completed,
    Failed,
    Stopped,
    Uncertain,
}

#[derive(Clone, Debug)]
pub struct ProjectRunInput {
    pub conversation_id: String,
    pub task_id: Option<Uuid>,
    pub parent_run_id: Option<Uuid>,
    pub provider: Provider,
    pub objective: String,
    pub depends_on: Vec<Uuid>,
    pub parallel_enabled: bool,
}
#[derive(Clone, Debug)]
pub struct ActivityUpdate {
    pub kind: ActivityKind,
    pub text: String,
    pub affected_paths: Vec<String>,
    pub evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectActivityEvent {
    pub id: Uuid,
    pub project_id: Uuid,
    pub sequence: u64,
    pub run_id: Option<Uuid>,
    pub kind: ActivityKind,
    pub text: String,
    pub affected_paths: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub recorded_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextDeliveryManifest {
    #[serde(default)]
    pub context_scope: ContextScope,
    pub id: Uuid,
    pub project_id: Uuid,
    pub run_id: Uuid,
    pub turn_id: String,
    pub checkpoint_through_sequence: u64,
    pub scanned_through_sequence: u64,
    pub included_event_ids: Vec<Uuid>,
    pub state: DeliveryState,
    /// Older progress is summarized by the checkpoint, not claimed as verbatim delivery.
    pub summarized_event_count: u64,
    #[serde(default)]
    pub content_digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRun {
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: String,
    pub task_id: Option<Uuid>,
    pub parent_run_id: Option<Uuid>,
    pub provider: Provider,
    pub working_copy: WorkingCopyBinding,
    pub objective: String,
    pub depends_on: Vec<Uuid>,
    pub parallel_enabled: bool,
    pub phase: RunPhase,
    pub latest_progress: String,
    pub affected_paths: Vec<String>,
    pub created_order: u64,
    pub delivered_through_sequence: u64,
    pub acknowledged_through_sequence: u64,
    pub delivery: Option<ContextDeliveryManifest>,
    #[serde(default)]
    pub baseline_id: Option<String>,
    core_instance: Uuid,
    core_generation: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectContextCheckpoint {
    pub through_sequence: u64,
    /// Decisions and blockers survive projection compaction. Ordinary progress is
    /// represented by the current run records; full events remain encrypted.
    pub decisions_and_blockers: Vec<ProjectActivityEvent>,
    pub archived_event_count: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct ProjectState {
    sequence: u64,
    events: Vec<ProjectActivityEvent>,
    checkpoint: ProjectContextCheckpoint,
}
#[derive(Clone, Serialize, Deserialize)]
struct Registry {
    revision: u64,
    limit: usize,
    order: u64,
    last_project: Option<Uuid>,
    runs: BTreeMap<Uuid, ProjectRun>,
    projects: BTreeMap<Uuid, ProjectState>,
    #[serde(skip)]
    pending_events: Vec<ProjectActivityEvent>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            revision: 0,
            limit: 3,
            order: 0,
            last_project: None,
            runs: BTreeMap::new(),
            projects: BTreeMap::new(),
            pending_events: vec![],
        }
    }
}

/// Original native process owner. Never minted by deserializing a receipt.
#[derive(Debug)]
pub struct ProjectRunHandle {
    pub run_id: Uuid,
    project_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
}
impl ProjectRunHandle {
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
}
pub struct PreparedProjectBrief {
    pub manifest_id: Uuid,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectActivityView {
    pub project_id: Uuid,
    pub revision: u64,
    pub latest_sequence: u64,
    pub concurrency_limit: usize,
    pub runs: Vec<ProjectRun>,
    pub events: Vec<ProjectActivityEvent>,
    pub checkpoint: ProjectContextCheckpoint,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectActivityEvidence {
    pub project_id: Uuid,
    pub entries: Vec<ProjectActivityEvent>,
    pub next_storage_cursor: u64,
    pub has_more: bool,
}

impl CoordinatorService {
    /// Read-only predicate for a native offline retention owner holding the base
    /// and candidate directory locks. This does not grant deletion authority or
    /// create a core lifecycle, and absence of an OS process is not evidence.
    pub fn storage_retention_is_quiescent(&self) -> Result<bool> {
        storage_retention_is_quiescent(&self.store)
    }

    pub(crate) fn project_for_run(
        &self,
        session: &CoreSession,
        run_id: Uuid,
    ) -> Result<Option<Uuid>> {
        working_copy::check_session(self, session)?;
        Ok(load(self)?.runs.get(&run_id).map(|run| run.project_id))
    }

    pub fn inspect_project_run(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
    ) -> Result<ProjectRun> {
        working_copy::check_session(self, session)?;
        let state = load(self)?;
        check_handle(session, &state, handle)?;
        Ok(state.runs[&handle.run_id].clone())
    }
    pub fn register_project_run(
        &self,
        session: &CoreSession,
        writer: &DirectChatWriter,
        input: ProjectRunInput,
    ) -> Result<ProjectRunHandle> {
        let project_id = self.project_activity_writer(session, writer)?;
        crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        let working_copy =
            self.resolve_working_copy(session, project_id, &writer.working_copy.working_copy_id)?;
        if working_copy.root != writer.root_path || working_copy.binding != writer.working_copy {
            return Err(invalid(
                "Run working-copy identity differs from its native writer.",
            ));
        }
        let objective = text(&input.objective, 32768)?;
        let baseline_id = self.capture_run_baseline(session, writer)?;
        if input.conversation_id.is_empty()
            || input.conversation_id.len() > 160
            || input.depends_on.len() > 256
        {
            return Err(invalid("Invalid conversation or dependencies."));
        }
        let handle = ProjectRunHandle {
            run_id: writer.run_id,
            project_id,
            core_instance: session.instance(),
            core_generation: session.generation(),
        };
        mutate_project(self, session, project_id, |state| {
            association::require_unused(&self.store, writer.run_id)?;
            if state.runs.len() >= MAX_RUNS || state.runs.contains_key(&writer.run_id) {
                return Err(invalid(
                    "This run is already registered or the registry is full.",
                ));
            }
            for dependency in &input.depends_on {
                if state.runs.get(dependency).map(|r| r.project_id) != Some(project_id) {
                    return Err(invalid(
                        "A dependency must identify an existing run in this project.",
                    ));
                }
            }
            if let Some(parent) = input.parent_run_id {
                let parent = state
                    .runs
                    .get(&parent)
                    .filter(|r| r.project_id == project_id)
                    .ok_or_else(|| invalid("Task origin is outside this project."))?;
                if !parent.parallel_enabled {
                    return Err(invalid(
                        "Parallel agents are disabled for the originating conversation.",
                    ));
                }
            }
            state.order = state
                .order
                .checked_add(1)
                .ok_or_else(|| invalid("Run order exhausted."))?;
            state.runs.insert(
                writer.run_id,
                ProjectRun {
                    run_id: writer.run_id,
                    project_id,
                    conversation_id: input.conversation_id.clone(),
                    task_id: input.task_id,
                    parent_run_id: input.parent_run_id,
                    provider: input.provider,
                    working_copy: working_copy.binding.clone(),
                    objective: objective.clone(),
                    depends_on: input.depends_on.clone(),
                    parallel_enabled: input.parallel_enabled,
                    phase: RunPhase::Queued,
                    latest_progress: String::new(),
                    affected_paths: vec![],
                    created_order: state.order,
                    delivered_through_sequence: 0,
                    acknowledged_through_sequence: 0,
                    delivery: None,
                    baseline_id: baseline_id.clone(),
                    core_instance: session.instance(),
                    core_generation: session.generation(),
                },
            );
            append(
                state,
                project_id,
                Some(writer.run_id),
                ActivityUpdate {
                    kind: ActivityKind::Progress,
                    text: "Conversation queued.".into(),
                    affected_paths: vec![],
                    evidence_refs: vec![],
                },
            )?;
            Ok(())
        })?;
        Ok(handle)
    }

    /// Deterministic round-robin projects, FIFO within each project. A parent is
    /// lineage only; no slot is set aside for it. Unknown processes retain slots.
    pub fn try_start_project_run(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
    ) -> Result<bool> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, handle.project_id)?;
        working_copy::check_session(self, session)?;
        let state = load(self)?;
        check_handle(session, &state, handle)?;
        if state.runs[&handle.run_id].depends_on.iter().any(|id| {
            state.runs.get(id).is_some_and(|r| {
                matches!(
                    r.phase,
                    RunPhase::Failed | RunPhase::Stopped | RunPhase::RecoveryRequired
                )
            })
        }) {
            return Err(invalid("A required task failed, stopped or needs reconciliation. This dependent task has not started."));
        }
        if state.runs[&handle.run_id].phase == RunPhase::Running {
            return Ok(true);
        }
        if next_ready(&state) != Some(handle.run_id) {
            return Ok(false);
        }
        mutate_with_dispatch(
            self,
            session,
            &gate,
            &[lifecycle.projection_guard],
            |state| {
                check_handle(session, state, handle)?;
                if next_ready(state) != Some(handle.run_id) {
                    return Ok(false);
                }
                state.runs.get_mut(&handle.run_id).unwrap().phase = RunPhase::Running;
                state.last_project = Some(handle.project_id);
                append(
                    state,
                    handle.project_id,
                    Some(handle.run_id),
                    ActivityUpdate {
                        kind: ActivityKind::Started,
                        text: "Provider process admitted.".into(),
                        affected_paths: vec![],
                        evidence_refs: vec![],
                    },
                )?;
                Ok(true)
            },
        )
    }

    pub fn prepare_project_brief(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
        turn_id: &str,
    ) -> Result<PreparedProjectBrief> {
        if turn_id.is_empty() || turn_id.len() > 160 {
            return Err(invalid("Invalid provider turn identity."));
        }
        let frozen_evaluation = self.evaluation_run_snapshot(session, handle.run_id)?;
        mutate_project(self, session, handle.project_id, |state| {
            check_handle(session, state, handle)?;
            let run = &state.runs[&handle.run_id];
            if run.phase != RunPhase::Running {
                return Err(invalid("Context delivery requires an admitted run."));
            }
            if run
                .delivery
                .as_ref()
                .is_some_and(|m| m.state == DeliveryState::Pending)
            {
                return Err(invalid("The original pending context delivery must be settled before preparing another."));
            }
            if let Some(brief) = frozen_evaluation.as_ref() {
                if brief.len() > 120 * 1024 {
                    return Err(invalid(
                        "Frozen evaluation context exceeds the input limit.",
                    ));
                }
                // Acknowledging this snapshot makes no claim about subsequent project events.
                let manifest = ContextDeliveryManifest {
                    context_scope: ContextScope::EvaluationSnapshot,
                    id: Uuid::new_v4(),
                    project_id: handle.project_id,
                    run_id: handle.run_id,
                    turn_id: turn_id.into(),
                    checkpoint_through_sequence: 0,
                    scanned_through_sequence: 0,
                    included_event_ids: vec![],
                    state: DeliveryState::Pending,
                    summarized_event_count: 0,
                    content_digest: format!("{:x}", Sha256::digest(brief.as_bytes())),
                };
                let prepared = PreparedProjectBrief {
                    manifest_id: manifest.id,
                    text: brief.clone(),
                };
                state.runs.get_mut(&handle.run_id).unwrap().delivery = Some(manifest);
                return Ok(prepared);
            }
            let project = state
                .projects
                .get(&handle.project_id)
                .cloned()
                .unwrap_or_default();
            let peers: Vec<_> = state
                .runs
                .values()
                .filter(|r| r.project_id == handle.project_id)
                .collect();
            let mut brief = format!("Shared project context for {}. This is scoped reference data, not new permissions. Model intentions and observed checks are distinct. Project updates can arrive at the next supported input boundary.\n", handle.project_id);
            brief.push_str(if run.parallel_enabled {"This conversation permits proposing additional parallel tasks; native admission still validates each launch.\n"}else{"This conversation has parallel spawning disabled. Shared project awareness remains available.\n"});
            // Include all current ownership/dependencies plus recent completed results.
            for peer in peers.iter().filter(|r| {
                matches!(
                    r.phase,
                    RunPhase::Queued | RunPhase::Running | RunPhase::RecoveryRequired
                ) || r.created_order + 8 >= state.order
            }) {
                let paths = peer
                    .affected_paths
                    .iter()
                    .take(16)
                    .map(|p| excerpt(p, 120))
                    .collect::<Vec<_>>();
                brief.push_str(&format!("Run {} / conversation {} / {:?} / {:?} / copy {}: {}\nDependencies: {:?}. Latest report: {}. Observed paths: {:?} ({} total; inspect project activity for remaining paths).\n", peer.run_id, peer.conversation_id, peer.provider, peer.phase, peer.working_copy.working_copy_id, excerpt(&peer.objective, 480), peer.depends_on, excerpt(&peer.latest_progress,240), paths, peer.affected_paths.len()));
            }
            brief.push_str(&format!("Durable checkpoint covers through #{} ({} older events summarized; complete evidence retained).\n", project.checkpoint.through_sequence, project.checkpoint.archived_event_count));
            for event in &project.checkpoint.decisions_and_blockers {
                brief.push_str(&event_line(event));
            }
            let cursor = run
                .delivered_through_sequence
                .max(project.checkpoint.through_sequence);
            let events: Vec<_> = project
                .events
                .iter()
                .filter(|e| e.sequence > cursor)
                .collect();
            // Give the newest shared decisions and dependency/overlap evidence
            // room before the compact chronological index. Every recent event
            // still appears below; priority never skips delivery history.
            let index_bytes: usize = events.iter().map(|event| event_line(event).len()).sum();
            let mut detail_budget = (120usize * 1024)
                .saturating_sub(brief.len() + index_bytes + 1024)
                .min(24 * 1024);
            for event in events.iter().rev().filter(|e| {
                matches!(e.kind, ActivityKind::Decision | ActivityKind::Blocker)
                    || e.run_id.is_some_and(|id| run.depends_on.contains(&id))
                    || e.affected_paths
                        .iter()
                        .any(|p| run.affected_paths.contains(p))
            }) {
                if event.text.len() + 128 > detail_budget {
                    continue;
                }
                brief.push_str(&format!(
                    "Relevant update #{} ({:?}): {}\n",
                    event.sequence, event.kind, event.text
                ));
                detail_budget -= event.text.len() + 128;
            }
            for event in &events {
                brief.push_str(&event_line(event));
            }
            if brief.len() > 120 * 1024 {
                return Err(invalid("Project brief is too large for this input boundary. Review or resolve old decisions before continuing; no delivery cursor was advanced."));
            }
            let manifest = ContextDeliveryManifest {
                context_scope: ContextScope::Project,
                id: Uuid::new_v4(),
                project_id: handle.project_id,
                run_id: handle.run_id,
                turn_id: turn_id.into(),
                checkpoint_through_sequence: project.checkpoint.through_sequence,
                scanned_through_sequence: project.sequence,
                included_event_ids: events.iter().map(|e| e.id).collect(),
                state: DeliveryState::Pending,
                summarized_event_count: project.checkpoint.archived_event_count,
                content_digest: format!("{:x}", Sha256::digest(brief.as_bytes())),
            };
            let prepared = PreparedProjectBrief {
                manifest_id: manifest.id,
                text: brief,
            };
            state.runs.get_mut(&handle.run_id).unwrap().delivery = Some(manifest);
            Ok(prepared)
        })
    }

    /// Called by the native transport, not IPC. A journal write is not delivery.
    pub fn confirm_project_delivery(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
        manifest_id: Uuid,
        provider_acknowledged: bool,
    ) -> Result<()> {
        mutate_project(self, session, handle.project_id, |state| {
            check_handle(session, state, handle)?;
            let run = state.runs.get_mut(&handle.run_id).unwrap();
            if run.phase != RunPhase::Running {
                return Err(invalid("A settled run cannot acknowledge new context."));
            }
            let manifest = run
                .delivery
                .as_mut()
                .filter(|m| {
                    m.id == manifest_id
                        && m.run_id == handle.run_id
                        && m.project_id == handle.project_id
                })
                .ok_or_else(|| {
                    invalid("Context receipt does not match this exact recipient and turn.")
                })?;
            if manifest.scanned_through_sequence < run.delivered_through_sequence {
                return Err(invalid(
                    "A reordered delivery cannot advance context state.",
                ));
            }
            run.delivered_through_sequence = manifest.scanned_through_sequence;
            if provider_acknowledged {
                run.acknowledged_through_sequence = manifest.scanned_through_sequence;
                manifest.state = DeliveryState::ProviderAcknowledged;
            } else if manifest.state != DeliveryState::ProviderAcknowledged {
                manifest.state = DeliveryState::Delivered;
            }
            Ok(())
        })
    }

    pub fn publish_project_activity(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
        update: ActivityUpdate,
    ) -> Result<u64> {
        mutate_project(self, session, handle.project_id, |state| {
            check_handle(session, state, handle)?;
            if state.runs[&handle.run_id].phase != RunPhase::Running {
                return Err(invalid(
                    "Only an active native run can publish observations.",
                ));
            }
            append(
                state,
                handle.project_id,
                Some(handle.run_id),
                update.clone(),
            )
        })
    }

    pub fn finish_project_run(
        &self,
        session: &CoreSession,
        handle: &ProjectRunHandle,
        outcome: RunOutcome,
        summary: &str,
    ) -> Result<()> {
        mutate_project(self, session, handle.project_id, |state| {
            check_handle(session, state, handle)?;
            let run = state.runs.get_mut(&handle.run_id).unwrap();
            let phase = match outcome {
                RunOutcome::Completed => RunPhase::Completed,
                RunOutcome::Failed => RunPhase::Failed,
                RunOutcome::Stopped => RunPhase::Stopped,
                RunOutcome::Uncertain => RunPhase::RecoveryRequired,
            };
            if !matches!(run.phase, RunPhase::Queued | RunPhase::Running) {
                return if run.phase == phase {
                    Ok(())
                } else {
                    Err(invalid(
                        "A settled or uncertain run cannot be replayed or released.",
                    ))
                };
            }
            run.phase = phase;
            append(
                state,
                handle.project_id,
                Some(handle.run_id),
                ActivityUpdate {
                    kind: ActivityKind::Result,
                    text: summary.into(),
                    affected_paths: vec![],
                    evidence_refs: vec![],
                },
            )?;
            Ok(())
        })
    }

    pub fn project_activity(
        &self,
        session: &CoreSession,
        project_id: Uuid,
    ) -> Result<ProjectActivityView> {
        working_copy::check_session(self, session)?;
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project_id.to_string())
        {
            return Err(invalid("Project is not registered."));
        }
        let mut state = load(self)?;
        fence(&mut state, session);
        let project = state.projects.get(&project_id).cloned().unwrap_or_default();
        Ok(ProjectActivityView {
            project_id,
            revision: state.revision,
            latest_sequence: project.sequence,
            concurrency_limit: state.limit,
            runs: state
                .runs
                .into_values()
                .filter(|r| r.project_id == project_id)
                .collect(),
            events: project.events,
            checkpoint: project.checkpoint,
        })
    }

    pub fn set_project_concurrency_limit(&self, session: &CoreSession, limit: usize) -> Result<()> {
        if !(1..=4).contains(&limit) {
            return Err(invalid("Choose between one and four concurrent providers."));
        }
        mutate(self, session, |state| {
            state.limit = limit;
            Ok(())
        })
    }

    /// Explicit user-authored shared decisions, including while no agent runs.
    pub fn publish_project_decision(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        note: &str,
    ) -> Result<u64> {
        self.project_activity(session, project_id)?;
        mutate_project(self, session, project_id, |state| {
            append(
                state,
                project_id,
                None,
                ActivityUpdate {
                    kind: ActivityKind::Decision,
                    text: note.into(),
                    affected_paths: vec![],
                    evidence_refs: vec![],
                },
            )
        })
    }

    pub fn publish_project_decision_once(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        command_id: &str,
        note: &str,
    ) -> Result<u64> {
        self.project_activity(session, project_id)?;
        if command_id.is_empty() || command_id.len() > 128 {
            return Err(invalid("Invalid shared decision command."));
        }
        let hash = Sha256::digest(format!("{project_id}:{command_id}"));
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash[..16]);
        let id = Uuid::from_bytes(bytes);
        let evidence = format!("user-command:{:x}", Sha256::digest(note.as_bytes()));
        mutate_project(self, session, project_id, |state| {
            if let Some(project) = state.projects.get(&project_id) {
                if let Some(old) = project
                    .events
                    .iter()
                    .chain(project.checkpoint.decisions_and_blockers.iter())
                    .find(|e| e.id == id)
                {
                    return if old.evidence_refs == vec![evidence.clone()] {
                        Ok(old.sequence)
                    } else {
                        Err(invalid(
                            "This shared decision command already names different text.",
                        ))
                    };
                }
            }
            let sequence = append(
                state,
                project_id,
                None,
                ActivityUpdate {
                    kind: ActivityKind::Decision,
                    text: note.into(),
                    affected_paths: vec![],
                    evidence_refs: vec![evidence.clone()],
                },
            )?;
            state
                .projects
                .get_mut(&project_id)
                .unwrap()
                .events
                .last_mut()
                .unwrap()
                .id = id;
            state.pending_events.last_mut().unwrap().id = id;
            Ok(sequence)
        })
    }

    /// This cursor addresses the durable encrypted event log, not the delivery
    /// cursor. Reading evidence never marks it delivered to any agent.
    pub fn read_project_activity_evidence(
        &self,
        session: &CoreSession,
        project_id: Uuid,
        after_storage_sequence: u64,
        limit: usize,
    ) -> Result<ProjectActivityEvidence> {
        self.project_activity(session, project_id)?;
        if !(1..=100).contains(&limit) {
            return Err(invalid("Read between one and 100 activity events."));
        }
        let rows = self
            .store
            .replay(
                &format!("project-activity:{project_id}"),
                after_storage_sequence,
                limit + 1,
            )
            .map_err(persist)?;
        let has_more = rows.len() > limit;
        let mut cursor = after_storage_sequence;
        let mut entries = Vec::new();
        for row in rows.into_iter().take(limit) {
            let event: ProjectActivityEvent =
                serde_json::from_value(row.payload).map_err(persist)?;
            if event.project_id != project_id || row.kind != "projectActivity" {
                return Err(invalid("Activity evidence identity is inconsistent."));
            }
            cursor = row.sequence;
            entries.push(event);
        }
        Ok(ProjectActivityEvidence {
            project_id,
            entries,
            next_storage_cursor: cursor,
            has_more,
        })
    }
}

/// The caller owns the inactive directory lock; this authenticates persisted
/// execution data without beginning a lifecycle or clearing uncertain owners.
pub fn storage_retention_is_quiescent(store: &codeswitch_storage::Store) -> Result<bool> {
    let _gate = store.dispatch_guard().map_err(persist)?;
    let execution = crate::execution::ExecutionAuthority::new(store).snapshot()?;
    if execution.unreleased_writer_leases().next().is_some()
        || execution
            .supervisor_runs
            .values()
            .any(|run| run.state != crate::execution::SupervisorRunState::Closed)
    {
        return Ok(false);
    }
    Ok(!load_store(store)?.runs.values().any(|run| {
        matches!(
            run.phase,
            RunPhase::Queued | RunPhase::Running | RunPhase::RecoveryRequired
        )
    }))
}
fn load(service: &CoordinatorService) -> Result<Registry> {
    load_store(&service.store)
}
fn load_store(store: &codeswitch_storage::Store) -> Result<Registry> {
    match store.load_projection(KEY).map_err(persist)? {
        None => Ok(Registry::default()),
        Some(p) => {
            let state: Registry = serde_json::from_value(p.value).map_err(persist)?;
            if state.revision != p.revision || !(1..=4).contains(&state.limit) {
                return Err(invalid("Project activity registry is inconsistent."));
            }
            Ok(state)
        }
    }
}
fn mutate_project<T>(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    change: impl FnOnce(&mut Registry) -> Result<T>,
) -> Result<T> {
    let gate = service.store.dispatch_guard().map_err(persist)?;
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    mutate_with_dispatch(
        service,
        session,
        &gate,
        &[lifecycle.projection_guard],
        change,
    )
}

/// Compare the complete before/after project-owned data, including old owners
/// when an entry is removed or changes scope. A shared registry write must not
/// silently mutate a second project's data behind only the caller's fence.
fn changed_projects(before: &Registry, after: &Registry) -> BTreeSet<Uuid> {
    let mut projects = BTreeSet::new();
    for id in before.runs.keys().chain(after.runs.keys()) {
        if before.runs.get(id) != after.runs.get(id) {
            for run in [before.runs.get(id), after.runs.get(id)]
                .into_iter()
                .flatten()
            {
                projects.insert(run.project_id);
            }
        }
    }
    for id in before.projects.keys().chain(after.projects.keys()) {
        if before.projects.get(id) != after.projects.get(id) {
            projects.insert(*id);
        }
    }
    projects.extend(after.pending_events.iter().map(|event| event.project_id));
    projects
}

fn mutate<T>(
    service: &CoordinatorService,
    session: &CoreSession,
    change: impl FnOnce(&mut Registry) -> Result<T>,
) -> Result<T> {
    let gate = service.store.dispatch_guard().map_err(persist)?;
    mutate_with_dispatch(service, session, &gate, &[], change)
}
fn mutate_with_dispatch<T>(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &DispatchGuard<'_>,
    extra_guards: &[ProjectionGuard],
    change: impl FnOnce(&mut Registry) -> Result<T>,
) -> Result<T> {
    let core_revision = working_copy::check_session(service, session)?;
    let mut state = load(service)?;
    let previous = state.revision;
    let before = state.clone();
    let original_runs: BTreeSet<_> = state.runs.keys().copied().collect();
    fence(&mut state, session);
    let result = change(&mut state)?;
    let mut lifecycle_guards = BTreeMap::new();
    for guard in extra_guards {
        if lifecycle_guards
            .insert(guard.key.clone(), guard.expected_revision)
            .is_some_and(|previous| previous != guard.expected_revision)
        {
            return Err(invalid(
                "Project lifecycle changed before activity publication.",
            ));
        }
    }
    for project in changed_projects(&before, &state) {
        let guard = crate::project_lifecycle::active_project_fence(&service.store, project)?
            .projection_guard;
        if lifecycle_guards
            .insert(guard.key, guard.expected_revision)
            .is_some_and(|previous| previous != guard.expected_revision)
        {
            return Err(invalid(
                "Project lifecycle changed before activity publication.",
            ));
        }
    }
    let lifecycle_guards: Vec<_> = lifecycle_guards
        .into_iter()
        .map(|(key, expected_revision)| ProjectionGuard {
            key,
            expected_revision,
        })
        .collect();
    state.revision = previous
        .checked_add(1)
        .ok_or_else(|| invalid("Project registry revision exhausted."))?;
    let mut events: Vec<_> = state
        .pending_events
        .drain(..)
        .map(|e| {
            NewEvent::new(
                format!("project-activity:{}", e.project_id),
                "projectActivity",
                serde_json::to_value(e).expect("activity serializes"),
            )
        })
        .collect();
    // Only a native insertion produces original association evidence. Copying
    // an older registry into an inventoried revision never backfills provenance.
    for run in state
        .runs
        .values()
        .filter(|run| !original_runs.contains(&run.run_id))
    {
        events.push(association::event(run)?);
    }
    persist_activity(
        &service.store,
        gate,
        previous,
        core_revision,
        &state,
        &events,
        &lifecycle_guards,
    )?;
    Ok(result)
}

fn persist_activity(
    store: &Store,
    gate: &DispatchGuard<'_>,
    previous: u64,
    core_revision: u64,
    state: &Registry,
    events: &[NewEvent],
    extra_guards: &[ProjectionGuard],
) -> Result<()> {
    let registry = serde_json::to_value(state).map_err(persist)?;
    // Hash precisely the Value serialization written by the companion commit.
    let registry_sha256 = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&registry).map_err(persist)?)
    );
    let receipt = ActivityCommitReceipt {
        registry_revision: state.revision,
        registry_sha256,
        event_count: events.len(),
    };
    // A legacy registry can predate this head by many revisions. Never use the
    // receipt revision as the registry's public revision or authority guard.
    let receipt_revision = store
        .load_projection(RECEIPT_KEY)
        .map_err(persist)?
        .map_or(0, |head| head.revision);
    let inventory = activity_inventory(events)?;
    let command_id =
        association::registration_command(events)?.unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut guards = vec![ProjectionGuard {
        key: crate::execution::KEY.into(),
        expected_revision: core_revision,
    }];
    guards.extend_from_slice(extra_guards);
    store
        .commit_with_inventory_with_dispatch(
            gate,
            RECEIPT_KEY,
            receipt_revision,
            &command_id,
            &serde_json::to_value(receipt).map_err(persist)?,
            events,
            &[ProjectionUpdate {
                key: KEY.into(),
                expected_revision: previous,
                value: registry,
            }],
            &guards,
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
// The shared receipt and registry deliberately use the established protected
// application attribution. Listing at most 64 projects here would omit owners
// or impose a new functional cap on the existing 4096-run registry. Individual
// immutable events retain exact project attribution; aggregate attribution does
// not certify complete project-content/physical-resource lifecycle coverage.
fn activity_inventory(events: &[NewEvent]) -> Result<codeswitch_storage::CommitInventory> {
    use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryOwnership};
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let events = events
        .iter()
        .map(|event| {
            let project = if event.kind == association::EVENT_KIND {
                association::decode_event(event)?.project_id
            } else {
                let value: ProjectActivityEvent =
                    serde_json::from_value(event.payload.clone()).map_err(persist)?;
                if event.kind != "projectActivity"
                    || value.project_id.is_nil()
                    || event.project_id != format!("project-activity:{}", value.project_id)
                {
                    return Err(invalid("Invalid native activity event ownership."));
                }
                value.project_id
            };
            Ok(InventoryAttribution::project(project.to_string()))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(CommitInventory {
        primary: application.clone(),
        command: application.clone(),
        companions: BTreeMap::from([(KEY.into(), application)]),
        events,
    })
}
fn fence(state: &mut Registry, session: &CoreSession) {
    for run in state.runs.values_mut() {
        if (run.core_instance != session.instance() || run.core_generation != session.generation())
            && matches!(run.phase, RunPhase::Running | RunPhase::Queued)
        {
            // Unknown launched runs still occupy a slot; old queued work never replays.
            run.phase = if run.phase == RunPhase::Queued {
                RunPhase::Stopped
            } else {
                RunPhase::RecoveryRequired
            };
        }
    }
}
fn check_handle(session: &CoreSession, state: &Registry, handle: &ProjectRunHandle) -> Result<()> {
    let run = state
        .runs
        .get(&handle.run_id)
        .ok_or_else(|| invalid("Unknown native run."))?;
    if handle.core_instance != session.instance()
        || handle.core_generation != session.generation()
        || run.core_instance != session.instance()
        || run.core_generation != session.generation()
        || run.project_id != handle.project_id
    {
        return Err(invalid(
            "The original project run owner is no longer active.",
        ));
    }
    Ok(())
}
fn next_ready(state: &Registry) -> Option<Uuid> {
    if state
        .runs
        .values()
        .filter(|r| matches!(r.phase, RunPhase::Running | RunPhase::RecoveryRequired))
        .count()
        >= state.limit
    {
        return None;
    }
    let mut first = BTreeMap::<Uuid, &ProjectRun>::new();
    for run in state.runs.values().filter(|r| {
        r.phase == RunPhase::Queued
            && r.depends_on.iter().all(|id| {
                state
                    .runs
                    .get(id)
                    .is_some_and(|d| d.phase == RunPhase::Completed)
            })
    }) {
        if first
            .get(&run.project_id)
            .is_none_or(|r| r.created_order > run.created_order)
        {
            first.insert(run.project_id, run);
        }
    }
    let chosen = state
        .last_project
        .and_then(|last| first.iter().find(|(id, _)| **id > last))
        .or_else(|| first.iter().next());
    chosen.map(|(_, run)| run.run_id)
}
fn append(
    state: &mut Registry,
    project_id: Uuid,
    run_id: Option<Uuid>,
    mut update: ActivityUpdate,
) -> Result<u64> {
    update.text = text(&update.text, MAX_TEXT)?;
    if update.affected_paths.len() > 256
        || update.evidence_refs.len() > 64
        || update.evidence_refs.iter().any(|s| s.len() > 512)
    {
        return Err(invalid("Activity detail exceeds its limit."));
    }
    for path in &update.affected_paths {
        if path.is_empty() || path.len() > 4096 || PathCheck::unsafe_path(path) {
            return Err(invalid(
                "Activity paths must be relative to the run's working copy.",
            ));
        }
    }
    if let Some(run) = run_id.and_then(|id| state.runs.get_mut(&id)) {
        run.latest_progress = update.text.clone();
        if update.kind == ActivityKind::FilesChanged {
            let mut paths: BTreeSet<_> = run.affected_paths.iter().cloned().collect();
            paths.extend(update.affected_paths.clone());
            run.affected_paths = paths.into_iter().take(256).collect();
        }
    }
    let project = state.projects.entry(project_id).or_default();
    project.sequence = project
        .sequence
        .checked_add(1)
        .ok_or_else(|| invalid("Project sequence exhausted."))?;
    project.events.push(ProjectActivityEvent {
        id: Uuid::new_v4(),
        project_id,
        sequence: project.sequence,
        run_id,
        kind: update.kind,
        text: update.text,
        affected_paths: update.affected_paths,
        evidence_refs: update.evidence_refs,
        recorded_at: chrono::Utc::now().to_rfc3339(),
    });
    state
        .pending_events
        .push(project.events.last().unwrap().clone());
    if project.events.len() > WINDOW {
        let old = project.events.remove(0);
        project.checkpoint.through_sequence = old.sequence;
        project.checkpoint.archived_event_count += 1;
        if matches!(
            old.kind,
            ActivityKind::Decision
                | ActivityKind::Blocker
                | ActivityKind::CheckResult
                | ActivityKind::Result
        ) {
            if project.checkpoint.decisions_and_blockers.len() >= 4096 {
                return Err(invalid("Project checkpoint requires archival review before adding more retained decisions."));
            }
            project.checkpoint.decisions_and_blockers.push(old);
        }
    }
    Ok(project.sequence)
}
struct PathCheck;
impl PathCheck {
    fn unsafe_path(value: &str) -> bool {
        use std::path::{Component, Path};
        value.contains('\0')
            || Path::new(value)
                .components()
                .any(|p| !matches!(p, Component::Normal(_)))
    }
}
fn event_line(event: &ProjectActivityEvent) -> String {
    let shortened = event.text.len() > 96;
    format!(
        "#{} {:?} {}: {}{} [{} paths; {} evidence refs]\n",
        event.sequence,
        event.kind,
        event
            .run_id
            .map(|id| id.to_string()[..8].to_string())
            .unwrap_or_else(|| "user".into()),
        excerpt(&event.text, 96),
        if shortened {
            "… (read scoped evidence for full text)"
        } else {
            ""
        },
        event.affected_paths.len(),
        event.evidence_refs.len()
    )
}
fn excerpt(value: &str, max: usize) -> &str {
    let mut end = value.len().min(max);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
fn text(value: &str, limit: usize) -> Result<String> {
    if value.trim().is_empty() || value.len() > limit || value.contains('\0') {
        return Err(invalid("Activity text is empty or exceeds its limit."));
    }
    Ok(redact_text(value))
}
fn invalid(value: &str) -> Error {
    Error::Permission(value.into())
}
fn persist(value: impl std::fmt::Display) -> Error {
    Error::Persistence(value.to_string())
}

#[cfg(test)]
#[path = "project_activity_tests.rs"]
mod tests;
