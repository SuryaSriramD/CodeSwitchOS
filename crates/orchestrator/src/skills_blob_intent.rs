//! Project-owned expected bundle reference before the first native import put.
//! This immutable intent supplies reachability evidence, never source or retry authority.
use super::*;
use codeswitch_storage::{CommitInventory, InventoryOwnership, InventoryResource};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    format: u32,
    request: SkillImportRequest,
    next_head_digest: String,
    core_instance: Uuid,
    core_generation: u64,
    lifecycle_generation: u64,
    lifecycle_revision: u64,
    blob: BlobRef,
    guards: Vec<ProjectionGuard>,
}
fn locator(project: Uuid, request: Uuid) -> String {
    format!("project.skills.blob-intent.v1.{project}.{request}")
}
fn command(project: Uuid, request: Uuid) -> String {
    format!("project-skills-blob-intent:v1:{project}:{request}")
}
fn inventory(project: Uuid, blob: &BlobRef) -> CommitInventory {
    let mut inventory = CommitInventory::project(&project.to_string(), 1);
    inventory.primary.resources = vec![InventoryResource::blob(blob)];
    inventory.command.resources = inventory.primary.resources.clone();
    inventory.events[0].resources = inventory.primary.resources.clone();
    inventory
}
fn event(project: Uuid, value: &serde_json::Value) -> NewEvent {
    NewEvent::new(
        project.to_string(),
        "projectSkillsBlobIntentV1",
        value.clone(),
    )
}

/// The caller already recovered any exact final receipt, validated its actual
/// retained preview and current scope, and holds this guard through put/final SQL.
pub(super) fn retain(
    service: &CoordinatorService,
    session: &CoreSession,
    dispatch: &DispatchGuard<'_>,
    head: &Head,
    blob: &BlobRef,
    lifecycle: &crate::project_lifecycle::ActiveProjectFence,
    guards: &[ProjectionGuard],
) -> Result<()> {
    service
        .store
        .validate_dispatch_guard(dispatch)
        .map_err(persist)?;
    let SkillMutation::Import(request) = &head.mutation else {
        return Err(invalid());
    };
    validate_head(head)?;
    let version = head
        .versions
        .get(&request.reference.bundle_hash)
        .ok_or_else(invalid)?;
    if version.blob != *blob || version.reference != request.reference {
        return Err(invalid());
    }
    let mut intent = Intent {
        format: 1,
        request: request.clone(),
        next_head_digest: sha(&serde_json::to_vec(head).map_err(persist)?),
        core_instance: session.instance(),
        core_generation: session.generation(),
        lifecycle_generation: lifecycle.generation,
        lifecycle_revision: lifecycle.projection_guard.expected_revision,
        blob: blob.clone(),
        guards: guards.to_vec(),
    };
    let key = locator(head.project_id, request.command_id);
    let original = command(head.project_id, request.command_id);
    let saved = read(&service.store, dispatch, &key, &original, head.project_id)?;
    if let Some(saved) = &saved {
        // Saved guards authenticate that original recipe. This call's actual
        // current Core/lifecycle/source checks remain independent and mandatory.
        let prior: Intent = serde_json::from_value(saved.clone()).map_err(persist)?;
        intent.guards = prior.guards;
    }
    let value = json(&intent)?;
    if saved.as_ref().is_some_and(|saved| saved != &value) {
        return Err(invalid());
    }
    if saved.is_none() {
        service
            .store
            .commit_with_inventory_with_dispatch(
                dispatch,
                &key,
                0,
                &original,
                &value,
                &[event(head.project_id, &value)],
                &[],
                guards,
                &inventory(head.project_id, blob),
            )
            .map_err(persist)?;
    }
    if read(&service.store, dispatch, &key, &original, head.project_id)? != Some(value) {
        return Err(invalid());
    }
    service
        .store
        .validate_dispatch_guard(dispatch)
        .map_err(persist)?;
    #[cfg(test)]
    if FAIL_AFTER_INTENT.replace(false) {
        return Err(Error::Persistence(
            "synthetic lost skill intent reply".into(),
        ));
    }
    Ok(())
}

fn read(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    key: &str,
    original: &str,
    project: Uuid,
) -> Result<Option<serde_json::Value>> {
    // Fixed immutable original is checked even when the mutable head is absent.
    // Original/inventory/commit-only damage cannot be interpreted as new work.
    let saved = store
        .authenticated_command_projection(key, original)
        .map_err(persist)?;
    let current = store
        .authenticated_latest_projection(key)
        .map_err(persist)?;
    match (saved, current) {
        (None, None) => Ok(None),
        (Some(saved), Some(current))
            if current.command_id == original
                && current.result == saved.result
                && saved.result.revision == 1
                && saved.result.first_sequence.is_some()
                && saved.result.first_sequence == saved.result.last_sequence
                && saved.ownership == InventoryOwnership::project(project.to_string())
                && current.ownership == saved.ownership
                && current.projection == saved.projection =>
        {
            let intent: Intent =
                serde_json::from_value(saved.projection.clone()).map_err(persist)?;
            if intent.format != 1
                || intent.request.scope.expected_project_id != project
                || locator(project, intent.request.command_id) != key
                || command(project, intent.request.command_id) != original
            {
                return Err(invalid());
            }
            validate_mutation(&SkillMutation::Import(intent.request.clone()))?;
            // Read-only exact original P/Q/event-schema/private-footprint check.
            // Current execution state is not substituted for immutable guards,
            // and pre-v9 historical membership is never a fresh put permission.
            store
                .observe_inventoried_commit_with_dispatch(
                    dispatch,
                    key,
                    0,
                    original,
                    &saved.projection,
                    &[event(project, &saved.projection)],
                    &intent.guards,
                    &inventory(project, &intent.blob),
                )
                .map_err(persist)?;
            Ok(Some(saved.projection))
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
thread_local! { static FAIL_AFTER_INTENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
pub(super) fn fail_after_intent() {
    FAIL_AFTER_INTENT.set(true);
}
