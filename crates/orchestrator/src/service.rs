use crate::{coordinator, AppSnapshot, Command, Error, EvidenceEvent, Operation, Result};
use codeswitch_storage::{redact_text, NewEvent, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const PROJECTION_KEY: &str = "desktop.active-project.v1";

#[path = "projects.rs"]
pub mod projects;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredState {
    snapshot: AppSnapshot,
    last_command_digest: String,
    event_watermark: u64,
}

pub struct CoordinatorService {
    pub(crate) store: Store,
    pub(crate) checkpoint_evidence_codec: Option<crate::learning::NativeCheckpointEvidenceCodec>,
    pub(crate) ordinary_output_codec: Option<crate::ordinary_history::NativeOrdinaryOutputCodec>,
    pub(crate) runtime_policy_trust: crate::runtime_policy::NativePolicyTrust,
    pub(crate) managed_workspace_root: Option<std::path::PathBuf>,
    pub(crate) install_exclusion: crate::release_update::InstallCoordinatorSlot,
    pub(crate) agent_copy_owners: crate::working_copy::materialization::Registry,
}

impl CoordinatorService {
    /// Native composition only. Pure desktop callbacks interpret the actual
    /// checkpoint DTO; neither stored data nor IPC can install a codec.
    pub fn with_checkpoint_evidence_codec(
        mut self,
        codec: crate::learning::NativeCheckpointEvidenceCodec,
    ) -> Self {
        self.checkpoint_evidence_codec = Some(codec);
        self
    }
    pub fn new(store: Store) -> Self {
        Self {
            store,
            checkpoint_evidence_codec: None,
            ordinary_output_codec: None,
            runtime_policy_trust: crate::runtime_policy::PRODUCTION_TRUST,
            managed_workspace_root: None,
            install_exclusion: Default::default(),
            agent_copy_owners: Default::default(),
        }
    }

    /// Native composition for an explicitly pinned release/test keyring. This
    /// has no deserialization or renderer endpoint. Application startup uses
    /// new_for_application and its compiled production anchors exclusively.
    pub fn with_runtime_policy_trust(
        store: Store,
        trust: crate::runtime_policy::NativePolicyTrust,
    ) -> Self {
        Self {
            store,
            checkpoint_evidence_codec: None,
            ordinary_output_codec: None,
            runtime_policy_trust: trust,
            managed_workspace_root: None,
            install_exclusion: Default::default(),
            agent_copy_owners: Default::default(),
        }
    }

    /// Production services bind managed copies to the currently opened store.
    /// Restored history cannot reopen still-existing copies from an older store.
    pub fn new_for_application(
        store: Store,
        workspace_root: impl AsRef<std::path::Path>,
    ) -> Result<Self> {
        let root = workspace_root.as_ref();
        std::fs::create_dir_all(root).map_err(persistence)?;
        if std::fs::symlink_metadata(root)
            .map_err(persistence)?
            .file_type()
            .is_symlink()
        {
            return Err(Error::Permission(
                "Application workspace root cannot be a link.".into(),
            ));
        }
        let root = root.canonicalize().map_err(persistence)?;
        Ok(Self {
            store,
            checkpoint_evidence_codec: None,
            ordinary_output_codec: None,
            runtime_policy_trust: crate::runtime_policy::PRODUCTION_TRUST,
            managed_workspace_root: Some(root),
            install_exclusion: Default::default(),
            agent_copy_owners: Default::default(),
        })
    }
    pub(crate) fn verify_managed_root(&self, root: &std::path::Path) -> Result<()> {
        if let Some(parent) = &self.managed_workspace_root {
            let root = root.canonicalize().map_err(persistence)?;
            if root == *parent || !root.starts_with(parent) {
                return Err(Error::Permission("This saved working copy belongs to another application store. Inspect restored files in Recovery; it cannot regain execution ownership.".into()));
            }
        }
        Ok(())
    }

    /// Bounded read-only tool history. Stored callbacks cannot become live owners.
    pub fn tool_approval_history(
        &self,
        session: &crate::execution::CoreSession,
        input: &crate::approval_desktop::ApprovalHistoryInput,
    ) -> Result<crate::approval_desktop::ApprovalHistoryPage> {
        crate::approval_desktop::history(&self.store, session, input)
    }

    /// Call once after acquiring the application lock for a real core startup.
    /// This fences old bookkeeping authority; it never launches or resumes a runner.
    pub fn begin_execution_lifecycle(&self) -> Result<crate::execution::CoreSession> {
        let authority = crate::execution::ExecutionAuthority::new(&self.store);
        let revision = authority.snapshot()?.revision;
        authority
            .begin_core(&uuid::Uuid::new_v4().to_string(), revision)
            .map(|started| started.session)
    }

    pub fn snapshot(&self) -> Result<AppSnapshot> {
        match self
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(persistence)?
        {
            Some(record) => {
                let state: StoredState =
                    serde_json::from_value(record.value).map_err(persistence)?;
                if state.snapshot.revision != record.revision {
                    return Err(Error::Persistence(
                        "Snapshot revision does not match committed authority".into(),
                    ));
                }
                self.hydrate(state)
            }
            None => Ok(AppSnapshot::default()),
        }
    }

    pub fn execute(&self, command: Command) -> Result<AppSnapshot> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.execute_with_dispatch(
            &gate,
            command,
            &std::sync::atomic::AtomicBool::new(false),
            None,
        )
    }

    pub(crate) fn execute_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        mut command: Command,
        stopped: &std::sync::atomic::AtomicBool,
        core: Option<&codeswitch_storage::ProjectionGuard>,
    ) -> Result<AppSnapshot> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        // Bind the original request, even when two different secrets redact to the same text.
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&command).map_err(persistence)?)
        );
        // Redact before database/event persistence. Paths stay exact because they are authority inputs.
        match &mut command.operation {
            Operation::CreateProject { name, .. } => *name = redact_text(name),
            Operation::ProposeDemoPlan { objective, .. } => *objective = redact_text(objective),
            _ => {}
        }
        if let Some(previous) = self.receipt(gate, &command.command_id, &digest)? {
            return Ok(previous);
        }
        let selected = if matches!(command.operation, Operation::CreateProject { .. }) {
            None
        } else {
            Some(
                self.store
                    .read_native_desktop_project_current_with_dispatch(gate)
                    .map_err(persistence)?,
            )
        };
        let current = match &selected {
            Some(selected) => self.hydrate_bounded(
                gate,
                serde_json::from_value(selected.value.clone()).map_err(persistence)?,
            )?,
            None => self.snapshot()?,
        };
        let next = match coordinator::transition(&current, &command) {
            Ok(next) => next,
            Err(error) => {
                if let Some(previous) = self.receipt(gate, &command.command_id, &digest)? {
                    return Ok(previous);
                }
                return Err(error);
            }
        };
        if selected.is_some()
            && serde_json::to_vec(&next).map_err(persistence)?.len()
                > crate::simulation_commands::MAX_RESULT
        {
            return Err(Error::InvalidState(
                "Simulation result exceeds the retained display limit".into(),
            ));
        }
        let project = next
            .project
            .as_ref()
            .map_or("application", |project| project.id.as_str());
        let events: Vec<NewEvent> = next
            .events
            .iter()
            .skip(current.events.len())
            .map(|event| {
                NewEvent::new(
                    project,
                    "evidence",
                    serde_json::to_value(event).expect("Evidence is serializable"),
                )
            })
            .collect();
        let event_watermark = next.events.last().map_or(0, |event| event.sequence);
        let mut persisted = next.clone();
        // Events live once in the event log, not repeatedly in every command receipt.
        persisted.events.clear();
        let projection = serde_json::to_value(StoredState {
            snapshot: persisted,
            last_command_digest: digest.clone(),
            event_watermark,
        })
        .map_err(persistence)?;
        let committed = if matches!(command.operation, Operation::CreateProject { .. }) {
            let project = next
                .project
                .as_ref()
                .ok_or_else(|| Error::InvalidState("Fresh project is unavailable".into()))?;
            let id = uuid::Uuid::parse_str(&project.id).map_err(persistence)?;
            let mut learning = crate::learning_review::fresh_project_state(id);
            learning.push(crate::learning_evaluation::fresh_project_selection(id));
            let attribution = projects::project_inventory(project);
            let inventory = codeswitch_storage::CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                companions: learning
                    .iter()
                    .map(|update| {
                        (
                            update.key.clone(),
                            codeswitch_storage::InventoryAttribution {
                                ownership: codeswitch_storage::InventoryOwnership::project(
                                    id.to_string(),
                                ),
                                resources: vec![],
                            },
                        )
                    })
                    .collect(),
                events: vec![attribution; events.len()],
            };
            self.store.commit_with_inventory_with_dispatch(
                gate,
                PROJECTION_KEY,
                current.revision,
                &command.command_id,
                &projection,
                &events,
                &learning,
                &[],
                &inventory,
            )
        } else {
            let selected = selected
                .as_ref()
                .ok_or_else(|| Error::InvalidState("Selected project is unavailable".into()))?;
            let project = next
                .project
                .as_ref()
                .ok_or_else(|| Error::InvalidState("Selected project is unavailable".into()))?;
            let id = uuid::Uuid::parse_str(&project.id).map_err(persistence)?;
            let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, id)?;
            self.store
                .commit_native_desktop_project_transition_with_dispatch(
                    gate,
                    codeswitch_storage::NativeDesktopProjectTransition {
                        expected: selected,
                        command: &command.command_id,
                        value: &projection,
                        events: &events,
                        lifecycle: &lifecycle.projection_guard,
                        core,
                        stopped,
                    },
                )
        };
        if let Err(error) = committed {
            // Another caller may have committed the identical request between lookup and CAS.
            if let Some(previous) = self.receipt(gate, &command.command_id, &digest)? {
                return Ok(previous);
            }
            return Err(persistence(error));
        }
        // Nothing is returned to the UI until the SQLCipher transaction has committed.
        Ok(next)
    }

    pub(crate) fn receipt(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        command_id: &str,
        digest: &str,
    ) -> Result<Option<AppSnapshot>> {
        let Some(value) = self
            .store
            .read_native_desktop_project_original(command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let previous: StoredState =
            serde_json::from_value(value.projection).map_err(persistence)?;
        if previous.last_command_digest != digest {
            return Err(Error::InvalidInput(
                "Command identity was already used for a different request".into(),
            ));
        }
        self.hydrate_bounded(gate, previous).map(Some)
    }

    fn hydrate_bounded(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        state: StoredState,
    ) -> Result<AppSnapshot> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let mut snapshot = state.snapshot;
        let bytes = serde_json::to_vec(&snapshot)
            .map_err(persistence)?
            .len()
            .checked_mul(32)
            .ok_or_else(|| Error::InvalidState("Simulation result is too large".into()))?;
        let mut remaining = crate::simulation_commands::MAX_RESULT
            .checked_sub(bytes)
            .ok_or_else(|| Error::InvalidState("Simulation result is too large".into()))?;
        let Some(project) = snapshot.project.as_ref().map(|p| p.id.clone()) else {
            return Ok(snapshot);
        };
        let budget = self.store.evidence_read_budget(gate).map_err(persistence)?;
        let mut cursor = 0;
        let mut expected = 1u64;
        while expected <= state.event_watermark {
            let batch = self
                .store
                .replay_native_desktop_project_evidence_with_dispatch(
                    gate,
                    &project,
                    cursor,
                    state.event_watermark,
                    &mut remaining,
                )
                .map_err(persistence)?;
            if batch.is_empty() {
                return Err(Error::Persistence(
                    "Original simulation evidence is incomplete".into(),
                ));
            }
            for record in batch {
                cursor = record.sequence;
                let event: EvidenceEvent =
                    serde_json::from_value(record.payload).map_err(persistence)?;
                if event.sequence > state.event_watermark {
                    break;
                }
                if event.sequence != expected {
                    return Err(Error::Persistence(
                        "Original simulation evidence sequence changed".into(),
                    ));
                }
                expected = expected.checked_add(1).ok_or_else(|| {
                    Error::InvalidState("Simulation evidence sequence overflow".into())
                })?;
                snapshot.events.push(event);
            }
        }
        budget.check().map_err(persistence)?;
        Ok(snapshot)
    }

    fn hydrate(&self, state: StoredState) -> Result<AppSnapshot> {
        let mut snapshot = state.snapshot;
        let Some(project) = snapshot.project.as_ref() else {
            return Ok(snapshot);
        };
        let mut cursor = 0;
        loop {
            let batch = self
                .store
                .replay(&project.id, cursor, 1_000)
                .map_err(persistence)?;
            if batch.is_empty() {
                break;
            }
            for record in batch {
                cursor = record.sequence;
                // Production registries share the project scope but own different schemas.
                if record.kind != "evidence" {
                    continue;
                }
                let event: EvidenceEvent =
                    serde_json::from_value(record.payload).map_err(persistence)?;
                if event.sequence > state.event_watermark {
                    return Ok(snapshot);
                }
                snapshot.events.push(event);
            }
        }
        Ok(snapshot)
    }

    pub fn search(&self, query: &str) -> Result<Vec<EvidenceEvent>> {
        if query.len() > 1_000 {
            return Err(Error::InvalidInput("Search query is too long".into()));
        }
        let snapshot = self.snapshot()?;
        let Some(project) = snapshot.project else {
            return Ok(vec![]);
        };
        self.store
            .search_kind(&project.id, "evidence", query, 100)
            .map_err(persistence)?
            .into_iter()
            .map(|record| serde_json::from_value(record.payload).map_err(persistence))
            .collect()
    }
}

fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
