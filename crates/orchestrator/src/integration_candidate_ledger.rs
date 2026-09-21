use super::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Index {
    pub revision: u64,
    pub ids: Vec<Uuid>,
}

pub(super) fn validate_request(r: &IntegrationCandidateRequest) -> Result<()> {
    if !bounded_metadata(r, 8192)?
        || [
            r.command_id,
            r.selection.expected_project_id,
            r.selection.expected_team_id,
        ]
        .iter()
        .any(Uuid::is_nil)
        || [
            r.expected_project_revision,
            r.expected_team_revision,
            r.approved_plan_revision,
            r.selection.expected_selection_revision,
        ]
        .contains(&0)
        || !hash(&r.approved_plan_hash)
        || r.artifacts[0].assignment_id == r.artifacts[1].assignment_id
        || r.artifacts[0].artifact.artifact_id == r.artifacts[1].artifact.artifact_id
    {
        return Err(invalid());
    }
    for pin in &r.artifacts {
        if pin.assignment_id.is_nil()
            || pin.assignment_generation == 0
            || pin.artifact.artifact_id.is_nil()
            || pin.artifact.revision == 0
            || pin.artifact.revision > crate::worker_artifact::MAX_ARTIFACT_VERSIONS
            || [
                &pin.artifact.snapshot_id,
                &pin.artifact.capture_digest,
                &pin.artifact.archive_digest,
                &pin.artifact.working_tree_digest,
            ]
            .iter()
            .any(|s| !hash(s))
        {
            return Err(invalid());
        }
    }
    Ok(())
}
pub(super) fn validate_record(r: &IntegrationCandidateRecord) -> Result<()> {
    validate_request(&r.request)?;
    if !bounded_metadata(r, MAX_INLINE)?
        || r.revision != 1
        || r.candidate_id != r.request.command_id
        || r.request_digest != digest(&r.request)?
        || r.requested_by.core_instance.is_nil()
        || r.requested_by.core_generation == 0
        || !hash(&r.merge_digest)
        || !hash(&r.frozen_record.hash)
        || r.frozen_record.size == 0
        || r.frozen_record.size > MAX_MERGE_RECORD as u64
        || r.execution_available
        || r.conflict_count > SnapshotMergeLimits::default().max_union_paths
        || (r.outcome == IntegrationCandidateOutcome::Clean) != r.candidate.is_some()
        || (r.outcome == IntegrationCandidateOutcome::Clean) != (r.conflict_count == 0)
        || r.inputs.baseline.capture_id.is_nil()
        || r.inputs.baseline.publication.revision != 1
        || [
            &r.inputs.baseline.snapshot_id,
            &r.inputs.baseline.capture_digest,
            &r.inputs.baseline.archive_digest,
            &r.inputs.baseline.record_digest,
            &r.inputs.team_baseline_digest,
        ]
        .iter()
        .any(|h| !hash(h))
    {
        return Err(invalid());
    }
    if let Some(candidate) = &r.candidate {
        if !hash(&candidate.content_digest)
            || !hash(&candidate.working_tree_digest)
            || candidate.file_count > SnapshotMergeLimits::default().snapshot.max_files
            || candidate.raw_bytes > SnapshotMergeLimits::default().snapshot.max_total_bytes
        {
            return Err(invalid());
        }
    }
    for (i, s) in r.inputs.artifacts.iter().enumerate() {
        if s.job_id.is_nil()
            || s.workspace_id.is_nil()
            || !hash(&s.record_digest)
            || s.publication.revision != 4
            || s.publication.command_id
                != format!("artifact:{}:4", r.request.artifacts[i].artifact.artifact_id)
        {
            return Err(invalid());
        }
    }
    for source in [
        &r.inputs.baseline.publication,
        &r.inputs.artifacts[0].publication,
        &r.inputs.artifacts[1].publication,
    ] {
        if source.command_id.is_empty()
            || source.command_id.len() > 256
            || source.event_sequence == 0
            || Uuid::parse_str(&source.event_id)
                .ok()
                .is_none_or(|id| id.is_nil() || id.to_string() != source.event_id)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn projection(
    store: &Store,
    key: &str,
) -> Result<Option<codeswitch_storage::Projection>> {
    #[cfg(test)]
    if let Some(value) = hooks::PROJECTION
        .with_borrow(|v| v.as_ref().filter(|(k, _)| k == key).map(|(_, p)| p.clone()))
    {
        return Ok(value);
    }
    store.load_projection(key).map_err(persist)
}

pub(super) fn read_record(
    store: &Store,
    project: Uuid,
    id: Uuid,
) -> Result<Option<IntegrationCandidateReceipt>> {
    if project.is_nil() || id.is_nil() {
        return Err(invalid());
    }
    let key = record_key(project, id);
    let p = projection(store, &key)?;
    let evidence = store
        .load_command_evidence(&key, &command(project, id))
        .map_err(persist)?;
    let events = store.replay(&record_domain(id), 0, 2).map_err(persist)?;
    let Some(p) = p else {
        if evidence.is_some()
            || !events.is_empty()
            || store.latest_command_id(&key).map_err(persist)?.is_some()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    if !bounded_metadata(&p.value, MAX_INLINE)? {
        return Err(invalid());
    }
    let record: IntegrationCandidateRecord =
        serde_json::from_value(p.value.clone()).map_err(|_| invalid())?;
    validate_record(&record)?;
    let e = evidence.ok_or_else(invalid)?;
    if p.revision != 1
        || record.candidate_id != id
        || record.request.selection.expected_project_id != project
        || e.result.revision != 1
        || e.result.duplicate
        || e.projection != p.value
        || e.events.len() != 2
        || events.len() != 1
        || e.events[0] != events[0]
        || e.events[0].project_id != record_domain(id)
        || e.events[0].kind != "integrationCandidateFrozen"
        || e.events[0].payload != p.value
        || e.events[1].project_id != index_domain(project)
        || e.events[1].kind != "integrationCandidateIndexChanged"
        || store.latest_command_id(&key).map_err(persist)?.as_deref()
            != Some(command(project, id).as_str())
    {
        return Err(invalid());
    }
    Ok(Some(IntegrationCandidateReceipt {
        record,
        source: source(&command(project, id), &e)?,
        duplicate: true,
    }))
}

pub(super) fn read_index(store: &Store, project: Uuid) -> Result<Index> {
    let commands = store
        .command_ids_with_prefix(&command_prefix(project), MAX_INTEGRATION_CANDIDATES + 1)
        .map_err(persist)?;
    let keys = store
        .projection_keys_page(
            &record_prefix(project),
            None,
            None,
            MAX_INTEGRATION_CANDIDATES + 1,
        )
        .map_err(persist)?
        .keys;
    let events = store
        .replay(&index_domain(project), 0, MAX_INTEGRATION_CANDIDATES + 1)
        .map_err(persist)?;
    let Some(p) = projection(store, &index_key(project))? else {
        if !commands.is_empty() || !events.is_empty() || !keys.is_empty() {
            return Err(invalid());
        }
        return Ok(Index::default());
    };
    if !bounded_metadata(&p.value, 8192)? {
        return Err(invalid());
    }
    let index: Index = serde_json::from_value(p.value).map_err(|_| invalid())?;
    if index.ids.is_empty()
        || index.ids.len() > MAX_INTEGRATION_CANDIDATES
        || index.revision != index.ids.len() as u64
        || p.revision != index.revision
        || index.ids.iter().any(Uuid::is_nil)
        || index.ids.iter().collect::<BTreeSet<_>>().len() != index.ids.len()
        || events.len() != index.ids.len()
        || keys.into_iter().collect::<BTreeSet<_>>()
            != index
                .ids
                .iter()
                .map(|id| record_key(project, *id))
                .collect()
        || commands.into_iter().collect::<BTreeSet<_>>()
            != index.ids.iter().map(|id| command(project, *id)).collect()
    {
        return Err(invalid());
    }
    for (i, id) in index.ids.iter().enumerate() {
        read_record(store, project, *id)?.ok_or_else(invalid)?;
        let e = store
            .load_command_evidence(&record_key(project, *id), &command(project, *id))
            .map_err(persist)?
            .ok_or_else(invalid)?;
        let expected = Index {
            revision: (i + 1) as u64,
            ids: index.ids[..=i].to_vec(),
        };
        if e.events[1] != events[i] || e.events[1].payload != json(&expected)? {
            return Err(invalid());
        }
    }
    Ok(index)
}
fn record_prefix(project: Uuid) -> String {
    format!("integration.candidate.v1.{project}.")
}
pub(super) fn record_key(project: Uuid, id: Uuid) -> String {
    format!("{}{id}", record_prefix(project))
}
pub(super) fn record_domain(id: Uuid) -> String {
    format!("integration-candidate:{id}")
}
pub(super) fn index_key(project: Uuid) -> String {
    format!("integration.candidate.index.v1.{project}")
}
pub(super) fn index_domain(project: Uuid) -> String {
    format!("integration-candidate-index:{project}")
}
fn command_prefix(project: Uuid) -> String {
    format!("integration-candidate:{project}:")
}
pub(super) fn command(project: Uuid, id: Uuid) -> String {
    format!("{}{id}", command_prefix(project))
}
