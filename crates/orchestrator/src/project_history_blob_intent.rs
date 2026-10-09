//! Original expected references before any import blob publication. This is
//! retained ownership evidence, never source bytes, a retry grant or deletion.
use super::*;
use codeswitch_storage::{DispatchGuard, InventoryOwnership};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedDocument {
    id: Uuid,
    blob: BlobRef,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    format: u32,
    request: HistoryImportRequest,
    request_digest: String,
    next_head_digest: String,
    core_instance: Uuid,
    core_generation: u64,
    lifecycle_generation: u64,
    lifecycle_revision: u64,
    documents: Vec<ExpectedDocument>,
    guards: Vec<ProjectionGuard>,
}
fn locator(project: Uuid, request: Uuid) -> String {
    format!("project.history.blob-intent.v1.{project}.{request}")
}
fn command(project: Uuid, request: Uuid) -> String {
    format!("project-history-blob-intent:v1:{project}:{request}")
}

/// Called only after exact final receipt recovery, native preview validation,
/// full next-head construction, and current lifecycle/selection checks. The
/// same original dispatch exclusion remains held through puts and final save.
pub(super) fn retain(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &DispatchGuard<'_>,
    head: &Head,
    preview: &PreparedHistoryPreview,
    lifecycle: &crate::project_lifecycle::ActiveProjectFence,
    guards: &[ProjectionGuard],
) -> Result<()> {
    service
        .store
        .validate_dispatch_guard(gate)
        .map_err(persist)?;
    let HistoryMutationRequest::Import(request) = &head.mutation else {
        return Err(invalid());
    };
    let mut documents = Vec::with_capacity(request.document_ids.len());
    let mut references = BTreeMap::new();
    for id in &request.document_ids {
        let doc = preview
            .documents
            .iter()
            .find(|doc| doc.id == *id)
            .ok_or_else(invalid)?;
        let blob = BlobRef {
            hash: sha(doc.text.as_bytes()),
            size: doc.text.len() as u64,
        };
        if !head.records.values().any(|record| record.blob == blob) {
            return Err(invalid());
        }
        let resource = InventoryResource::blob(&blob);
        if references
            .insert(blob.hash.clone(), resource.clone())
            .is_some_and(|old| old != resource)
        {
            return Err(invalid());
        }
        documents.push(ExpectedDocument { id: *id, blob });
    }
    let mut intent = Intent {
        format: 1,
        request: request.clone(),
        request_digest: head.request_digest.clone(),
        next_head_digest: sha(&serde_json::to_vec(head).map_err(persist)?),
        core_instance: session.instance(),
        core_generation: session.generation(),
        lifecycle_generation: lifecycle.generation,
        lifecycle_revision: lifecycle.projection_guard.expected_revision,
        documents,
        guards: guards.to_vec(),
    };
    let key = locator(head.project_id, request.command_id);
    let original = command(head.project_id, request.command_id);
    // A present original is recovery evidence only. All source, Core and fence
    // checks above still came from this invocation's actual preview and scope.
    let saved = read(&service.store, gate, &key, &original, head.project_id)?;
    if let Some(prior) = &saved {
        // The protected original authenticates its historical guards. Current
        // Core/lifecycle checks remain separate and guard this invocation's puts.
        let original: Intent = serde_json::from_value(prior.clone()).map_err(persist)?;
        intent.guards = original.guards;
    }
    let value = json(&intent)?;
    if saved.as_ref().is_some_and(|saved| saved != &value) {
        return Err(invalid());
    }
    if saved.is_none() {
        let mut inventory = CommitInventory::project(&head.project_id.to_string(), 1);
        inventory.primary.resources = references.into_values().collect();
        inventory.command.resources = inventory.primary.resources.clone();
        inventory.events[0].resources = inventory.primary.resources.clone();
        service
            .store
            .commit_with_inventory_with_dispatch(
                gate,
                &key,
                0,
                &original,
                &value,
                &[NewEvent::new(
                    head.project_id.to_string(),
                    "projectHistoryBlobIntentV1",
                    value.clone(),
                )],
                &[],
                guards,
                &inventory,
            )
            .map_err(persist)?;
    }
    if read(&service.store, gate, &key, &original, head.project_id)? != Some(value) {
        return Err(invalid());
    }
    service
        .store
        .validate_dispatch_guard(gate)
        .map_err(persist)?;
    #[cfg(test)]
    if FAIL_AFTER_INTENT.replace(false) {
        return Err(Error::Persistence(
            "synthetic lost expected-reference reply".into(),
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
    // Always ask for the fixed immutable original, including on missing head.
    // Retained inventory/commit-only evidence therefore refuses a fresh write.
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
                || intent.request.expected_project_id != project
                || locator(project, intent.request.command_id) != key
                || command(project, intent.request.command_id) != original
            {
                return Err(invalid());
            }
            let mut resources = BTreeMap::new();
            for document in &intent.documents {
                let resource = InventoryResource::blob(&document.blob);
                if resources
                    .insert(document.blob.hash.clone(), resource.clone())
                    .is_some_and(|old| old != resource)
                {
                    return Err(invalid());
                }
            }
            let mut inventory = CommitInventory::project(&project.to_string(), 1);
            inventory.primary.resources = resources.into_values().collect();
            inventory.command.resources = inventory.primary.resources.clone();
            inventory.events[0].resources = inventory.primary.resources.clone();
            store
                .observe_inventoried_commit_with_dispatch(
                    dispatch,
                    key,
                    0,
                    original,
                    &saved.projection,
                    &[NewEvent::new(
                        project.to_string(),
                        "projectHistoryBlobIntentV1",
                        saved.projection.clone(),
                    )],
                    &intent.guards,
                    &inventory,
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
