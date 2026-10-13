//! Local project navigation. Selection changes neither execution nor plan authority.
//! Only explicit commands write; existing single-project stores migrate on first switch.
use super::{CoordinatorService, StoredState, PROJECTION_KEY};
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    AppSnapshot, Error, Project, Result,
};
use codeswitch_storage::{
    redact_text, CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

pub(crate) const KEY: &str = "desktop.project-catalog.v1";
const MAX_PROJECTS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProjectOpenOperation {
    Register { name: String, root_path: String },
    Select { project_id: Uuid },
    Remove { project_id: Uuid },
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenProjectRequest {
    pub command_id: String,
    pub expected_project_id: Option<Uuid>,
    pub expected_project_revision: u64,
    pub expected_catalog_revision: u64,
    pub operation: ProjectOpenOperation,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCatalogView {
    pub revision: u64,
    pub project_revision: u64,
    pub selected_project_id: Option<Uuid>,
    pub projects: Vec<Project>,
    pub limit: usize,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectEvidenceRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub query: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEvidenceView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub events: Vec<crate::EvidenceEvent>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectOpenReceipt {
    pub command_id: String,
    pub project_id: Uuid,
    pub project_revision: u64,
    pub catalog_revision: u64,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    revision: u64,
    command_id: String,
    request_digest: String,
    projects: BTreeMap<String, Project>,
    // Navigation removal preserves project identity/history. Omitting an empty
    // map keeps every existing catalog receipt's serialized bytes unchanged.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    removed_projects: BTreeMap<String, Project>,
    receipt: ProjectOpenReceipt,
    archived_digest: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Archive {
    revision: u64,
    command_id: String,
    state: StoredState,
}

impl CoordinatorService {
    pub fn project_evidence(
        &self,
        session: &CoreSession,
        request: &ProjectEvidenceRequest,
    ) -> Result<ProjectEvidenceView> {
        if request.query.len() > 1000 {
            return Err(input("Search query is too long"));
        }
        let core_revision = self.project_core(session)?;
        let check = || -> Result<()> {
            let active = self.project_active()?;
            if active.snapshot.revision != request.expected_project_revision
                || active.snapshot.project.as_ref().map(|p| p.id.as_str())
                    != Some(request.expected_project_id.to_string().as_str())
            {
                return Err(changed());
            }
            Ok(())
        };
        check()?;
        let events = self
            .store
            .search_kind(
                &request.expected_project_id.to_string(),
                "evidence",
                &request.query,
                100,
            )
            .map_err(persist)?
            .into_iter()
            .map(|e| serde_json::from_value(e.payload).map_err(persist))
            .collect::<Result<Vec<_>>>()?;
        check()?;
        if self.project_core(session)? != core_revision {
            return Err(changed());
        }
        Ok(ProjectEvidenceView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            events,
        })
    }
    pub fn project_catalog(&self, session: &CoreSession) -> Result<ProjectCatalogView> {
        // This read spans authenticated projections. A peer settling its lease
        // can advance the core between reads without changing this catalogue.
        // Retry the entire read, never an operation with side effects.
        for attempt in 0..3 {
            match self.project_catalog_once(session) {
                Err(error) if attempt < 2 && error.to_string() == changed().to_string() => continue,
                result => return result,
            }
        }
        unreachable!()
    }
    fn project_catalog_once(&self, session: &CoreSession) -> Result<ProjectCatalogView> {
        let core_revision = self.project_core(session)?;
        let active = self.project_active()?;
        let catalog = self.project_catalog_record()?;
        let revision = catalog.as_ref().map_or(0, |c| c.revision);
        let mut projects = catalog.map_or_else(BTreeMap::new, |c| c.projects);
        if let Some(p) = &active.snapshot.project {
            match projects.get(&p.id) {
                Some(saved) if json(saved)? != json(p)? => return Err(invalid()),
                None if projects.len() >= MAX_PROJECTS => return Err(invalid()),
                _ => {
                    projects.insert(p.id.clone(), p.clone());
                }
            }
        }
        // Reads have no hydration, migration, root inspection or event side effects.
        if self.project_core(session)? != core_revision
            || self.project_active()?.snapshot.revision != active.snapshot.revision
            || self
                .project_catalog_record()?
                .as_ref()
                .map_or(0, |c| c.revision)
                != revision
        {
            return Err(changed());
        }
        let selected_project_id = active
            .snapshot
            .project
            .as_ref()
            .map(|p| parse_id(&p.id))
            .transpose()?;
        Ok(ProjectCatalogView {
            revision,
            project_revision: active.snapshot.revision,
            selected_project_id,
            projects: projects.into_values().collect(),
            limit: MAX_PROJECTS,
            execution_available: false,
        })
    }

    /// Authenticates a saved outcome without selection, filesystem reads or inference.
    pub fn project_open_receipt(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
    ) -> Result<Option<ProjectOpenReceipt>> {
        validate_request(request)?;
        self.project_core(session)?;
        let result = self.project_original(request)?;
        self.project_core(session)?;
        Ok(result.map(|mut r| {
            r.duplicate = true;
            r
        }))
    }

    pub fn open_project(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
    ) -> Result<ProjectOpenReceipt> {
        validate_request(request)?;
        let core_revision = self.project_core(session)?;
        if let Some(mut receipt) = self.project_original(request)? {
            self.project_core(session)?;
            receipt.duplicate = true;
            return Ok(receipt);
        }
        let active = self.project_active()?;
        let selected_id = active
            .snapshot
            .project
            .as_ref()
            .map(|p| parse_id(&p.id))
            .transpose()?;
        if active.snapshot.revision != request.expected_project_revision
            || selected_id != request.expected_project_id
        {
            return Err(changed());
        }
        let old_catalog = self.project_catalog_record()?;
        let old_revision = old_catalog.as_ref().map_or(0, |c| c.revision);
        if old_revision != request.expected_catalog_revision {
            return Err(changed());
        }
        let (mut projects, mut removed_projects) = old_catalog
            .map(|c| (c.projects, c.removed_projects))
            .unwrap_or_default();
        if let Some(p) = &active.snapshot.project {
            if let Some(saved) = projects.get(&p.id) {
                if json(saved)? != json(p)? {
                    return Err(invalid());
                }
            }
            projects.insert(p.id.clone(), p.clone());
        }
        let (destination, is_new) = match &request.operation {
            ProjectOpenOperation::Register { name, root_path } => {
                if !Path::new(root_path).is_absolute() {
                    return Err(input("Choose an absolute project directory"));
                }
                let path = std::fs::canonicalize(root_path)
                    .map_err(|_| input("Choose an existing project directory"))?;
                if !path.is_dir() {
                    return Err(input("Choose an existing project directory"));
                }
                let path = path
                    .to_str()
                    .filter(|s| s.len() <= 4096)
                    .ok_or_else(|| input("Project path must be bounded UTF-8"))?;
                if let Some(existing) = projects.values().find(|p| p.root_path == path) {
                    (existing.clone(), false)
                } else if let Some(existing) = removed_projects
                    .values()
                    .find(|p| p.root_path == path)
                    .cloned()
                {
                    // Restoration keeps the same retained registration.
                    removed_projects.remove(&existing.id);
                    (existing, false)
                } else {
                    if projects.len() + removed_projects.len() >= MAX_PROJECTS {
                        return Err(input("The retained project history limit has been reached"));
                    }
                    (
                        Project {
                            id: Uuid::new_v4().to_string(),
                            name: redact_text(name.trim()),
                            root_path: path.into(),
                            created_at: chrono::Utc::now().to_rfc3339(),
                        },
                        true,
                    )
                }
            }
            ProjectOpenOperation::Select { project_id } => (
                projects
                    .get(&project_id.to_string())
                    .cloned()
                    .ok_or_else(|| input("That saved project is unavailable"))?,
                false,
            ),
            ProjectOpenOperation::Remove { project_id } => {
                if selected_id == Some(*project_id) {
                    return Err(input(
                        "Open another project before removing this project from the list",
                    ));
                }
                let target = projects
                    .get(&project_id.to_string())
                    .ok_or_else(|| input("That saved project is unavailable"))?;
                self.check_project_removal(target, core_revision)?;
                let destination = active
                    .snapshot
                    .project
                    .as_ref()
                    .ok_or_else(invalid)?
                    .clone();
                let removed = projects
                    .remove(&project_id.to_string())
                    .ok_or_else(invalid)?;
                removed_projects.insert(removed.id.clone(), removed);
                (destination, false)
            }
        };
        let destination_id = parse_id(&destination.id)?;
        let mut updates = Vec::new();
        let mut guards = vec![ProjectionGuard {
            key: execution::KEY.into(),
            expected_revision: core_revision,
        }];
        let mut archived_digest = None;
        let mut next = if selected_id == Some(destination_id) {
            active.clone()
        } else {
            if let Some(leaving) = &active.snapshot.project {
                let key = archive_key(&leaving.id);
                let revision = self
                    .store
                    .load_projection(&key)
                    .map_err(persist)?
                    .map_or(0, |r| r.revision);
                let archive = Archive {
                    revision: revision.checked_add(1).ok_or_else(invalid)?,
                    command_id: request.command_id.clone(),
                    state: active.clone(),
                };
                archived_digest = Some(digest(&archive)?);
                updates.push(ProjectionUpdate {
                    key,
                    expected_revision: revision,
                    value: json(&archive)?,
                });
            }
            if is_new {
                StoredState {
                    snapshot: AppSnapshot {
                        project: Some(destination.clone()),
                        ..AppSnapshot::default()
                    },
                    last_command_digest: String::new(),
                    event_watermark: 0,
                }
            } else {
                let key = archive_key(&destination.id);
                let record = self
                    .store
                    .load_projection(&key)
                    .map_err(persist)?
                    .ok_or_else(invalid)?;
                let archive: Archive = serde_json::from_value(record.value).map_err(persist)?;
                let proof = self
                    .store
                    .load_command_evidence(KEY, &archive.command_id)
                    .map_err(persist)?
                    .ok_or_else(invalid)?;
                let original: Catalog =
                    serde_json::from_value(proof.projection).map_err(persist)?;
                validate_catalog(&original)?;
                if archive.revision != record.revision
                    || original.command_id != archive.command_id
                    || proof.result.revision != original.revision
                    || proof.events.len() != 1
                    || proof.events[0].kind != "localProjectSelected"
                    || proof.events[0].project_id != "application:projects"
                    || proof.events[0].payload != json(&original.receipt)?
                    || original.archived_digest.as_deref() != Some(digest(&archive)?.as_str())
                    || archive
                        .state
                        .snapshot
                        .project
                        .as_ref()
                        .map(json)
                        .transpose()?
                        != Some(json(&destination)?)
                    || !archive.state.snapshot.events.is_empty()
                {
                    return Err(invalid());
                }
                guards.push(ProjectionGuard {
                    key,
                    expected_revision: record.revision,
                });
                archive.state
            }
        };
        projects.insert(destination.id.clone(), destination.clone());
        if projects.len() > MAX_PROJECTS {
            return Err(invalid());
        }
        let next_revision = active
            .snapshot
            .revision
            .checked_add(1)
            .ok_or_else(invalid)?;
        let catalog_revision = old_revision.checked_add(1).ok_or_else(invalid)?;
        next.snapshot.revision = next_revision;
        next.last_command_digest = digest(request)?;
        let receipt = ProjectOpenReceipt {
            command_id: request.command_id.clone(),
            project_id: destination_id,
            project_revision: next_revision,
            catalog_revision,
            duplicate: false,
            execution_available: false,
        };
        let catalog = Catalog {
            revision: catalog_revision,
            command_id: request.command_id.clone(),
            request_digest: digest(request)?,
            projects,
            removed_projects,
            receipt: receipt.clone(),
            archived_digest,
        };
        updates.push(ProjectionUpdate {
            key: PROJECTION_KEY.into(),
            expected_revision: active.snapshot.revision,
            value: json(&next)?,
        });
        let learning_keys: std::collections::BTreeSet<String> = if is_new {
            let mut learning = crate::learning_review::fresh_project_state(destination_id);
            learning.push(crate::learning_evaluation::fresh_project_selection(
                destination_id,
            ));
            let keys = learning.iter().map(|update| update.key.clone()).collect();
            updates.extend(learning);
            keys
        } else {
            Default::default()
        };
        let event = NewEvent::new(
            "application:projects",
            "localProjectSelected",
            json(&receipt)?,
        );
        let retained_projects = catalog
            .projects
            .iter()
            .chain(catalog.removed_projects.iter())
            .map(|(id, project)| (id.clone(), project.clone()))
            .collect();
        let mut inventory = CommitInventory {
            primary: catalog_inventory(&retained_projects),
            command: catalog_inventory(&retained_projects),
            companions: BTreeMap::new(),
            events: vec![project_inventory(&destination)],
        };
        for update in &updates {
            if learning_keys.contains(&update.key) {
                inventory.companions.insert(
                    update.key.clone(),
                    InventoryAttribution {
                        ownership: InventoryOwnership::project(destination_id.to_string()),
                        resources: vec![],
                    },
                );
                continue;
            }
            let project = if update.key == PROJECTION_KEY {
                &destination
            } else {
                active.snapshot.project.as_ref().ok_or_else(invalid)?
            };
            inventory
                .companions
                .insert(update.key.clone(), project_inventory(project));
        }
        let committed = self.store.commit_with_inventory(
            KEY,
            old_revision,
            &request.command_id,
            &json(&catalog)?,
            &[event],
            &updates,
            &guards,
            &inventory,
        );
        match committed {
            Ok(result) if !result.duplicate => Ok(receipt),
            outcome => {
                self.project_core(session)?;
                if let Some(mut original) = self.project_original(request)? {
                    original.duplicate = true;
                    return Ok(original);
                }
                match outcome {
                    Err(error) => Err(persist(error)),
                    Ok(_) => Err(invalid()),
                }
            }
        }
    }

    fn check_project_removal(&self, project: &Project, expected_core_revision: u64) -> Result<()> {
        let core = ExecutionAuthority::new(&self.store).snapshot()?;
        if core.revision != expected_core_revision {
            return Err(changed());
        }
        let id = parse_id(&project.id)?;
        let root = Path::new(&project.root_path);
        let writer =
            core.unreleased_writer_leases().any(|lease| {
                lease.scope.canonical_path.starts_with(root)
                    || root.starts_with(&lease.scope.canonical_path)
            }) || core.check_runs.values().any(|run| {
                run.project_id == id && run.lease.state != execution::LeaseState::Released
            }) || core.application_runs.values().any(|run| {
                run.project_id == id && run.lease.state != execution::LeaseState::Released
            }) || core
                .scm_runs
                .values()
                .any(|run| run.project_id == id && !run.finished)
                || core.supervisor_runs.values().any(|run| {
                    run.bindings.project_id == id
                        && run.state != execution::SupervisorRunState::Closed
                });
        let mut team_writer = false;
        for run in core
            .runs
            .values()
            .filter(|run| run.lease.state != execution::LeaseState::Released)
        {
            // Agent working copies may live outside the project's original
            // folder. Bind those writers through their authenticated team.
            if let Some(binding) = &run.bindings.supervisor {
                let plan = crate::plans::PlanRegistry::new(&self.store)
                    .authenticated_snapshot(binding.team_id)?
                    .ok_or_else(invalid)?;
                team_writer |= plan.project_id == id;
            } else {
                // Legacy unbound workers cannot prove a different project.
                team_writer = true;
            }
        }
        if writer || team_writer {
            return Err(input("Stop this project's terminal or agent and finish its pending Git operations before removing it"));
        }
        Ok(())
    }

    fn project_core(&self, session: &CoreSession) -> Result<u64> {
        let core = ExecutionAuthority::new(&self.store).snapshot()?;
        if core.core_instance != Some(session.instance())
            || core.core_generation != session.generation()
        {
            return Err(changed());
        }
        Ok(core.revision)
    }
    fn project_active(&self) -> Result<StoredState> {
        let Some(record) = self
            .store
            .load_projection(PROJECTION_KEY)
            .map_err(persist)?
        else {
            return Ok(StoredState {
                snapshot: AppSnapshot::default(),
                last_command_digest: String::new(),
                event_watermark: 0,
            });
        };
        let state: StoredState = serde_json::from_value(record.value).map_err(persist)?;
        if state.snapshot.revision != record.revision || !state.snapshot.events.is_empty() {
            return Err(invalid());
        }
        if let Some(p) = &state.snapshot.project {
            validate_project(p)?;
        }
        Ok(state)
    }
    fn project_catalog_record(&self) -> Result<Option<Catalog>> {
        read_catalog(&self.store)
    }
    fn project_original(&self, request: &OpenProjectRequest) -> Result<Option<ProjectOpenReceipt>> {
        let Some(proof) = self
            .store
            .load_command_evidence(KEY, &request.command_id)
            .map_err(persist)?
        else {
            return Ok(None);
        };
        let catalog: Catalog = serde_json::from_value(proof.projection).map_err(persist)?;
        validate_catalog(&catalog)?;
        if catalog.command_id != request.command_id
            || catalog.request_digest != digest(request)?
            || proof.result.revision != catalog.revision
            || proof.events.len() != 1
            || proof.events[0].kind != "localProjectSelected"
            || proof.events[0].project_id != "application:projects"
            || proof.events[0].payload != json(&catalog.receipt)?
        {
            return Err(invalid());
        }
        Ok(Some(catalog.receipt))
    }
}
// Shared read-only receipt authentication. No source path is opened and no
// legacy record is assigned ownership by this helper.
fn read_catalog(store: &codeswitch_storage::Store) -> Result<Option<Catalog>> {
    let Some(record) = store.load_projection(KEY).map_err(persist)? else {
        return Ok(None);
    };
    let catalog: Catalog = serde_json::from_value(record.value.clone()).map_err(persist)?;
    validate_catalog(&catalog)?;
    let proof = store
        .load_command_evidence(KEY, &catalog.command_id)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if record.revision != catalog.revision
        || proof.result.revision != catalog.revision
        || proof.projection != record.value
        || proof.events.len() != 1
        || proof.events[0].kind != "localProjectSelected"
        || proof.events[0].project_id != "application:projects"
        || proof.events[0].payload != json(&catalog.receipt)?
    {
        return Err(invalid());
    }
    Ok(Some(catalog))
}

pub(crate) fn authenticated_current_project(
    store: &codeswitch_storage::Store,
    expected: Uuid,
) -> Result<(Project, ProjectionGuard)> {
    let record = store
        .load_projection(PROJECTION_KEY)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let catalog = read_catalog(store)?;
    #[cfg(test)]
    let (record, catalog) = inventory_authentication_tests::observed_heads(record, catalog);
    let state: StoredState = serde_json::from_value(record.value.clone()).map_err(persist)?;
    let project = state
        .snapshot
        .project
        .as_ref()
        .filter(|p| p.id == expected.to_string())
        .ok_or_else(changed)?;
    validate_project(project)?;
    if state.snapshot.revision != record.revision || !state.snapshot.events.is_empty() {
        return Err(invalid());
    }
    // Both writers share the active projection. Authentic old heads must not
    // outrank later immutable history from either writer. This applies only to
    // new ownership; the existing catalog and exact-receipt readers stay intact.
    match (
        store.latest_command_id(KEY).map_err(persist)?,
        catalog.as_ref(),
    ) {
        (None, None) => {}
        (Some(latest), Some(catalog))
            if latest == catalog.command_id
                && catalog.receipt.project_revision <= record.revision => {}
        _ => return Err(invalid()),
    }
    // Ordinary legacy/current Coordinator commands store the complete active
    // projection as their primary immutable response.
    if let Some(command) = store.latest_command_id(PROJECTION_KEY).map_err(persist)? {
        let proof = store
            .load_command_evidence(PROJECTION_KEY, &command)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        if proof.result.revision > record.revision
            || (proof.result.revision == record.revision && proof.projection != record.value)
        {
            return Err(invalid());
        }
        if proof.result.revision == record.revision {
            if proof.events.is_empty() {
                return Err(invalid());
            }
            let mut sequence = None;
            for saved in &proof.events {
                let event: crate::EvidenceEvent =
                    serde_json::from_value(saved.payload.clone()).map_err(persist)?;
                if saved.project_id != project.id
                    || saved.kind != "evidence"
                    || !event.simulation
                    || event.source_revision != Some(record.revision)
                    || event.sequence == 0
                    || sequence
                        .is_some_and(|prior: u64| prior.checked_add(1) != Some(event.sequence))
                {
                    return Err(invalid());
                }
                sequence = Some(event.sequence);
            }
            if sequence != Some(state.event_watermark) {
                return Err(invalid());
            }
            return Ok((
                project.clone(),
                ProjectionGuard {
                    key: PROJECTION_KEY.into(),
                    expected_revision: record.revision,
                },
            ));
        }
    }
    // Project navigation stores the active projection as a companion. Its
    // authenticated catalog receipt binds the selected project, active revision
    // and original request digest; only that exact retained project is used.
    let catalog = catalog.ok_or_else(invalid)?;
    if catalog.receipt.project_id != expected
        || catalog.receipt.project_revision != record.revision
        || catalog.request_digest != state.last_command_digest
        || catalog.projects.get(&project.id).map(json).transpose()? != Some(json(project)?)
    {
        return Err(invalid());
    }
    Ok((
        project.clone(),
        ProjectionGuard {
            key: PROJECTION_KEY.into(),
            expected_revision: record.revision,
        },
    ))
}

// Root identities here describe only the excluded original repository. No
// filesystem operation is authorized by an inventory identity.
pub(crate) fn project_inventory(project: &Project) -> InventoryAttribution {
    let mut a = InventoryAttribution::project(project.id.clone());
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/original-repository-inventory/v1\0");
    hash.update(project.root_path.as_bytes());
    a.resources.push(InventoryResource {
        kind: InventoryResourceKind::OriginalRepository,
        identity: format!("{:x}", hash.finalize()),
        bytes: None,
    });
    a
}
fn catalog_inventory(projects: &BTreeMap<String, Project>) -> InventoryAttribution {
    let mut resources = projects
        .values()
        .flat_map(|p| project_inventory(p).resources)
        .collect::<Vec<_>>();
    resources.sort_by(|a, b| a.identity.cmp(&b.identity));
    resources.dedup_by(|a, b| a.identity == b.identity);
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: projects.keys().cloned().collect(),
        },
        resources,
    }
}
fn validate_request(r: &OpenProjectRequest) -> Result<()> {
    if r.command_id.is_empty()
        || r.command_id.len() > 128
        || r.command_id.chars().any(char::is_control)
        || redact_text(&r.command_id) != r.command_id
    {
        return Err(invalid());
    }
    if let ProjectOpenOperation::Register { name, root_path } = &r.operation {
        if name.trim().is_empty()
            || name.len() > 200
            || name.chars().any(char::is_control)
            || root_path.is_empty()
            || root_path.len() > 4096
            || root_path.chars().any(char::is_control)
        {
            return Err(input("Provide a bounded project name and directory"));
        }
    }
    Ok(())
}
fn validate_catalog(c: &Catalog) -> Result<()> {
    if c.projects.is_empty()
        || c.projects.len() > MAX_PROJECTS
        || c.projects.len() + c.removed_projects.len() > MAX_PROJECTS
        || c.revision == 0
        || c.receipt.catalog_revision != c.revision
        || c.receipt.command_id != c.command_id
        || c.receipt.duplicate
        || c.receipt.execution_available
        || !c.projects.contains_key(&c.receipt.project_id.to_string())
    {
        return Err(invalid());
    }
    let mut paths = std::collections::BTreeSet::new();
    for (id, project) in c.projects.iter().chain(c.removed_projects.iter()) {
        validate_project(project)?;
        if id != &project.id
            || (c.projects.contains_key(id) && c.removed_projects.contains_key(id))
            || !paths.insert(&project.root_path)
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn validate_project(p: &Project) -> Result<()> {
    parse_id(&p.id)?;
    if p.name.is_empty()
        || p.name.len() > 256
        || p.root_path.len() > 4096
        || !Path::new(&p.root_path).is_absolute()
        || p.created_at.len() > 128
    {
        return Err(invalid());
    }
    Ok(())
}
fn archive_key(id: &str) -> String {
    format!("desktop.project-state.v1:{id}")
}
fn parse_id(id: &str) -> Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| invalid())
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn json(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persist)
}
fn persist(_: impl std::fmt::Display) -> Error {
    Error::Persistence("Local project records could not be verified".into())
}
fn invalid() -> Error {
    input("Local project selection or saved records are inconsistent")
}
fn changed() -> Error {
    input("Project selection changed. Refresh the project list before continuing")
}
fn input(message: &str) -> Error {
    Error::InvalidInput(message.into())
}

#[cfg(test)]
#[path = "projects_tests.rs"]
mod tests;

#[cfg(test)]
mod inventory_authentication_tests {
    use super::*;
    use crate::{Actor, Command, Operation, Provider};
    use codeswitch_storage::{Projection, Store};
    use std::cell::RefCell;

    // Test-only view substitution: only advisory heads are replaced by exact
    // earlier bytes. All later real immutable Store commands/events stay intact.
    thread_local! {
        static OLD_HEADS: RefCell<Option<(Projection, Option<Catalog>)>> = const { RefCell::new(None) };
    }
    pub(super) fn observed_heads(
        record: Projection,
        catalog: Option<Catalog>,
    ) -> (Projection, Option<Catalog>) {
        OLD_HEADS
            .with_borrow(|old| old.clone())
            .unwrap_or((record, catalog))
    }
    struct Reset;
    impl Reset {
        fn install(record: Projection, catalog: Option<Catalog>) -> Self {
            OLD_HEADS.with_borrow_mut(|old| *old = Some((record, catalog)));
            Self
        }
    }
    impl Drop for Reset {
        fn drop(&mut self) {
            OLD_HEADS.with_borrow_mut(|old| *old = None);
        }
    }
    struct Fixture {
        _directory: tempfile::TempDir,
        service: CoordinatorService,
        session: CoreSession,
        project: Uuid,
    }
    impl Fixture {
        fn new(primary: bool) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("root");
            git2::Repository::init(&root).unwrap();
            std::fs::write(root.join("file.txt"), b"rollback source\n").unwrap();
            let service = CoordinatorService::new(
                Store::open(directory.path().join("rollback.db"), &[95; 32]).unwrap(),
            );
            let session = service.begin_execution_lifecycle().unwrap();
            let project = if primary {
                service
                    .execute(Command {
                        command_id: "initial-primary".into(),
                        expected_revision: 0,
                        actor: Actor::User,
                        operation: Operation::CreateProject {
                            name: "Original source".into(),
                            root_path: root.to_str().unwrap().into(),
                        },
                    })
                    .unwrap()
                    .project
                    .unwrap()
                    .id
                    .parse()
                    .unwrap()
            } else {
                service
                    .open_project(
                        &session,
                        &OpenProjectRequest {
                            command_id: "initial-navigation".into(),
                            expected_project_id: None,
                            expected_project_revision: 0,
                            expected_catalog_revision: 0,
                            operation: ProjectOpenOperation::Register {
                                name: "Original source".into(),
                                root_path: root.to_str().unwrap().into(),
                            },
                        },
                    )
                    .unwrap()
                    .project_id
            };
            Self {
                _directory: directory,
                service,
                session,
                project,
            }
        }
        fn heads(&self) -> (Projection, Option<Catalog>) {
            (
                self.service
                    .store
                    .load_projection(PROJECTION_KEY)
                    .unwrap()
                    .unwrap(),
                read_catalog(&self.service.store).unwrap(),
            )
        }
        fn primary(&self) {
            crate::simulation_commands::tests::execute_fixture(
                &self.service,
                &self.session,
                Command {
                    command_id: "738b8421-4cb4-4ff8-a284-97fa341bf2bf".into(),
                    expected_revision: self.service.snapshot().unwrap().revision,
                    actor: Actor::User,
                    operation: Operation::ProposeDemoPlan {
                        objective: "Later immutable primary receipt".into(),
                        supervisor_provider: Provider::Codex,
                        worker_providers: [Provider::Codex; 2],
                    },
                },
            )
            .unwrap();
        }
        fn navigation(&self) {
            let view = self.service.project_catalog(&self.session).unwrap();
            self.service
                .open_project(
                    &self.session,
                    &OpenProjectRequest {
                        command_id: "later-navigation".into(),
                        expected_project_id: Some(self.project),
                        expected_project_revision: view.project_revision,
                        expected_catalog_revision: view.revision,
                        operation: ProjectOpenOperation::Select {
                            project_id: self.project,
                        },
                    },
                )
                .unwrap();
        }
        fn reject(
            &self,
            heads: (Projection, Option<Catalog>),
            later_key: &str,
            later_command: &str,
        ) {
            assert!(authenticated_current_project(&self.service.store, self.project).is_ok());
            let original = self
                .service
                .store
                .load_command_evidence(later_key, later_command)
                .unwrap()
                .unwrap();
            assert!(!original.events.is_empty());
            let before = self
                .service
                .store
                .project_deletion_inventory(&self.project.to_string())
                .unwrap();
            let _reset = Reset::install(heads.0, heads.1);
            // Direct oracle matters: prepare's independent SQL CAS could reject
            // even an incorrectly authenticated old source guard.
            assert!(authenticated_current_project(&self.service.store, self.project).is_err());
            assert!(self
                .service
                .capture_archives()
                .prepare(
                    &self.session,
                    &crate::capture_archive::CaptureRequest {
                        command_id: "new-capture-after-rollback".into(),
                        expected_project_id: self.project,
                        expected_selection_revision: 0,
                        selected_paths: vec!["file.txt".into()],
                        limits: codeswitch_workspace::SnapshotLimits::default(),
                    }
                )
                .is_err());
            assert_eq!(
                self.service
                    .store
                    .load_command_evidence(later_key, later_command)
                    .unwrap()
                    .unwrap(),
                original
            );
            assert_eq!(
                self.service
                    .store
                    .project_deletion_inventory(&self.project.to_string())
                    .unwrap(),
                before
            );
        }
    }
    #[test]
    fn newer_primary_receipt_rejects_older_exact_navigation_head_for_new_capture() {
        let f = Fixture::new(false);
        let old = f.heads();
        f.primary();
        f.reject(old, PROJECTION_KEY, "738b8421-4cb4-4ff8-a284-97fa341bf2bf");
    }
    #[test]
    fn newer_navigation_receipt_rejects_older_exact_active_and_catalog_heads() {
        let f = Fixture::new(false);
        let old = f.heads();
        f.navigation();
        f.reject(old, KEY, "later-navigation");
    }
    #[test]
    fn newer_navigation_rejects_matching_old_primary_even_with_current_catalog() {
        let f = Fixture::new(true);
        let old = f.heads().0;
        f.navigation();
        f.reject((old, f.heads().1), KEY, "later-navigation");
    }
    #[test]
    fn newer_navigation_rejects_matching_old_primary_when_catalog_head_is_missing() {
        let f = Fixture::new(true);
        let old = f.heads().0;
        f.navigation();
        f.reject((old, None), KEY, "later-navigation");
    }
}
