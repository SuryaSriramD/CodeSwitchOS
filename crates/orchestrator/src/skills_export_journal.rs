//! Three fixed original stages; immutable receipts are observations, never replay grants.
use super::*;
use codeswitch_storage::{CommitInventory, InventoryOwnership, InventoryResource};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Intent {
    pub request: SkillSaveRequest,
    pub source: SkillSource,
    pub blob: BlobRef,
    pub file_count: usize,
    pub raw_bytes: usize,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub lifecycle_generation: u64,
    pub lifecycle_revision: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    Prepared,
    WriteClaimed,
    Cancelled,
    Saved,
    RecoveryRequired,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub format: u32,
    pub revision: u64,
    pub intent: Intent,
    pub stage: Stage,
    pub previous_digest: Option<String>,
    pub file_name: Option<String>,
    pub written_bytes: u64,
    pub guards: Vec<ProjectionGuard>,
}
pub(super) fn key(request: &SkillSaveRequest) -> String {
    format!(
        "project.skills.export.v1.{}.{}",
        request.scope.expected_project_id, request.save_request_id
    )
}
fn command(request: &SkillSaveRequest, revision: u64) -> String {
    format!(
        "project-skills-export:v1:{}:{}:{revision}",
        request.scope.expected_project_id, request.save_request_id
    )
}
fn inventory(record: &Record) -> CommitInventory {
    let mut i = CommitInventory::project(
        &record.intent.request.scope.expected_project_id.to_string(),
        1,
    );
    // Only the application-owned source blob is reachable here. The selected
    // user-owned output is never an application cleanup resource.
    i.primary.resources = vec![InventoryResource::blob(&record.intent.blob)];
    i.command.resources = i.primary.resources.clone();
    i.events[0].resources = i.primary.resources.clone();
    i
}
fn event(record: &Record, value: &serde_json::Value) -> NewEvent {
    NewEvent::new(
        record.intent.request.scope.expected_project_id.to_string(),
        "projectSkillsExportV1",
        value.clone(),
    )
}
fn validate(record: &Record) -> Result<()> {
    let i = &record.intent;
    validate_request(&i.request)?;
    if record.format != 1
        || !(1..=3).contains(&record.revision)
        || i.core_instance.is_nil()
        || i.core_generation == 0
        || i.source.revision != i.request.expected_registry_revision
        || i.source.command_id.is_empty()
        || i.source.command_id.len() > 256
        || i.source.event_id.is_empty()
        || i.source.event_id.len() > 256
        || i.source.event_sequence == 0
        || !digest(&i.blob.hash)
        || i.blob.size == 0
        || i.blob.size > 24 * 1024 * 1024
        || i.file_count == 0
        || i.file_count > 1024
        || i.raw_bytes > 16 * 1024 * 1024
        || record.written_bytes > i.blob.size
        || record.guards.len() != 4
        || serde_json::to_vec(record).map_err(persist)?.len() > 64 * 1024
    {
        return Err(invalid());
    }
    let project = i.request.scope.expected_project_id;
    let guards: BTreeMap<_, _> = record
        .guards
        .iter()
        .map(|g| (g.key.as_str(), g.expected_revision))
        .collect();
    if guards.len() != 4
        || !guards.contains_key(execution::KEY)
        || guards.get(PROJECTION_KEY) != Some(&i.request.scope.expected_project_revision)
        || guards.get(format!("skill-registry:{project}").as_str()) != Some(&i.source.revision)
        || guards.get(crate::project_lifecycle::project_lifecycle_key(project).as_str())
            != Some(&i.lifecycle_revision)
        || record
            .file_name
            .as_ref()
            .is_some_and(|name| !valid_name(name))
    {
        return Err(invalid());
    }
    let shape = match (record.revision, record.stage) {
        (1, Stage::Prepared) => {
            record.previous_digest.is_none()
                && record.file_name.is_none()
                && record.written_bytes == 0
        }
        (2, Stage::Cancelled) => record.file_name.is_none() && record.written_bytes == 0,
        (2, Stage::WriteClaimed) => record.file_name.is_some() && record.written_bytes == 0,
        (3, Stage::Saved) => record.file_name.is_some() && record.written_bytes == i.blob.size,
        (3, Stage::RecoveryRequired) => record.file_name.is_some(),
        _ => false,
    };
    if !shape
        || (record.revision > 1 && !record.previous_digest.as_ref().is_some_and(|d| digest(d)))
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn record_digest(record: &Record) -> Result<String> {
    Ok(sha(&serde_json::to_vec(record).map_err(persist)?))
}
pub(super) fn next(
    prior: &Record,
    stage: Stage,
    file_name: Option<String>,
    written_bytes: u64,
    guards: Vec<ProjectionGuard>,
) -> Result<Record> {
    let record = Record {
        format: 1,
        revision: prior.revision + 1,
        intent: prior.intent.clone(),
        stage,
        previous_digest: Some(record_digest(prior)?),
        file_name,
        written_bytes,
        guards,
    };
    validate(&record)?;
    Ok(record)
}
/// Fixed originals are checked even when their latest head is absent. No missing
/// stage may become a reusable request. Each retained original is independently
/// checked against its original P/Q, footprint and exact schema-one event.
pub(super) fn read(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    request: &SkillSaveRequest,
) -> Result<Option<Record>> {
    store.validate_dispatch_guard(dispatch).map_err(persist)?;
    validate_request(request)?;
    let key = key(request);
    let mut prior: Option<Record> = None;
    let mut last = None;
    let mut absent = false;
    for revision in 1..=3 {
        let command = command(request, revision);
        let original = store
            .authenticated_command_projection(&key, &command)
            .map_err(persist)?;
        let Some(original) = original else {
            absent = true;
            continue;
        };
        if absent
            || original.result.revision != revision
            || original.result.first_sequence.is_none()
            || original.result.first_sequence != original.result.last_sequence
            || original.ownership
                != InventoryOwnership::project(request.scope.expected_project_id.to_string())
            || serde_json::to_vec(&original.projection)
                .map_err(persist)?
                .len()
                > 64 * 1024
        {
            return Err(invalid());
        }
        let record: Record =
            serde_json::from_value(original.projection.clone()).map_err(persist)?;
        validate(&record)?;
        if record.intent.request != *request || record.revision != revision {
            return Err(invalid());
        }
        if let Some(p) = &prior {
            if record.intent != p.intent
                || record.previous_digest != Some(record_digest(p)?)
                || (revision == 3
                    && (p.stage != Stage::WriteClaimed || record.file_name != p.file_name))
            {
                return Err(invalid());
            }
        }
        store
            .observe_inventoried_commit_with_dispatch(
                dispatch,
                &key,
                revision - 1,
                &command,
                &original.projection,
                &[event(&record, &original.projection)],
                &record.guards,
                &inventory(&record),
            )
            .map_err(persist)?;
        prior = Some(record);
        last = Some((command, original));
    }
    let current = store
        .authenticated_latest_projection(&key)
        .map_err(persist)?;
    match (last, current) {
        (None, None) => Ok(None),
        (Some((command, original)), Some(current))
            if current.command_id == command
                && current.projection == original.projection
                && current.ownership == original.ownership
                && current.result == original.result =>
        {
            Ok(prior)
        }
        _ => Err(invalid()),
    }
}
pub(super) fn commit(store: &Store, dispatch: &DispatchGuard<'_>, record: &Record) -> Result<()> {
    validate(record)?;
    let value = json(record)?;
    let result = store
        .commit_with_inventory_with_dispatch(
            dispatch,
            &key(&record.intent.request),
            record.revision - 1,
            &command(&record.intent.request, record.revision),
            &value,
            &[event(record, &value)],
            &[],
            &record.guards,
            &inventory(record),
        )
        .map_err(persist)?;
    if result.duplicate || result.revision != record.revision {
        return Err(invalid());
    }
    #[cfg(test)]
    if LOST_REVISION.get() == record.revision {
        LOST_REVISION.set(0);
        return Err(persist("synthetic lost Skills save ACK"));
    }
    if read(store, dispatch, &record.intent.request)? != Some(record.clone()) {
        return Err(invalid());
    }
    Ok(())
}
#[cfg(test)]
thread_local! { pub(super) static LOST_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

/// Event rows are navigation hints only. Authenticate their exact original
/// range/identity plus every retained stage before exposing a request locator.
pub(super) fn read_event(
    store: &Store,
    dispatch: &DispatchGuard<'_>,
    project: Uuid,
    candidate: &codeswitch_storage::EventRecord,
) -> Result<(u64, Record)> {
    if candidate.project_id != project.to_string()
        || candidate.kind != "projectSkillsExportV1"
        || serde_json::to_vec(&candidate.payload)
            .map_err(persist)?
            .len()
            > 64 * 1024
    {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(candidate.payload.clone()).map_err(persist)?;
    validate(&record)?;
    if record.intent.request.scope.expected_project_id != project {
        return Err(invalid());
    }
    let request = &record.intent.request;
    let latest = read(store, dispatch, request)?.ok_or_else(invalid)?;
    let original = store
        .load_command_evidence(&key(request), &command(request, record.revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if original.projection != candidate.payload
        || original.result.revision != record.revision
        || original.events.len() != 1
        || original.events[0] != *candidate
    {
        return Err(invalid());
    }
    Ok((record.revision, latest))
}
