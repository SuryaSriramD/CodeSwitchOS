use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryResource, InventoryResourceKind,
};

pub(crate) fn edge_key(id: Uuid) -> String {
    format!("artifact.dependency.v1.{id}")
}
pub(crate) fn domain(id: Uuid) -> String {
    format!("artifact-dependency:{id}")
}
fn command_key(id: Uuid) -> String {
    format!("artifact-dependency-command:{id}")
}
pub(crate) fn edge_id(scope: &DependencyScope) -> Uuid {
    consumer_edge_id(
        scope.selection.expected_project_id,
        scope.selection.expected_team_id,
        scope.consumer_assignment_id,
        scope.consumer_assignment_generation,
    )
}
pub(crate) fn consumer_edge_id(project: Uuid, team: Uuid, consumer: Uuid, generation: u64) -> Uuid {
    let text =
        format!("CodeSwitchOS/artifact-dependency/v1/{project}/{team}/{consumer}/{generation}");
    let hash = Sha256::digest(text.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn validate_record(record: &DependencyVersionRecord) -> Result<()> {
    validate_command(&record.command)?;
    validate_pin(&record.selection)?;
    bounded(record, MAX_RECORD)?;
    let scope = &record.command.scope;
    if record.revision
        != record
            .command
            .expected_revision
            .checked_add(1)
            .ok_or_else(invalid)?
        || record.edge_id != edge_id(scope)
        || record.selection.edge_id != record.edge_id
        || record.selection.revision > record.revision
        || record.provenance.actor != CheckProvenanceActor::User
        || record.provenance.core_instance.is_nil()
        || record.provenance.core_generation == 0
        || record.execution_available
        || record.artifact_source.job_id.is_nil()
        || record.artifact_source.workspace_id.is_nil()
        || record.artifact_source.baseline.capture_id.is_nil()
        || record.artifact_source.baseline.revision != 1
        || !hash(&record.artifact_source.baseline.snapshot_id)
        || !hash(&record.artifact_source.baseline.capture_digest)
    {
        return Err(invalid());
    }
    source_valid(&record.artifact_source.publication)?;
    source_valid(&record.artifact_source.baseline.source)?;
    let valid = match &record.command.operation {
        DependencyVersionOperation::Select { artifact } => {
            record.state == DependencyVersionState::Selected
                && record.selection.revision == record.revision
                && record.selection.command_id == record.command.command_id
                && record.selection.artifact == *artifact
        }
        DependencyVersionOperation::Withdraw { expected } => {
            record.state == DependencyVersionState::Withdrawn
                && record.selection == *expected
                && record.selection.revision < record.revision
        }
        DependencyVersionOperation::Invalidate { expected, .. } => {
            record.state == DependencyVersionState::Invalidated
                && record.selection == *expected
                && record.selection.revision < record.revision
        }
    };
    if !valid {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn read_receipt(
    store: &Store,
    edge: Uuid,
    command: Uuid,
) -> Result<Option<DependencyVersionReceipt>> {
    #[cfg(test)]
    if hooks::MISSING_RECEIPT.get() == Some(command) {
        return Ok(None);
    }
    let Some(evidence) = store
        .load_command_evidence(&edge_key(edge), &command_key(command))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let record: DependencyVersionRecord =
        serde_json::from_value(evidence.projection.clone()).map_err(|_| invalid())?;
    validate_record(&record)?;
    let event = evidence.events.first().ok_or_else(invalid)?;
    if record.edge_id != edge
        || record.command.command_id != command
        || evidence.result.revision != record.revision
        || evidence.result.duplicate
        || evidence.events.len() != 1
        || event.project_id != domain(edge)
        || event.kind != "artifactDependencyChanged"
        || event.payload != evidence.projection
        || event.sequence == 0
        || Uuid::parse_str(&event.id).is_err()
    {
        return Err(invalid());
    }
    Ok(Some(DependencyVersionReceipt {
        source: CheckSource {
            command_id: command_key(command),
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: record.revision,
        },
        record,
        duplicate: true,
    }))
}
pub(crate) fn read_head(store: &Store, edge: Uuid) -> Result<Option<DependencyVersionReceipt>> {
    let projection = super::projection(store, &edge_key(edge))?;
    let latest = store.latest_command_id(&edge_key(edge)).map_err(persist)?;
    let Some(projection) = projection else {
        if latest.is_some()
            || !store
                .replay(&domain(edge), 0, 1)
                .map_err(persist)?
                .is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    let record: DependencyVersionRecord =
        serde_json::from_value(projection.value.clone()).map_err(|_| invalid())?;
    validate_record(&record)?;
    if record.edge_id != edge
        || record.revision != projection.revision
        || latest.as_deref() != Some(command_key(record.command.command_id).as_str())
    {
        return Err(invalid());
    }
    let saved = read_receipt(store, edge, record.command.command_id)?.ok_or_else(invalid)?;
    if json(&saved.record)? != projection.value
        || !store
            .replay(&domain(edge), saved.source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    if record.selection.revision < record.revision {
        let selected =
            read_receipt(store, edge, record.selection.command_id)?.ok_or_else(invalid)?;
        if selected.record.state != DependencyVersionState::Selected
            || selected.record.selection != record.selection
            || selected.record.artifact_source != record.artifact_source
            || selected.source.event_sequence >= saved.source.event_sequence
            || immutable_scope(&selected.record.command.scope)?
                != immutable_scope(&record.command.scope)?
        {
            return Err(invalid());
        }
    }
    Ok(Some(saved))
}
pub(super) fn commit(
    store: &Store,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    record: &DependencyVersionRecord,
    guards: &[ProjectionGuard],
) -> Result<DependencyVersionReceipt> {
    validate_record(record)?;
    let value = json(record)?;
    let guards = crate::worker_repository_input::unique_guards(guards.to_vec())?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &edge_key(record.edge_id),
            record.command.expected_revision,
            &command_key(record.command.command_id),
            &value,
            &[NewEvent::new(
                domain(record.edge_id),
                "artifactDependencyChanged",
                value.clone(),
            )],
            &[],
            &guards,
            &inventory(record),
        )
        .map_err(persist)?;
    #[cfg(test)]
    if hooks::LOST_ACK.replace(false) {
        return Err(persist("Synthetic lost dependency acknowledgment"));
    }
    let mut saved =
        read_receipt(store, record.edge_id, record.command.command_id)?.ok_or_else(invalid)?;
    saved.duplicate = false;
    Ok(saved)
}

// Fresh dependency statement only, from the validated scope/source in change_user.
// Logical references preserve lineage; they are not ownership of the referenced
// objects, physical BlobRefs, cleanup authority or historical backfill.
fn inventory(record: &DependencyVersionRecord) -> CommitInventory {
    let mut attribution = InventoryAttribution::project(
        record
            .command
            .scope
            .selection
            .expected_project_id
            .to_string(),
    );
    attribution.resources = [
        format!(
            "worker.artifact.journal.v1.{}",
            record.selection.artifact.artifact_id
        ),
        format!(
            "workspace.managed.repository.v1:{}",
            record.artifact_source.workspace_id
        ),
        format!(
            "workspace.capture.v1.{}",
            record.artifact_source.baseline.capture_id
        ),
        format!("workspace.preparation.v1.{}", record.artifact_source.job_id),
    ]
    .into_iter()
    .collect::<std::collections::BTreeSet<_>>()
    .into_iter()
    .map(|identity| InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity,
        bytes: None,
    })
    .collect();
    CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: Default::default(),
        events: vec![attribution],
    }
}
