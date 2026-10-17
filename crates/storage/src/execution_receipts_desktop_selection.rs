//! Fixed project catalogue selection metadata. No arbitrary namespace writes,
//! repository effects, reviewer inference or new Core authority are admitted.
use super::*;
#[path = "execution_receipts_desktop_selection_history.rs"]
mod history;
use crate::{
    NativeDesktopSelectionInspection, NativeDesktopSelectionRead, NativeProjectLifecycleRead,
    NativeProjectLifecycleState,
};
pub use history::NativeDesktopSelectionHistory;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

pub struct NativeDesktopSelectionTransition<'a> {
    pub source: &'a NativeDesktopSelectionInspection,
    pub command: &'a str,
    pub value: &'a Value,
    pub events: &'a [NewEvent],
    pub updates: &'a [ProjectionUpdate],
    pub guards: &'a [ProjectionGuard],
    pub inventory: &'a CommitInventory,
    pub lifecycles: &'a [NativeProjectLifecycleRead],
    pub stopped: &'a AtomicBool,
    pub deadline: Instant,
}
fn keys(value: &Value, required: &[&str], optional: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or(Error::IntegrityFailed)?;
    if required.iter().any(|key| !object.contains_key(*key))
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn number(value: &Value, field: &str) -> Result<u64> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .ok_or(Error::IntegrityFailed)
}
fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or(Error::IntegrityFailed)
}
fn catalog_projects(value: &Value) -> Result<BTreeMap<String, Value>> {
    let mut projects = BTreeMap::new();
    let mut roots = BTreeSet::new();
    for name in ["projects", "removedProjects"] {
        let Some(values) = value.get(name) else {
            if name == "removedProjects" {
                continue;
            }
            return Err(Error::IntegrityFailed);
        };
        for (id, value) in values.as_object().ok_or(Error::IntegrityFailed)? {
            keys(value, &["id", "rootPath", "name", "createdAt"], &[])?;
            let (actual, root) = project(value)?;
            if actual != id
                || !roots.insert(root.to_owned())
                || projects.insert(id.clone(), value.clone()).is_some()
                || projects.len() > MAX_PROJECTS
            {
                return Err(Error::IntegrityFailed);
            }
        }
    }
    Ok(projects)
}
fn catalog_attribution(value: &Value) -> Result<InventoryAttribution> {
    let projects = catalog_projects(value)?;
    let mut resources = BTreeMap::new();
    for value in projects.values() {
        for resource in attribution(value)?.resources {
            resources.insert(resource.identity.clone(), resource);
        }
    }
    Ok(InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: projects.into_keys().collect(),
        },
        resources: resources.into_values().collect(),
    })
}
fn catalog_shape<'a>(projection: &'a Projection, command: &str) -> Result<&'a Value> {
    let value = &projection.value;
    keys(
        value,
        &[
            "revision",
            "commandId",
            "requestDigest",
            "projects",
            "receipt",
            "archivedDigest",
        ],
        &["removedProjects"],
    )?;
    let receipt = value.get("receipt").ok_or(Error::IntegrityFailed)?;
    keys(
        receipt,
        &[
            "commandId",
            "projectId",
            "projectRevision",
            "catalogRevision",
            "duplicate",
            "executionAvailable",
        ],
        &[],
    )?;
    let id = text(receipt, "projectId")?;
    let selected = value
        .get("projects")
        .and_then(|v| v.get(id))
        .ok_or(Error::IntegrityFailed)?;
    if projection.revision == 0
        || projection.revision > i64::MAX as u64
        || number(value, "revision")? != projection.revision
        || text(value, "commandId")? != command
        || text(receipt, "commandId")? != command
        || !hash(text(value, "requestDigest")?)
        || number(receipt, "catalogRevision")? != projection.revision
        || number(receipt, "projectRevision")? == 0
        || receipt.get("duplicate") != Some(&Value::Bool(false))
        || receipt.get("executionAvailable") != Some(&Value::Bool(false))
        || value
            .get("archivedDigest")
            .is_none_or(|v| !v.is_null() && v.as_str().is_none_or(|v| !hash(v)))
        || project(selected)?.0 != id
        || catalog_projects(value)?.is_empty()
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(selected)
}
fn catalog_original(
    c: &Connection,
    key: &[u8; 32],
    original: &OriginalRow,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<CommandEvidence> {
    if original.key != CATALOG {
        return Err(Error::IdempotencyConflict);
    }
    let result: CommitResult = serde_json::from_str(&original.result_json)?;
    let projection = Projection {
        revision: result.revision,
        value: serde_json::from_str(&original.projection_json)?,
    };
    let selected = catalog_shape(&projection, &original.command)?;
    let expected = attribution(selected)?;
    let inventory = inventory_in(c, &original.command, charge)?.ok_or(Error::IntegrityFailed)?;
    let catalog = catalog_attribution(&projection.value)?;
    if inventory.primary != catalog
        || inventory.command != catalog
        || inventory.companions.get(ACTIVE) != Some(&expected)
        || inventory.events != [expected]
        || original.events.len() != 1
    {
        return Err(Error::IntegrityFailed);
    }
    let event = &original.events[0].0;
    if event.project_id != "application:projects"
        || event.kind != "localProjectSelected"
        || Some(&event.payload) != projection.value.get("receipt")
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        CATALOG,
        &original.command,
        &projection,
        charge,
    )?;
    inventory::census_relations::authenticate(
        c,
        InventoryRecordKind::Event,
        &event.sequence.to_string(),
        &original.command,
        charge,
    )?;
    charge(0)?;
    Ok(CommandEvidence {
        projection: projection.value,
        result,
        events: vec![event.clone()],
    })
}
pub(crate) fn authenticate_catalog(
    c: &Connection,
    key: &[u8; 32],
    projection: &Projection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let original = original_bounded(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    let evidence = catalog_original(c, key, &original, charge)?;
    if evidence.result.revision != projection.revision || evidence.projection != projection.value {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
pub(crate) fn authenticate_archive(
    c: &Connection,
    key: &[u8; 32],
    project_id: Uuid,
    projection: &Projection,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    keys(&projection.value, &["revision", "commandId", "state"], &[])?;
    if projection.revision == 0
        || number(&projection.value, "revision")? != projection.revision
        || text(&projection.value, "commandId")? != command
    {
        return Err(Error::IntegrityFailed);
    }
    let state = projection
        .value
        .get("state")
        .ok_or(Error::IntegrityFailed)?;
    let active = Projection {
        revision: state
            .pointer("/snapshot/revision")
            .and_then(Value::as_u64)
            .ok_or(Error::IntegrityFailed)?,
        value: state.clone(),
    };
    let p = selected(&active)?;
    if project(p)?.0 != project_id.to_string() {
        return Err(Error::IntegrityFailed);
    }
    let original = original_bounded(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    let evidence = catalog_original(c, key, &original, charge)?;
    if evidence
        .projection
        .get("archivedDigest")
        .and_then(Value::as_str)
        .is_none_or(|v| !hash(v))
        || catalog_projects(&evidence.projection)?.get(&project_id.to_string()) != Some(p)
    {
        return Err(Error::IntegrityFailed);
    }
    let name = format!("desktop.project-state.v1:{project_id}");
    let inventory = inventory_in(c, command, charge)?.ok_or(Error::IntegrityFailed)?;
    if inventory.companions.get(&name) != Some(&attribution(p)?) {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate(c, key, CATALOG, command, &name, projection, charge)
}
fn learning(project: Uuid) -> BTreeMap<String, Value> {
    BTreeMap::from([
        (
            format!("learning.review.settings.v1.{project}"),
            serde_json::json!({"format":1,"project":project,"revision":1,"enabled":false,"originalRequest":null}),
        ),
        (
            format!("learning.review.quota.v1.{project}"),
            serde_json::json!({"format":1,"project":project,"revision":1,"clockHighWaterMs":0,"reservations":[]}),
        ),
        (
            format!("learning.review.catalog.v1.{project}.head"),
            serde_json::json!({"format":1,"project":project,"revision":1,"next":0}),
        ),
        (
            format!("project.learning-evaluations.v1.{project}"),
            serde_json::json!({"revision":1,"records":[],"active":null,"previous":[]}),
        ),
    ])
}
fn fresh_state(project: &Value, revision: u64, digest: &Value) -> Value {
    let capabilities = [
        ("simulation", "Coordination simulation", "available", "Exercise plan approval, evidence, context receipts, fencing and replay without provider inference."),
        ("native", "Native agent execution", "unverified", "Runtime discovery is read-only. Billing, containment and all six role combinations still require qualification."),
        ("integration", "Apply combined changes", "unavailable", "Exact artifact integration and destination reconciliation are not implemented yet."),
        ("continuity", "Verified provider handoff", "unavailable", "Native resume and verified cross-provider continuation require adapter qualification."),
        ("skills", "Skills and approved learning", "unavailable", "Immutable bundles, evaluation and promotion are later implementation milestones."),
    ].into_iter().map(|(id,name,status,detail)| serde_json::json!({"id":id,"name":name,"status":status,"detail":detail})).collect::<Vec<_>>();
    serde_json::json!({"snapshot":{"revision":revision,"mode":"simulation","storage":"encrypted","project":project,"team":null,"events":[],"deliveries":[],"capabilities":capabilities},"lastCommandDigest":digest,"eventWatermark":0})
}
fn validate_fresh(
    input: &NativeDesktopSelectionTransition<'_>,
    read: &NativeDesktopSelectionRead,
    next: &Projection,
) -> Result<BTreeSet<Uuid>> {
    let destination = catalog_shape(next, input.command)?;
    let destination_id =
        Uuid::parse_str(project(destination)?.0).map_err(|_| Error::IntegrityFailed)?;
    if read.destination != Some(destination_id) || input.guards.is_empty() || input.guards.len() > 2
    {
        return Err(Error::InvalidInput);
    }
    let old_revision = read.catalog.as_ref().map_or(0, |v| v.revision);
    if next.revision != old_revision.checked_add(1).ok_or(Error::InvalidInput)? {
        return Err(Error::IntegrityFailed);
    }
    let mut old = read
        .catalog
        .as_ref()
        .map(|v| catalog_projects(&v.value))
        .transpose()?
        .unwrap_or_default();
    let selected_before = read.active.as_ref().map(selected).transpose()?;
    let selected_id = selected_before
        .map(project)
        .transpose()?
        .map(|(id, _)| Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed))
        .transpose()?;
    if let Some(p) = selected_before {
        let id = project(p)?.0;
        if old.get(id).is_some_and(|v| v != p) {
            return Err(Error::IntegrityFailed);
        }
        old.insert(id.into(), p.clone());
    }
    let all = catalog_projects(&next.value)?;
    let is_new = !old.contains_key(&destination_id.to_string());
    let mut expected_all = old.clone();
    expected_all.insert(destination_id.to_string(), destination.clone());
    if all != expected_all {
        return Err(Error::IntegrityFailed);
    }
    let live = next
        .value
        .get("projects")
        .and_then(Value::as_object)
        .ok_or(Error::IntegrityFailed)?;
    let mut previous_live = read
        .catalog
        .as_ref()
        .and_then(|v| v.value.get("projects"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(p) = selected_before {
        previous_live.insert(project(p)?.0.into(), p.clone());
    }
    let removed: Vec<_> = previous_live
        .keys()
        .filter(|id| !live.contains_key(*id))
        .collect();
    if removed.len() > 1
        || (!removed.is_empty() && selected_id != Some(destination_id))
        || live
            .iter()
            .any(|(id, _)| !previous_live.contains_key(id) && id != &destination_id.to_string())
    {
        return Err(Error::IntegrityFailed);
    }
    let mut required = BTreeSet::from([destination_id]);
    if let Some(id) = selected_id {
        required.insert(id);
    }
    for id in removed {
        required.insert(Uuid::parse_str(id).map_err(|_| Error::IntegrityFailed)?);
    }
    if read.archives.keys().copied().collect::<BTreeSet<_>>()
        != selected_id.into_iter().chain([destination_id]).collect()
    {
        return Err(Error::IntegrityFailed);
    }
    let active = input
        .updates
        .iter()
        .find(|u| u.key == ACTIVE)
        .ok_or(Error::InvalidInput)?;
    let active_revision = read.active.as_ref().map_or(0, |p| p.revision);
    let active_next = Projection {
        revision: active_revision.checked_add(1).ok_or(Error::InvalidInput)?,
        value: active.value.clone(),
    };
    if active.expected_revision != active_revision
        || selected(&active_next)? != destination
        || active.value.get("lastCommandDigest") != next.value.get("requestDigest")
        || next
            .value
            .pointer("/receipt/projectRevision")
            .and_then(Value::as_u64)
            != Some(active_next.revision)
    {
        return Err(Error::IntegrityFailed);
    }
    let mut allowed = BTreeMap::from([(ACTIVE.to_string(), attribution(destination)?)]);
    let mut expected_guards = vec![input.guards[0].clone()];
    if input.guards[0].key != "execution.authority.v1" || input.guards[0].expected_revision == 0 {
        return Err(Error::InvalidInput);
    }
    let mut prior_state = if selected_id == Some(destination_id) {
        read.active
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .value
            .clone()
    } else if is_new {
        if read.archives.get(&destination_id) != Some(&None) {
            return Err(Error::IntegrityFailed);
        }
        fresh_state(
            destination,
            active_next.revision,
            next.value
                .get("requestDigest")
                .ok_or(Error::IntegrityFailed)?,
        )
    } else {
        let archive = read
            .archives
            .get(&destination_id)
            .and_then(Option::as_ref)
            .ok_or(Error::IntegrityFailed)?;
        expected_guards.push(ProjectionGuard {
            key: format!("desktop.project-state.v1:{destination_id}"),
            expected_revision: archive.revision,
        });
        archive
            .value
            .get("state")
            .ok_or(Error::IntegrityFailed)?
            .clone()
    };
    prior_state["snapshot"]["revision"] = Value::from(active_next.revision);
    prior_state["lastCommandDigest"] = next
        .value
        .get("requestDigest")
        .ok_or(Error::IntegrityFailed)?
        .clone();
    if active.value != prior_state || input.guards != expected_guards {
        return Err(Error::IntegrityFailed);
    }
    if let Some(leaving) = selected_before.filter(|_| selected_id != Some(destination_id)) {
        let id = selected_id.ok_or(Error::IntegrityFailed)?;
        let name = format!("desktop.project-state.v1:{id}");
        let update = input
            .updates
            .iter()
            .find(|u| u.key == name)
            .ok_or(Error::InvalidInput)?;
        let revision = read
            .archives
            .get(&id)
            .ok_or(Error::IntegrityFailed)?
            .as_ref()
            .map_or(0, |p| p.revision);
        if update.expected_revision != revision
            || update.value
                != serde_json::json!({"revision":revision.checked_add(1).ok_or(Error::InvalidInput)?,"commandId":input.command,"state":read.active.as_ref().ok_or(Error::IntegrityFailed)?.value})
            || next
                .value
                .get("archivedDigest")
                .and_then(Value::as_str)
                .is_none_or(|v| !hash(v))
        {
            return Err(Error::IntegrityFailed);
        }
        allowed.insert(name, attribution(leaving)?);
    } else if next.value.get("archivedDigest") != Some(&Value::Null) {
        return Err(Error::IntegrityFailed);
    }
    if is_new {
        for (name, value) in learning(destination_id) {
            let update = input
                .updates
                .iter()
                .find(|u| u.key == name)
                .ok_or(Error::InvalidInput)?;
            if update.expected_revision != 0 || update.value != value {
                return Err(Error::IntegrityFailed);
            }
            allowed.insert(
                name,
                InventoryAttribution::project(destination_id.to_string()),
            );
        }
    }
    if input.updates.len() != allowed.len()
        || input
            .updates
            .iter()
            .map(|v| v.key.as_str())
            .collect::<BTreeSet<_>>()
            .len()
            != allowed.len()
        || input.updates.iter().any(|u| !allowed.contains_key(&u.key))
        || input.inventory.companions != allowed
        || input.inventory.primary != catalog_attribution(&next.value)?
        || input.inventory.command != input.inventory.primary
        || input.inventory.events != [attribution(destination)?]
        || input.events.len() != 1
        || input.events[0].project_id != "application:projects"
        || input.events[0].kind != "localProjectSelected"
        || Some(&input.events[0].payload) != next.value.get("receipt")
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(required)
}
impl Store {
    /// Read-only original receipt. A missing public row with retained private
    /// evidence is corruption, never permission to create another selection.
    pub fn read_native_desktop_selection_original(
        &self,
        command: &str,
    ) -> Result<Option<CommandEvidence>> {
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut budget = Budget::new();
        let result = original_bounded(&tx, command, &mut |n| budget.charge(n))?
            .map(|original| catalog_original(&tx, &self.key, &original, &mut |n| budget.charge(n)))
            .transpose()?;
        budget.charge(0)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn commit_native_desktop_selection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        input: NativeDesktopSelectionTransition<'_>,
    ) -> Result<CommitResult> {
        self.validate_dispatch_guard(gate)?;
        let revision = number(input.value, "revision")?;
        let expected_revision = revision.checked_sub(1).ok_or(Error::InvalidInput)?;
        let prepared = PreparedCommit::new(
            CATALOG,
            expected_revision,
            input.command,
            input.value,
            input.events,
            input.updates,
            input.guards,
            Some(input.inventory),
            0,
        )?;
        let mut c = self.lock()?;
        let before = crate::namespace_initialization::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut budget = Budget::new();
        if let Some(original) = original_bounded(&tx, input.command, &mut |n| budget.charge(n))? {
            let mut evidence =
                catalog_original(&tx, &self.key, &original, &mut |n| budget.charge(n))?;
            authenticate_guarded_witness_charged(&tx, &self.key, &prepared, &mut |n| {
                budget.charge(n)
            })?;
            evidence.result.duplicate = true;
            budget.charge(0)?;
            tx.commit()?;
            return Ok(evidence.result);
        }
        let read =
            self.require_native_desktop_selection_in(&tx, input.source, &mut |n| budget.charge(n))?;
        let next = Projection {
            revision,
            value: input.value.clone(),
        };
        let projects = validate_fresh(&input, &read, &next)?;
        if input.lifecycles.len() != projects.len()
            || input
                .lifecycles
                .iter()
                .map(|v| v.project())
                .collect::<BTreeSet<_>>()
                != projects
        {
            return Err(Error::InvalidInput);
        }
        let destination = read.destination.ok_or(Error::IntegrityFailed)?;
        let was_known = read
            .catalog
            .as_ref()
            .map(|p| {
                catalog_projects(&p.value).map(|all| all.contains_key(&destination.to_string()))
            })
            .transpose()?
            .unwrap_or(false)
            || read
                .active
                .as_ref()
                .and_then(|p| p.value.pointer("/snapshot/project/id"))
                .and_then(Value::as_str)
                == Some(destination.to_string().as_str());
        for expected in input.lifecycles {
            let current =
                self.require_native_project_lifecycle_in(&tx, expected.project(), &mut |n| {
                    budget.charge(n)
                })?;
            if current != *expected
                || current.state() != NativeProjectLifecycleState::Active
                || (!was_known && current.project() == destination && !current.proven_absent())
            {
                return Err(Error::IntegrityFailed);
            }
        }
        budget.charge(0)?;
        if input.stopped.load(Ordering::Acquire) || Instant::now() >= input.deadline {
            #[cfg(any(test, feature = "fault-injection"))]
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!(
                "project selection final live check refused: stopped_now={} deadline_elapsed_now={}\n",
                input.stopped.load(Ordering::Acquire),
                Instant::now() >= input.deadline
            ));
            return Err(Error::InvalidInput);
        }
        let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        self.advance_namespace_cache_after_native_commit(&c, before, input.command);
        Ok(result)
    }
}

#[cfg(test)]
#[path = "execution_receipts_desktop_selection_tests.rs"]
mod tests;
