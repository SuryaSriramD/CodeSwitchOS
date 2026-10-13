//! Local desktop user broker for production plan records. No provider calls or execution grants.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    plans::{
        AssignmentProposal, PlanActor, PlanCommand, PlanOperation, PlanRegistry, TeamPlanSnapshot,
    },
    service::{CoordinatorService, PROJECTION_KEY},
    Error, Result,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{redact_text, CommitInventory, NewEvent, ProjectionGuard};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[path = "conversations.rs"]
pub mod conversations;

fn selection_key(project_id: Uuid) -> String {
    format!("desktop.plan-selection.v1.{project_id}")
}

/// Renderer inputs contain intent and optimistic concurrency checks, never an actor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProductionTeamRequest {
    pub command_id: String,
    pub expected_project_id: Uuid,
    pub expected_selection_revision: u64,
    pub objective: String,
    pub supervisor_provider: ProviderKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductionSelectionRequest {
    pub expected_project_id: Uuid,
    pub expected_selection_revision: u64,
    pub expected_team_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserAuthoredWorker {
    pub provider: ProviderKind,
    pub title: String,
    pub scope: Vec<String>,
    pub deliverables: Vec<String>,
    pub acceptance_checks: Vec<String>,
    /// Zero-based worker indexes. The broker resolves these to persisted assignment IDs.
    pub depends_on: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveProductionDraftRequest {
    pub command_id: String,
    pub selection: ProductionSelectionRequest,
    pub expected_revision: u64,
    pub expected_draft_revision: u64,
    pub workers: Vec<UserAuthoredWorker>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApproveProductionPlanRequest {
    pub command_id: String,
    pub selection: ProductionSelectionRequest,
    pub expected_revision: u64,
    pub draft_revision: u64,
    pub content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductionSelection {
    pub revision: u64,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub supervisor_id: Uuid,
    pub supervisor_provider: ProviderKind,
    pub objective: String,
    pub redacted: bool,
    slots: [WorkerIdentity; 2],
    registration_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkerIdentity {
    assignment_id: Uuid,
    worker_id: Uuid,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionPlanView {
    pub project_id: Option<Uuid>,
    pub selection: Option<ProductionSelection>,
    pub team: Option<TeamPlanSnapshot>,
    pub execution_eligible: bool,
    pub execution_detail: String,
}

impl CoordinatorService {
    /// Reading saved selection never launches, resumes, approves, or finishes a pending write.
    pub fn production_plan_snapshot(&self) -> Result<ProductionPlanView> {
        let project = self.snapshot()?.project;
        let project_id = project
            .map(|p| Uuid::parse_str(&p.id))
            .transpose()
            .map_err(persistence)?;
        let selection = project_id
            .map(|id| self.load_plan_selection(id))
            .transpose()?
            .flatten();
        let team = selection
            .as_ref()
            .map(|s| PlanRegistry::new(&self.store).snapshot(s.team_id))
            .transpose()?
            .flatten();
        if let (Some(selection), Some(team)) = (&selection, &team) {
            if team.project_id != selection.project_id
                || team.conversation_id != selection.conversation_id
            {
                return Err(Error::Persistence(
                    "Selected plan project or conversation does not match its durable selection"
                        .into(),
                ));
            }
        }
        Ok(ProductionPlanView {
            project_id, selection, team,
            execution_eligible: false,
            execution_detail: "Execution unavailable. Approval saves assignment consent only. Native runner dispatch, workspace and account qualification, and per-turn admission are separate requirements.".into(),
        })
    }

    pub fn create_production_team(
        &self,
        session: &CoreSession,
        request: &CreateProductionTeamRequest,
    ) -> Result<ProductionPlanView> {
        let selection = self.reserve_production_team(session, request)?;
        self.finish_production_team(
            session,
            &ProductionSelectionRequest {
                expected_project_id: selection.project_id,
                expected_selection_revision: selection.revision,
                expected_team_id: selection.team_id,
            },
        )
    }

    fn reserve_production_team(
        &self,
        session: &CoreSession,
        request: &CreateProductionTeamRequest,
    ) -> Result<ProductionSelection> {
        validate_command_id(&request.command_id)?;
        if request.objective.trim().is_empty()
            || request.objective.len() > 16 * 1024
            || request
                .objective
                .chars()
                .any(|c| c == '\0' || (c.is_control() && c != '\n' && c != '\t'))
        {
            return Err(Error::InvalidInput(
                "Provide an objective of 1–16384 bytes without unsupported control characters"
                    .into(),
            ));
        }
        let project_guard = self.current_project_guard(request.expected_project_id)?;
        let execution_guard = self.plan_core_guard(session)?;
        let key = selection_key(request.expected_project_id);
        let fingerprint = digest(request)?;
        let selection = if let Some(selection) =
            self.load_plan_selection(request.expected_project_id)?
        {
            // One selected production team per registered project in this slice. A retry
            // resolves the original reserved IDs; it cannot silently create another team.
            if selection.registration_digest != fingerprint {
                return Err(Error::InvalidState(
                    "This project already has a selected production team. Refresh its saved plan."
                        .into(),
                ));
            }
            selection
        } else {
            if request.expected_selection_revision != 0 {
                return Err(Error::StaleRevision {
                    expected: request.expected_selection_revision,
                    actual: 0,
                });
            }
            let selection = ProductionSelection {
                revision: 1,
                project_id: request.expected_project_id,
                conversation_id: Uuid::new_v4(),
                team_id: Uuid::new_v4(),
                supervisor_id: Uuid::new_v4(),
                supervisor_provider: request.supervisor_provider,
                objective: redact_text(&request.objective),
                redacted: redact_text(&request.objective) != request.objective,
                slots: std::array::from_fn(|_| WorkerIdentity {
                    assignment_id: Uuid::new_v4(),
                    worker_id: Uuid::new_v4(),
                }),
                registration_digest: fingerprint.clone(),
            };
            let value = serde_json::to_value(&selection).map_err(persistence)?;
            let outcome = self.store.commit_with_inventory(&key, 0, &request.command_id, &value,
                &[NewEvent::new(request.expected_project_id.to_string(), "productionPlanSelectionReserved", serde_json::json!({ "teamId": selection.team_id, "conversationId": selection.conversation_id, "actor": "user" }))],
                &[], &[project_guard, execution_guard], &CommitInventory::project(&request.expected_project_id.to_string(), 1));
            // A competing identical create may reserve different candidate UUIDs. Read
            // the committed selection instead of returning any uncommitted candidate.
            match outcome {
                Ok(_) => self
                    .load_plan_selection(request.expected_project_id)?
                    .ok_or_else(|| {
                        Error::Persistence("Committed plan selection is missing".into())
                    })?,
                Err(error) => match self.load_plan_selection(request.expected_project_id)? {
                    Some(saved) if saved.registration_digest == fingerprint => saved,
                    _ => return Err(persistence(error)),
                },
            }
        };
        Ok(selection)
    }

    /// Explicit recovery of a reserved selection after a crash between the two commits.
    /// Registration has no provider effects; new core generations use a fresh receipt key.
    pub fn finish_production_team(
        &self,
        session: &CoreSession,
        request: &ProductionSelectionRequest,
    ) -> Result<ProductionPlanView> {
        let (selection, guards) = self.selected_plan(request)?;
        self.plan_core_guard(session)?;
        let registry = PlanRegistry::new(&self.store);
        if registry.snapshot(selection.team_id)?.is_none() {
            registry.execute_with_guards(
                session,
                &PlanCommand {
                    command_id: format!(
                        "desktop-register.{}.{}",
                        selection.team_id,
                        session.generation()
                    ),
                    expected_revision: 0,
                    team_id: selection.team_id,
                    actor: PlanActor::User,
                    operation: PlanOperation::Register {
                        project_id: selection.project_id,
                        conversation_id: selection.conversation_id,
                        supervisor_id: selection.supervisor_id,
                        supervisor_provider: selection.supervisor_provider,
                        objective: selection.objective,
                    },
                },
                &guards,
            )?;
        }
        self.production_plan_snapshot()
    }

    pub fn save_production_draft(
        &self,
        session: &CoreSession,
        request: &SaveProductionDraftRequest,
    ) -> Result<ProductionPlanView> {
        let (selection, guards) = self.selected_plan(&request.selection)?;
        if !(1..=2).contains(&request.workers.len()) {
            return Err(Error::InvalidInput(
                "A production draft requires one or two workers".into(),
            ));
        }
        let assignments = request
            .workers
            .iter()
            .enumerate()
            .map(|(index, worker)| {
                let depends_on = worker
                    .depends_on
                    .iter()
                    .map(|dependency| {
                        if *dependency >= request.workers.len() {
                            Err(Error::InvalidInput(
                                "Worker dependency must refer to a worker in this draft".into(),
                            ))
                        } else {
                            Ok(selection.slots[*dependency].assignment_id)
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(AssignmentProposal {
                    id: selection.slots[index].assignment_id,
                    worker_id: selection.slots[index].worker_id,
                    provider: worker.provider,
                    title: worker.title.clone(),
                    scope: worker.scope.clone(),
                    deliverables: worker.deliverables.clone(),
                    acceptance_checks: worker.acceptance_checks.clone(),
                    depends_on,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        PlanRegistry::new(&self.store).execute_with_guards(
            session,
            &PlanCommand {
                command_id: request.command_id.clone(),
                expected_revision: request.expected_revision,
                team_id: selection.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Propose {
                    expected_draft_revision: request.expected_draft_revision,
                    assignments,
                },
            },
            &guards,
        )?;
        self.production_plan_snapshot()
    }

    /// Only the original native result broker supplies this nonrestorable token.
    /// Provider slot indexes never choose actor/assignment identities or approval.
    pub(crate) fn apply_supervisor_draft(
        &self,
        session: &CoreSession,
        record: &crate::supervisor_request::Record,
        result: &crate::supervisor_result::CompletedSupervisorResult,
        workers: &[UserAuthoredWorker],
    ) -> Result<()> {
        let (selection, mut guards) = self.selected_plan_bounded(&record.command.selection)?;
        let execution = ExecutionAuthority::new(&self.store).snapshot()?;
        let run = execution
            .supervisor_runs
            .get(&record.view.run_id)
            .ok_or_else(|| {
                Error::Permission("Original supervisor result run is unavailable".into())
            })?;
        if execution.core_instance != Some(session.instance())
            || execution.core_generation != session.generation()
            || run.state != crate::execution::SupervisorRunState::Active
            || run.bindings != record.bindings
        {
            return Err(Error::Permission(
                "Original supervisor result authority changed".into(),
            ));
        }
        guards.push(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: execution.revision,
        });
        if workers.len() != selection.slots.len() || result.request_id != record.view.request_id {
            return Err(Error::Permission("Supervisor output slots changed".into()));
        }
        let crate::supervisor_request::SupervisorPurpose::Planning {
            expected_draft_revision,
            ..
        } = record.command.purpose
        else {
            return Err(Error::Permission("A planning result is required".into()));
        };
        let assignments = workers
            .iter()
            .enumerate()
            .map(|(index, worker)| {
                let depends_on = worker
                    .depends_on
                    .iter()
                    .map(|index| {
                        selection
                            .slots
                            .get(*index)
                            .map(|slot| slot.assignment_id)
                            .ok_or_else(|| {
                                Error::InvalidInput("Invalid proposal dependency slot".into())
                            })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(AssignmentProposal {
                    id: selection.slots[index].assignment_id,
                    worker_id: selection.slots[index].worker_id,
                    provider: worker.provider,
                    title: worker.title.clone(),
                    scope: worker.scope.clone(),
                    deliverables: worker.deliverables.clone(),
                    acceptance_checks: worker.acceptance_checks.clone(),
                    depends_on,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        PlanRegistry::new(&self.store).execute_with_guards(
            session,
            &PlanCommand {
                command_id: crate::supervisor_request::child(record.view.request_id, "proposal"),
                expected_revision: record.command.expected_team_revision,
                team_id: selection.team_id,
                actor: PlanActor::Supervisor {
                    supervisor_id: record.bindings.supervisor_id,
                    generation: record.bindings.supervisor_generation,
                },
                operation: PlanOperation::Propose {
                    expected_draft_revision,
                    assignments,
                },
            },
            &guards,
        )?;
        Ok(())
    }

    pub fn approve_production_plan(
        &self,
        session: &CoreSession,
        request: &ApproveProductionPlanRequest,
    ) -> Result<ProductionPlanView> {
        let (selection, guards) = self.selected_plan(&request.selection)?;
        PlanRegistry::new(&self.store).execute_with_guards(
            session,
            &PlanCommand {
                command_id: request.command_id.clone(),
                expected_revision: request.expected_revision,
                team_id: selection.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Approve {
                    draft_revision: request.draft_revision,
                    content_hash: request.content_hash.clone(),
                },
            },
            &guards,
        )?;
        self.production_plan_snapshot()
    }

    pub(crate) fn load_plan_selection(
        &self,
        project_id: Uuid,
    ) -> Result<Option<ProductionSelection>> {
        let record = self
            .store
            .load_projection(&selection_key(project_id))
            .map_err(persistence)?;
        #[cfg(test)]
        let record = conversations::selection_view(record);
        let Some(record) = record else {
            conversations::validate_absent_selection(self, project_id)?;
            return Ok(None);
        };
        let selection: ProductionSelection =
            serde_json::from_value(record.value).map_err(persistence)?;
        validate_selection_shape(&selection, project_id, record.revision)?;
        conversations::validate_catalog_binding(self, project_id, &selection)?;
        Ok(Some(selection))
    }

    fn current_project_guard(&self, expected: Uuid) -> Result<ProjectionGuard> {
        let snapshot = self.snapshot()?;
        if snapshot.project.as_ref().map(|p| p.id.as_str()) != Some(expected.to_string().as_str()) {
            return Err(Error::Permission(
                "The registered current project changed. Refresh plan review.".into(),
            ));
        }
        Ok(ProjectionGuard {
            key: PROJECTION_KEY.into(),
            expected_revision: snapshot.revision,
        })
    }

    pub(crate) fn selected_plan(
        &self,
        request: &ProductionSelectionRequest,
    ) -> Result<(ProductionSelection, Vec<ProjectionGuard>)> {
        let project_guard = self.current_project_guard(request.expected_project_id)?;
        self.selected_plan_with_guard(request, project_guard)
    }

    /// Authority-only read for short dispatch gates. UI event hydration cannot
    /// affect project selection and must not grow this path with event history.
    pub(crate) fn selected_plan_bounded(
        &self,
        request: &ProductionSelectionRequest,
    ) -> Result<(ProductionSelection, Vec<ProjectionGuard>)> {
        let saved = self
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(persistence)?
            .ok_or_else(|| Error::Permission("No current project is registered".into()))?;
        let snapshot: crate::AppSnapshot =
            serde_json::from_value(saved.value["snapshot"].clone()).map_err(persistence)?;
        if snapshot.revision != saved.revision
            || snapshot.project.as_ref().map(|p| p.id.as_str())
                != Some(request.expected_project_id.to_string().as_str())
        {
            return Err(Error::Permission(
                "Current project authority changed".into(),
            ));
        }
        self.selected_plan_with_guard(
            request,
            ProjectionGuard {
                key: PROJECTION_KEY.into(),
                expected_revision: saved.revision,
            },
        )
    }

    fn selected_plan_with_guard(
        &self,
        request: &ProductionSelectionRequest,
        project_guard: ProjectionGuard,
    ) -> Result<(ProductionSelection, Vec<ProjectionGuard>)> {
        let selection = self
            .load_plan_selection(request.expected_project_id)?
            .ok_or_else(|| Error::InvalidState("Create a production team first".into()))?;
        if selection.revision != request.expected_selection_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_selection_revision,
                actual: selection.revision,
            });
        }
        if selection.team_id != request.expected_team_id {
            return Err(Error::Permission(
                "The selected team changed. Refresh plan review.".into(),
            ));
        }
        let selection_guard = ProjectionGuard {
            key: selection_key(selection.project_id),
            expected_revision: selection.revision,
        };
        Ok((selection, vec![project_guard, selection_guard]))
    }

    fn plan_core_guard(&self, session: &CoreSession) -> Result<ProjectionGuard> {
        let snapshot = ExecutionAuthority::new(&self.store).snapshot()?;
        if snapshot.core_instance != Some(session.instance())
            || snapshot.core_generation != session.generation()
        {
            return Err(Error::Permission(
                "Desktop core session is stale; reopen the application".into(),
            ));
        }
        Ok(ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: snapshot.revision,
        })
    }
}

fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn validate_command_id(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
    {
        return Err(Error::InvalidInput("Invalid plan command identity".into()));
    }
    Ok(())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

fn validate_selection_shape(
    selection: &ProductionSelection,
    project_id: Uuid,
    revision: u64,
) -> Result<()> {
    let mut ids = vec![
        selection.project_id,
        selection.team_id,
        selection.conversation_id,
        selection.supervisor_id,
    ];
    for slot in &selection.slots {
        ids.extend([slot.assignment_id, slot.worker_id]);
    }
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    if revision != selection.revision
        || selection.revision == 0
        || selection.project_id != project_id
        || ids.iter().any(Uuid::is_nil)
        || unique.len() != ids.len()
        || selection.objective.trim().is_empty()
        || selection.objective.len() > 16 * 1024
        || redact_text(&selection.objective) != selection.objective
        || selection.registration_digest.len() != 64
        || !selection
            .registration_digest
            .bytes()
            .all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::Persistence(
            "Production plan selection is inconsistent".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        plans::{RecordedPlanActor, TeamPlanStatus},
        Actor, Command, Operation, Provider,
    };
    use codeswitch_storage::Store;
    use std::sync::{Arc, Barrier};

    const KEY: [u8; 32] = [43; 32];
    struct Fixture {
        directory: tempfile::TempDir,
        service: CoordinatorService,
        session: CoreSession,
        project: Uuid,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let service = CoordinatorService::new(
                Store::open(directory.path().join("desktop.db"), &KEY).unwrap(),
            );
            let session = service.begin_execution_lifecycle().unwrap();
            let snapshot = service
                .execute(Command {
                    command_id: "project".into(),
                    expected_revision: 0,
                    actor: Actor::User,
                    operation: Operation::CreateProject {
                        name: "Fixture".into(),
                        root_path: directory.path().display().to_string(),
                    },
                })
                .unwrap();
            let project = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
            Self {
                directory,
                service,
                session,
                project,
            }
        }
        fn create_request(&self) -> CreateProductionTeamRequest {
            CreateProductionTeamRequest {
                command_id: "create-production".into(),
                expected_project_id: self.project,
                expected_selection_revision: 0,
                objective: "Build login".into(),
                supervisor_provider: ProviderKind::Codex,
            }
        }
        fn create(&self) -> ProductionPlanView {
            self.service
                .create_production_team(&self.session, &self.create_request())
                .unwrap()
        }
        fn draft(
            &self,
            view: &ProductionPlanView,
            workers: Vec<UserAuthoredWorker>,
        ) -> SaveProductionDraftRequest {
            SaveProductionDraftRequest {
                command_id: Uuid::new_v4().to_string(),
                selection: selected(view),
                expected_revision: view.team.as_ref().unwrap().revision,
                expected_draft_revision: view.team.as_ref().unwrap().draft_revision,
                workers,
            }
        }
    }
    fn selected(view: &ProductionPlanView) -> ProductionSelectionRequest {
        let selection = view.selection.as_ref().unwrap();
        ProductionSelectionRequest {
            expected_project_id: selection.project_id,
            expected_selection_revision: selection.revision,
            expected_team_id: selection.team_id,
        }
    }
    fn worker(provider: ProviderKind) -> UserAuthoredWorker {
        UserAuthoredWorker {
            provider,
            title: "Login API".into(),
            scope: vec!["src/login".into()],
            deliverables: vec!["Endpoint".into()],
            acceptance_checks: vec!["Authentication tests pass".into()],
            depends_on: vec![],
        }
    }
    fn approval(view: &ProductionPlanView) -> ApproveProductionPlanRequest {
        let team = view.team.as_ref().unwrap();
        let draft = team.draft.as_ref().unwrap();
        ApproveProductionPlanRequest {
            command_id: Uuid::new_v4().to_string(),
            selection: selected(view),
            expected_revision: team.revision,
            draft_revision: draft.revision,
            content_hash: draft.content_hash.clone(),
        }
    }

    #[test]
    fn production_plan_desktop_end_to_end_retains_ids_exact_approval_and_demo_evidence() {
        let f = Fixture::new();
        let created = f.create();
        let primary = selection_key(f.project);
        let original = f
            .service
            .store
            .authenticated_command_projection(&primary, &f.create_request().command_id)
            .unwrap()
            .unwrap();
        let owner = codeswitch_storage::InventoryOwnership::project(f.project.to_string());
        assert_eq!(original.ownership, owner);
        let events = f
            .service
            .store
            .load_command_evidence(&primary, &f.create_request().command_id)
            .unwrap()
            .unwrap()
            .events;
        assert_eq!(events.len(), 1);
        assert_eq!(
            f.service.store.event_ownership(events[0].sequence).unwrap(),
            Some(owner)
        );
        let retry = f.create();
        assert_eq!(
            retry.selection.as_ref().unwrap().team_id,
            created.selection.as_ref().unwrap().team_id
        );
        let empty = created.team.as_ref().unwrap();
        assert_eq!(empty.status, TeamPlanStatus::Empty);
        assert_eq!(empty.supervisor_provider, ProviderKind::Codex);
        assert!(!created.execution_eligible);
        assert_ne!(empty.conversation_id, empty.team_id);
        let mut second = worker(ProviderKind::Claude);
        second.depends_on = vec![0];
        let request = f.draft(&created, vec![worker(ProviderKind::Codex), second]);
        let draft = f
            .service
            .save_production_draft(&f.session, &request)
            .unwrap();
        let assignments = &draft
            .team
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .assignments;
        assert_eq!(assignments.len(), 2);
        let slots = &created.selection.as_ref().unwrap().slots;
        let dependent = assignments
            .iter()
            .find(|assignment| assignment.id == slots[1].assignment_id)
            .unwrap();
        assert_eq!(dependent.depends_on, vec![slots[0].assignment_id]);
        assert_eq!(
            draft.team.as_ref().unwrap().last_change.actor,
            RecordedPlanActor::User
        );
        let approval = approval(&draft);
        let approved = f
            .service
            .approve_production_plan(&f.session, &approval)
            .unwrap();
        assert_eq!(
            approved
                .team
                .as_ref()
                .unwrap()
                .approved
                .as_ref()
                .unwrap()
                .assignments,
            *assignments
        );
        assert!(!approved.execution_eligible);
        let events = f
            .service
            .store
            .replay(&f.project.to_string(), 0, 100)
            .unwrap();
        f.service
            .approve_production_plan(&f.session, &approval)
            .unwrap();
        f.service
            .save_production_draft(&f.session, &request)
            .unwrap();
        assert_eq!(
            f.service
                .store
                .replay(&f.project.to_string(), 0, 100)
                .unwrap()
                .len(),
            events.len()
        );
        // An old draft receipt returns the current approved view; it cannot regress the UI.
        assert_eq!(
            f.service
                .production_plan_snapshot()
                .unwrap()
                .team
                .unwrap()
                .status,
            TeamPlanStatus::Approved
        );
        assert_eq!(f.service.snapshot().unwrap().events.len(), 1);
        assert_eq!(f.service.search("login").unwrap().len(), 0);
        let demo = crate::simulation_commands::tests::execute_fixture(
            &f.service,
            &f.session,
            Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 1,
                actor: Actor::User,
                operation: Operation::ProposeDemoPlan {
                    objective: "Demo search".into(),
                    supervisor_provider: Provider::Claude,
                    worker_providers: [Provider::Codex, Provider::Claude],
                },
            },
        )
        .unwrap();
        assert!(demo.team.is_some());
        assert_ne!(
            demo.team.unwrap().id,
            approved.team.as_ref().unwrap().team_id.to_string()
        );
        assert_eq!(
            f.service
                .production_plan_snapshot()
                .unwrap()
                .team
                .unwrap()
                .status,
            TeamPlanStatus::Approved
        );
    }

    #[test]
    fn production_plan_desktop_reopens_same_approved_team_and_fences_old_core() {
        let f = Fixture::new();
        let created = f.create();
        let draft = f
            .service
            .save_production_draft(
                &f.session,
                &f.draft(&created, vec![worker(ProviderKind::Claude)]),
            )
            .unwrap();
        let approved = f
            .service
            .approve_production_plan(&f.session, &approval(&draft))
            .unwrap();
        let reopened = CoordinatorService::new(
            Store::open(f.directory.path().join("desktop.db"), &KEY).unwrap(),
        );
        let session = reopened.begin_execution_lifecycle().unwrap();
        let current = reopened.production_plan_snapshot().unwrap();
        assert_eq!(
            serde_json::to_value(&approved).unwrap(),
            serde_json::to_value(&current).unwrap()
        );
        assert!(reopened
            .save_production_draft(
                &f.session,
                &f.draft(&current, vec![worker(ProviderKind::Codex)])
            )
            .is_err());
        let revised = reopened
            .save_production_draft(
                &session,
                &f.draft(&current, vec![worker(ProviderKind::Codex)]),
            )
            .unwrap();
        let old_assignment = &approved.team.unwrap().approved.unwrap().assignments[0];
        let assignment = &revised
            .team
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .assignments[0];
        assert_eq!(old_assignment.id, assignment.id);
        assert_eq!(old_assignment.worker_id, assignment.worker_id);
        assert_eq!(assignment.generation, old_assignment.generation + 1);
        assert!(revised.team.unwrap().approved.is_none());
    }

    #[test]
    fn production_plan_desktop_reversed_uuid_order_preserves_slot_identity_through_revision() {
        let f = Fixture::new();
        let request = f.create_request();
        // Deterministic fixture: user slot zero sorts after user slot one in
        // the canonical plan. Persist these real IDs before registration.
        let selection = ProductionSelection {
            revision: 1,
            project_id: f.project,
            conversation_id: Uuid::new_v4(),
            team_id: Uuid::new_v4(),
            supervisor_id: Uuid::new_v4(),
            supervisor_provider: request.supervisor_provider,
            objective: request.objective.clone(),
            redacted: false,
            slots: [
                WorkerIdentity {
                    assignment_id: Uuid::parse_str("f0000000-0000-4000-8000-000000000001").unwrap(),
                    worker_id: Uuid::new_v4(),
                },
                WorkerIdentity {
                    assignment_id: Uuid::parse_str("10000000-0000-4000-8000-000000000001").unwrap(),
                    worker_id: Uuid::new_v4(),
                },
            ],
            registration_digest: digest(&request).unwrap(),
        };
        f.service
            .store
            .commit(
                &selection_key(f.project),
                0,
                "reversed-slot-fixture",
                &serde_json::to_value(&selection).unwrap(),
                &[],
            )
            .unwrap();
        let created = f.create();
        let mut first = worker(ProviderKind::Codex);
        first.title = "API".into();
        let mut second = worker(ProviderKind::Claude);
        second.title = "Form".into();
        second.depends_on = vec![0];
        let draft = f
            .service
            .save_production_draft(
                &f.session,
                &f.draft(&created, vec![first.clone(), second.clone()]),
            )
            .unwrap();
        assert_eq!(
            draft
                .team
                .as_ref()
                .unwrap()
                .draft
                .as_ref()
                .unwrap()
                .assignments[0]
                .id,
            selection.slots[1].assignment_id
        );
        let approved = f
            .service
            .approve_production_plan(&f.session, &approval(&draft))
            .unwrap();
        second.title = "Improved form".into();
        let revised = f
            .service
            .save_production_draft(&f.session, &f.draft(&approved, vec![first, second]))
            .unwrap();
        let assignments = &revised
            .team
            .as_ref()
            .unwrap()
            .draft
            .as_ref()
            .unwrap()
            .assignments;
        let first = assignments
            .iter()
            .find(|assignment| assignment.id == selection.slots[0].assignment_id)
            .unwrap();
        let second = assignments
            .iter()
            .find(|assignment| assignment.id == selection.slots[1].assignment_id)
            .unwrap();
        assert_eq!(first.worker_id, selection.slots[0].worker_id);
        assert_eq!(first.provider, ProviderKind::Codex);
        assert_eq!(first.title, "API");
        assert_eq!(first.generation, 1);
        assert!(first.depends_on.is_empty());
        assert_eq!(second.worker_id, selection.slots[1].worker_id);
        assert_eq!(second.provider, ProviderKind::Claude);
        assert_eq!(second.title, "Improved form");
        assert_eq!(second.generation, 2);
        assert_eq!(second.depends_on, vec![first.id]);
        assert!(revised.team.as_ref().unwrap().approved.is_none());
        let accepted = f
            .service
            .approve_production_plan(&f.session, &approval(&revised))
            .unwrap();
        assert_eq!(
            &accepted.team.unwrap().approved.unwrap().assignments,
            assignments
        );
    }

    #[test]
    fn production_plan_desktop_many_domain_events_do_not_hide_simulation_search_results() {
        let f = Fixture::new();
        let original = f.service.snapshot().unwrap().events[0].clone();
        let events = (0..101)
            .map(|_| {
                NewEvent::new(
                    f.project.to_string(),
                    "teamPlanChanged",
                    serde_json::json!({"project":"project"}),
                )
            })
            .collect::<Vec<_>>();
        f.service
            .store
            .commit(
                "search-mixed-domain-fixture",
                0,
                "domain-events",
                &serde_json::json!({}),
                &events,
            )
            .unwrap();
        let results = f.service.search("project").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, original.id);
        assert_eq!(f.service.snapshot().unwrap().events.len(), 1);
    }

    #[test]
    fn production_plan_desktop_interrupted_registration_is_read_only_until_explicit_finish() {
        let f = Fixture::new();
        let selection = f
            .service
            .reserve_production_team(&f.session, &f.create_request())
            .unwrap();
        assert!(f.service.production_plan_snapshot().unwrap().team.is_none());
        let reopened = CoordinatorService::new(
            Store::open(f.directory.path().join("desktop.db"), &KEY).unwrap(),
        );
        let session = reopened.begin_execution_lifecycle().unwrap();
        let pending = reopened.production_plan_snapshot().unwrap();
        assert!(pending.team.is_none());
        assert_eq!(
            pending.selection.as_ref().unwrap().team_id,
            selection.team_id
        );
        let finished = reopened
            .finish_production_team(&session, &selected(&pending))
            .unwrap();
        let again = reopened
            .finish_production_team(&session, &selected(&pending))
            .unwrap();
        assert_eq!(finished.team, again.team);
        assert_eq!(
            finished.team.as_ref().unwrap().conversation_id,
            selection.conversation_id
        );
        assert_eq!(finished.team.as_ref().unwrap().team_id, selection.team_id);
        assert!(finished.team.unwrap().approved.is_none());
    }

    #[test]
    fn production_plan_desktop_rejects_stale_hash_revision_project_and_reused_command() {
        let f = Fixture::new();
        let created = f.create();
        let request = f.draft(&created, vec![worker(ProviderKind::Claude)]);
        let first = f
            .service
            .save_production_draft(&f.session, &request)
            .unwrap();
        let mut wrong = approval(&first);
        wrong.content_hash = "0".repeat(64);
        assert!(f
            .service
            .approve_production_plan(&f.session, &wrong)
            .is_err());
        let second = f
            .service
            .save_production_draft(
                &f.session,
                &f.draft(&first, vec![worker(ProviderKind::Codex)]),
            )
            .unwrap();
        assert!(f
            .service
            .approve_production_plan(&f.session, &approval(&first))
            .is_err());
        let mut changed = request.clone();
        changed.workers[0].title = "Different input".into();
        assert!(f
            .service
            .save_production_draft(&f.session, &changed)
            .is_err());
        let mut foreign = approval(&second);
        foreign.selection.expected_project_id = Uuid::new_v4();
        assert!(f
            .service
            .approve_production_plan(&f.session, &foreign)
            .is_err());
        foreign = approval(&second);
        foreign.selection.expected_team_id = Uuid::new_v4();
        assert!(f
            .service
            .approve_production_plan(&f.session, &foreign)
            .is_err());
        foreign = approval(&second);
        foreign.selection.expected_selection_revision = 0;
        assert!(f
            .service
            .approve_production_plan(&f.session, &foreign)
            .is_err());
        assert_eq!(
            f.service
                .production_plan_snapshot()
                .unwrap()
                .team
                .unwrap()
                .revision,
            second.team.unwrap().revision
        );
    }

    #[test]
    fn production_plan_desktop_rejects_cycles_worker_count_and_invalid_objective_before_reserving()
    {
        let f = Fixture::new();
        let mut create = f.create_request();
        create.objective = "bad\0objective".into();
        assert!(f
            .service
            .create_production_team(&f.session, &create)
            .is_err());
        assert!(f
            .service
            .production_plan_snapshot()
            .unwrap()
            .selection
            .is_none());
        let created = f.create();
        let mut a = worker(ProviderKind::Claude);
        a.depends_on = vec![1];
        let mut b = worker(ProviderKind::Codex);
        b.depends_on = vec![0];
        for workers in [
            vec![],
            vec![a.clone(), b.clone()],
            vec![a.clone()],
            vec![a, b, worker(ProviderKind::Codex)],
        ] {
            assert!(f
                .service
                .save_production_draft(&f.session, &f.draft(&created, workers))
                .is_err());
        }
        assert_eq!(
            f.service
                .production_plan_snapshot()
                .unwrap()
                .team
                .unwrap()
                .status,
            TeamPlanStatus::Empty
        );
    }

    #[test]
    fn production_plan_desktop_never_deserializes_actor_or_worker_identity_from_ipc() {
        let f = Fixture::new();
        let mut value = serde_json::to_value(f.create_request()).unwrap();
        value["actor"] = serde_json::json!({"type":"supervisor"});
        assert!(serde_json::from_value::<CreateProductionTeamRequest>(value).is_err());
        let mut worker_value = serde_json::to_value(worker(ProviderKind::Codex)).unwrap();
        worker_value["workerId"] = serde_json::json!(Uuid::new_v4());
        assert!(serde_json::from_value::<UserAuthoredWorker>(worker_value).is_err());
        let created = f.create();
        let mut input =
            serde_json::to_value(f.draft(&created, vec![worker(ProviderKind::Claude)])).unwrap();
        input["selection"]["actor"] = serde_json::json!("user");
        assert!(serde_json::from_value::<SaveProductionDraftRequest>(input).is_err());
    }

    #[test]
    fn production_plan_desktop_redacts_known_secrets_before_selection_and_plan_persistence() {
        let f = Fixture::new();
        let mut request = f.create_request();
        request.objective = "Build login with sk-abcdefghijklmnopqrstuvwxyz1234567890".into();
        let created = f
            .service
            .create_production_team(&f.session, &request)
            .unwrap();
        assert!(created.selection.as_ref().unwrap().redacted);
        assert!(!serde_json::to_string(&created)
            .unwrap()
            .contains("sk-abcdefghijklmnopqrstuvwxyz"));
        let mut proposal = worker(ProviderKind::Claude);
        proposal.title = "Use sk-abcdefghijklmnopqrstuvwxyz1234567890".into();
        let draft = f
            .service
            .save_production_draft(&f.session, &f.draft(&created, vec![proposal]))
            .unwrap();
        assert!(
            draft
                .team
                .as_ref()
                .unwrap()
                .draft
                .as_ref()
                .unwrap()
                .proposed_by
                .redacted
        );
        let stored = f
            .service
            .store
            .load_projection(&selection_key(f.project))
            .unwrap()
            .unwrap();
        assert!(!stored
            .value
            .to_string()
            .contains("sk-abcdefghijklmnopqrstuvwxyz"));
    }

    #[test]
    fn production_plan_desktop_concurrent_duplicate_creation_converges_on_one_durable_team() {
        let f = Fixture::new();
        let request = Arc::new(f.create_request());
        let barrier = Arc::new(Barrier::new(2));
        let session = f.session.clone();
        let other = CoordinatorService::new(
            Store::open(f.directory.path().join("desktop.db"), &KEY).unwrap(),
        );
        let thread_request = request.clone();
        let thread_barrier = barrier.clone();
        let handle = std::thread::spawn(move || {
            thread_barrier.wait();
            other.create_production_team(&session, &thread_request)
        });
        barrier.wait();
        let first = f
            .service
            .create_production_team(&f.session, &request)
            .unwrap();
        let second = handle.join().unwrap().unwrap();
        assert_eq!(first.team, second.team);
        assert_eq!(
            first.selection.unwrap().team_id,
            second.selection.unwrap().team_id
        );
        let events = f
            .service
            .store
            .replay(&f.project.to_string(), 0, 100)
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "teamPlanChanged")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "productionPlanSelectionReserved")
                .count(),
            1
        );
    }
}
