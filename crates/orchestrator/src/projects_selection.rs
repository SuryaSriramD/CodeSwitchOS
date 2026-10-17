//! Actual retained navigation preparation. Source/currentness and lifecycle
//! pages are explicit; a receipt or restored progress never creates a writer.
use super::*;
use crate::project_lifecycle::ProjectLifecycleInspection;
use codeswitch_storage::{
    NativeDesktopSelectionInspection, NativeDesktopSelectionRead, NativeDesktopSelectionTarget,
    NativeDesktopSelectionTransition, NativeProjectLifecycleRead, NativeProjectLifecycleState,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
const DEADLINE: Duration = Duration::from_secs(120);
struct Resolved {
    active: StoredState,
    selected_id: Option<Uuid>,
    old_revision: u64,
    projects: BTreeMap<String, Project>,
    removed_projects: BTreeMap<String, Project>,
    destination: Project,
    is_new: bool,
}
impl Resolved {
    fn projects(&self, request: &OpenProjectRequest) -> Result<Vec<Uuid>> {
        let mut projects = std::collections::BTreeSet::new();
        projects.insert(parse_id(&self.destination.id)?);
        projects.extend(self.selected_id);
        if let ProjectOpenOperation::Remove { project_id } = &request.operation {
            projects.insert(*project_id);
        }
        Ok(projects.into_iter().collect())
    }
}
struct Recipe {
    value: serde_json::Value,
    events: Vec<NewEvent>,
    updates: Vec<ProjectionUpdate>,
    guards: Vec<ProjectionGuard>,
    inventory: CommitInventory,
    receipt: ProjectOpenReceipt,
}
enum Source {
    Historical(ProjectOpenReceipt),
    Current {
        current: Box<NativeDesktopSelectionInspection>,
        resolved: Option<Box<Resolved>>,
        projects: Vec<Uuid>,
        lifecycles: Vec<ProjectLifecycleInspection>,
        reads: Vec<NativeProjectLifecycleRead>,
        recipe: Option<Box<Recipe>>,
    },
}
pub struct NativeProjectSelection {
    request: OpenProjectRequest,
    request_digest: String,
    instance: Uuid,
    generation: u64,
    core_revision: u64,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    interrupted: bool,
    attempted: bool,
    #[cfg(test)]
    fail_after_commit: bool,
    source: Source,
}
impl NativeProjectSelection {
    pub fn complete(&self) -> bool {
        matches!(
            &self.source,
            Source::Historical(_)
                | Source::Current {
                    recipe: Some(_),
                    ..
                }
        )
    }
    fn live(&self) -> Result<()> {
        if self.interrupted
            || self.attempted
            || self.stop.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
        {
            return Err(input(
                "Original project selection is unavailable, stopped or expired",
            ));
        }
        Ok(())
    }
    fn current_core(&self, service: &CoordinatorService, session: &CoreSession) -> Result<()> {
        if session.instance() != self.instance
            || session.generation() != self.generation
            || service.project_core(session)? != self.core_revision
        {
            return Err(changed());
        }
        Ok(())
    }
}
impl CoordinatorService {
    pub fn prepare_project_selection(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
        stop: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<NativeProjectSelection> {
        validate_request(request)?;
        if deadline > Instant::now() + DEADLINE {
            return Err(invalid());
        }
        let core_revision = self.project_core(session)?;
        let request_digest = digest(request)?;
        let original = self.project_original(request)?;
        let source = match original {
            Some(mut receipt) => {
                receipt.duplicate = true;
                Source::Historical(receipt)
            }
            None => {
                if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return Err(changed());
                }
                let gate = self
                    .store
                    .dispatch_guard()
                    .map_err(|error| persist_storage(error))?;
                let current = self
                    .store
                    .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
                    .map_err(|error| persist_storage(error))?;
                Source::Current {
                    current: Box::new(current),
                    resolved: None,
                    projects: vec![],
                    lifecycles: vec![],
                    reads: vec![],
                    recipe: None,
                }
            }
        };
        let owner = NativeProjectSelection {
            request: request.clone(),
            request_digest,
            instance: session.instance(),
            generation: session.generation(),
            core_revision,
            stop,
            deadline,
            interrupted: false,
            attempted: false,
            #[cfg(test)]
            fail_after_commit: false,
            source,
        };
        owner.current_core(self, session)?;
        Ok(owner)
    }
    /// One actual source page or one fixed point-read transition per call.
    pub fn advance_project_selection(
        &self,
        session: &CoreSession,
        owner: &mut NativeProjectSelection,
    ) -> Result<()> {
        if matches!(&owner.source, Source::Historical(_)) {
            return Ok(());
        }
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        owner.interrupted = true;
        owner.current_core(self, session)?;
        let gate = self
            .store
            .dispatch_guard()
            .map_err(|error| persist_storage(error))?;
        let Source::Current {
            current,
            resolved,
            projects,
            lifecycles,
            reads,
            recipe,
        } = &mut owner.source
        else {
            return Err(invalid());
        };
        if recipe.is_some() {
            return Err(invalid());
        }
        if !current.progress().complete {
            self.store
                .advance_native_desktop_selection_inspection_with_dispatch(&gate, current)
                .map_err(|error| persist_storage(error))?;
        } else if resolved.is_none() {
            let heads = self
                .store
                .read_native_desktop_selection_inspection_with_dispatch(&gate, current)
                .map_err(|error| persist_storage(error))?;
            drop(gate);
            let selected = self.resolve_project_selection(&owner.request, &heads)?;
            let gate = self
                .store
                .dispatch_guard()
                .map_err(|error| persist_storage(error))?;
            *projects = selected.projects(&owner.request)?;
            let target = match &owner.request.operation {
                ProjectOpenOperation::Remove { project_id } => {
                    NativeDesktopSelectionTarget::Remove {
                        project: *project_id,
                    }
                }
                ProjectOpenOperation::Register { .. } | ProjectOpenOperation::Select { .. } => {
                    NativeDesktopSelectionTarget::Destination {
                        project: parse_id(&selected.destination.id)?,
                    }
                }
            };
            self.store
                .prepare_native_desktop_selection_targets_with_dispatch(&gate, current, target)
                .map_err(|error| persist_storage(error))?;
            *resolved = Some(Box::new(selected));
        } else if lifecycles.len() < projects.len() {
            let project = projects[lifecycles.len()];
            lifecycles.push(self.prepare_project_lifecycle_inspection_with_dispatch(
                &gate,
                session,
                project,
                Arc::clone(&owner.stop),
            )?);
        } else if let Some(source) = lifecycles
            .iter_mut()
            .skip(reads.len())
            .find(|source| !source.progress().complete)
        {
            self.advance_project_lifecycle_inspection_with_dispatch(&gate, session, source)?;
        } else if reads.len() < lifecycles.len() {
            let index = reads.len();
            let read = self.finish_project_lifecycle_inspection_with_dispatch(
                &gate,
                session,
                &mut lifecycles[index],
            )?;
            if read.project() != projects[index]
                || read.state() != NativeProjectLifecycleState::Active
            {
                return Err(changed());
            }
            reads.push(read);
        } else {
            let heads = self
                .store
                .read_native_desktop_selection_inspection_with_dispatch(&gate, current)
                .map_err(|error| persist_storage(error))?;
            let selected = resolved.take().ok_or_else(invalid)?;
            *recipe = Some(Box::new(self.project_selection_recipe(
                &owner.request,
                owner.core_revision,
                *selected,
                &heads,
            )?));
        }
        owner.current_core(self, session)?;
        if owner.stop.load(Ordering::Acquire) || Instant::now() >= owner.deadline {
            return Err(changed());
        }
        owner.interrupted = false;
        Ok(())
    }
    pub fn commit_project_selection(
        &self,
        session: &CoreSession,
        owner: &mut NativeProjectSelection,
    ) -> Result<ProjectOpenReceipt> {
        // Exact immutable history precedes fresh current/Stop checks.
        if let Some(mut original) = self.project_original(&owner.request)? {
            if digest(&owner.request)? != owner.request_digest {
                return Err(invalid());
            }
            original.duplicate = true;
            if let Source::Historical(saved) = &owner.source {
                if json(saved)? != json(&original)? {
                    return Err(invalid());
                }
            }
            owner.attempted = true;
            return Ok(original);
        }
        if matches!(&owner.source, Source::Historical(_)) {
            return Err(invalid());
        }
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        owner.interrupted = true;
        owner.current_core(self, session)?;
        let gate = self
            .store
            .dispatch_guard()
            .map_err(|error| persist_storage(error))?;
        let Source::Current {
            current,
            reads,
            recipe,
            ..
        } = &owner.source
        else {
            return Err(invalid());
        };
        let recipe = recipe.as_ref().ok_or_else(invalid)?;
        owner.attempted = true;
        let result = self.store.commit_native_desktop_selection_with_dispatch(
            &gate,
            NativeDesktopSelectionTransition {
                source: current,
                command: &owner.request.command_id,
                value: &recipe.value,
                events: &recipe.events,
                updates: &recipe.updates,
                guards: &recipe.guards,
                inventory: &recipe.inventory,
                lifecycles: reads,
                stopped: &owner.stop,
                deadline: owner.deadline,
            },
        );
        #[cfg(test)]
        let result = if owner.fail_after_commit && result.is_ok() {
            Err(codeswitch_storage::Error::IntegrityFailed)
        } else {
            result
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                // Lost result recovery reads only the original protected receipt.
                // It never repeats the lower publication or builds another owner.
                if let Some(mut original) = self.project_original(&owner.request)? {
                    original.duplicate = true;
                    return Ok(original);
                }
                return Err(persist_storage(error));
            }
        };
        if result.duplicate {
            let mut original = self.project_original(&owner.request)?.ok_or_else(invalid)?;
            original.duplicate = true;
            Ok(original)
        } else {
            Ok(recipe.receipt.clone())
        }
    }
    fn resolve_project_selection(
        &self,
        request: &OpenProjectRequest,
        heads: &NativeDesktopSelectionRead,
    ) -> Result<Resolved> {
        let active = match &heads.active {
            Some(record) => {
                let state: StoredState =
                    serde_json::from_value(record.value.clone()).map_err(persist)?;
                if state.snapshot.revision != record.revision || !state.snapshot.events.is_empty() {
                    return Err(invalid());
                }
                if let Some(project) = &state.snapshot.project {
                    validate_project(project)?;
                }
                state
            }
            None => StoredState {
                snapshot: AppSnapshot::default(),
                last_command_digest: String::new(),
                event_watermark: 0,
            },
        };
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
        let old_catalog: Option<Catalog> = heads
            .catalog
            .as_ref()
            .map(|record| {
                let catalog: Catalog =
                    serde_json::from_value(record.value.clone()).map_err(persist)?;
                validate_catalog(&catalog)?;
                if catalog.revision != record.revision {
                    return Err(invalid());
                }
                Ok(catalog)
            })
            .transpose()?;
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
                validate_project(target)?;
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
        Ok(Resolved {
            active,
            selected_id,
            old_revision,
            projects,
            removed_projects,
            destination,
            is_new,
        })
    }
    fn project_selection_recipe(
        &self,
        request: &OpenProjectRequest,
        core_revision: u64,
        selected: Resolved,
        heads: &NativeDesktopSelectionRead,
    ) -> Result<Recipe> {
        let Resolved {
            active,
            selected_id,
            old_revision,
            mut projects,
            removed_projects,
            destination,
            is_new,
        } = selected;
        if let ProjectOpenOperation::Remove { project_id } = &request.operation {
            self.check_project_removal(
                removed_projects
                    .get(&project_id.to_string())
                    .ok_or_else(invalid)?,
                core_revision,
            )?;
        }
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
                let revision = heads
                    .archives
                    .get(&parse_id(&leaving.id)?)
                    .ok_or_else(invalid)?
                    .as_ref()
                    .map_or(0, |record| record.revision);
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
                let record = heads
                    .archives
                    .get(&destination_id)
                    .ok_or_else(invalid)?
                    .as_ref()
                    .ok_or_else(invalid)?
                    .clone();
                let archive: Archive = serde_json::from_value(record.value).map_err(persist)?;
                let proof = self
                    .store
                    .read_native_desktop_selection_original(&archive.command_id)
                    .map_err(|error| persist_storage(error))?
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
        Ok(Recipe {
            value: json(&catalog)?,
            events: vec![event],
            updates,
            guards,
            inventory,
            receipt,
        })
    }
}

#[cfg(test)]
impl CoordinatorService {
    /// Disposable fixture only: explicit pages retain one original owner.
    pub(crate) fn open_project_fixture(
        &self,
        session: &CoreSession,
        request: &OpenProjectRequest,
    ) -> Result<ProjectOpenReceipt> {
        let mut owner = self
            .prepare_project_selection(
                session,
                request,
                Arc::new(AtomicBool::new(false)),
                Instant::now() + DEADLINE,
            )
            .inspect_err(|_| {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("project selection fixture failed: stage=prepare\n"),
                );
            })?;
        while !owner.complete() {
            self.advance_project_selection(session, &mut owner)
                .inspect_err(|_| {
                    if let Source::Current {
                        current, resolved, ..
                    } = &owner.source
                    {
                        let progress = current.progress();
                        let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                            "project selection fixture failed: stage=advance target_phase={} originals={} physical_rows={} complete={} interrupted={} deadline_elapsed={}\n",
                            resolved.is_some(),
                            progress.original_records,
                            progress.physical_rows,
                            progress.complete,
                            progress.interrupted,
                            Instant::now() >= owner.deadline
                        ));
                    }
                })?;
        }
        self.commit_project_selection(session, &mut owner)
            .inspect_err(|_| {
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!("project selection fixture failed: stage=commit\n"),
                );
            })
    }
}

#[cfg(test)]
#[path = "projects_selection_tests.rs"]
mod tests;
