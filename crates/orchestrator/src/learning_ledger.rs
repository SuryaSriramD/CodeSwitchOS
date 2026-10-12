use super::*;
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryResource, NewEvent, ProjectionUpdate,
};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Head {
    pub request: StageLearningRequest,
    pub metadata: BlobRef,
    pub proposed_bundle: Option<BlobRef>,
    pub previous: Option<LearningCandidateRef>,
    pub resources: Vec<BlobRef>,
}
#[derive(Clone)]
pub(super) struct Saved {
    pub head: Head,
    pub source: LearningSource,
}
pub(super) fn prefix(project: Uuid) -> String {
    format!("learning-proposal:{project}:")
}
pub(super) fn key(project: Uuid, proposal: Uuid) -> String {
    format!("{}{proposal}", prefix(project))
}
fn version_key(project: Uuid, proposal: Uuid, version: u64) -> String {
    format!("learning-version:{project}:{proposal}:{version}")
}
fn command(project: Uuid, proposal: Uuid, id: Uuid) -> String {
    format!("learning-command:{project}:{proposal}:{id}")
}
fn command_prefix(project: Uuid, proposal: Uuid) -> String {
    format!("learning-command:{project}:{proposal}:")
}
pub(super) fn valid(h: &Head) -> Result<()> {
    validate_stage(&h.request)?;
    valid_blob(&h.metadata, METADATA_BYTES)?;
    if let Some(b) = &h.proposed_bundle {
        valid_blob(b, crate::skills::learning::MAX_BYTES)?;
    }
    validate_previous(&h.request.reference, h.previous.as_ref())?;
    if h.resources.len() > 35 || h.resources.is_empty() {
        return Err(invalid());
    }
    let mut previous = None;
    for b in &h.resources {
        valid_blob(b, crate::skills::learning::MAX_BYTES)?;
        if previous.is_some_and(|p: &str| p >= b.hash.as_str()) {
            return Err(invalid());
        }
        previous = Some(b.hash.as_str());
    }
    if !h.resources.contains(&h.metadata)
        || h.proposed_bundle
            .as_ref()
            .is_some_and(|b| !h.resources.contains(b))
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn read_receipt(
    store: &Store,
    project: Uuid,
    proposal: Uuid,
    id: Uuid,
) -> Result<Option<Saved>> {
    if project.is_nil() || proposal.is_nil() || id.is_nil() {
        return Err(invalid());
    }
    let key = key(project, proposal);
    let command = command(project, proposal, id);
    let Some(e) = store
        .load_command_evidence(&key, &command)
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let head: Head = serde_json::from_value(e.projection.clone()).map_err(|_| invalid())?;
    valid(&head)?;
    let r = &head.request;
    let event = e.events.first().ok_or_else(invalid)?;
    if r.reference.project_id != project
        || r.reference.proposal_id != proposal
        || r.command_id != id
        || e.result.revision != r.reference.version
        || e.result.duplicate
        || e.events.len() != 1
        || event.project_id != key
        || event.kind != "learningProposalStaged"
        || event.payload != e.projection
        || event.sequence == 0
        || event.sequence > MAX_REV
        || Uuid::parse_str(&event.id).is_err()
    {
        return Err(invalid());
    }
    Ok(Some(Saved {
        source: LearningSource {
            command_id: command,
            event_id: event.id.clone(),
            event_sequence: event.sequence,
            revision: r.reference.version,
        },
        head,
    }))
}
pub(super) fn read_head(store: &Store, project: Uuid, proposal: Uuid) -> Result<Option<Saved>> {
    let k = key(project, proposal);
    let projection = store.load_projection(&k).map_err(persist)?;
    #[cfg(test)]
    let projection = tests::head_read(projection);
    let latest = store.latest_command_id(&k).map_err(persist)?;
    let Some(projection) = projection else {
        if latest.is_some()
            || !store
                .command_ids_with_prefix(&command_prefix(project, proposal), 1)
                .map_err(persist)?
                .is_empty()
            || !store.replay(&k, 0, 1).map_err(persist)?.is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    let head: Head = serde_json::from_value(projection.value.clone()).map_err(|_| invalid())?;
    valid(&head)?;
    let r = &head.request;
    if r.reference.project_id != project
        || r.reference.proposal_id != proposal
        || projection.revision != r.reference.version
        || latest.as_deref() != Some(command(project, proposal, r.command_id).as_str())
    {
        return Err(invalid());
    }
    let saved = read_receipt(store, project, proposal, r.command_id)?.ok_or_else(invalid)?;
    if saved.head != head
        || !store
            .replay(&k, saved.source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    authenticate_version(store, &saved)?;
    Ok(Some(saved))
}
fn authenticate_version(store: &Store, s: &Saved) -> Result<()> {
    let r = &s.head.request.reference;
    let p = store
        .load_projection(&version_key(r.project_id, r.proposal_id, r.version))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if p.revision != 1 || p.value != serde_json::to_value(&s.head).map_err(persist)? {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn read_version(
    store: &Store,
    project: Uuid,
    proposal: Uuid,
    version: u64,
) -> Result<Saved> {
    let p = store
        .load_projection(&version_key(project, proposal, version))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let h: Head = serde_json::from_value(p.value.clone()).map_err(|_| invalid())?;
    valid(&h)?;
    if p.revision != 1 || h.request.reference.version != version {
        return Err(invalid());
    }
    let saved =
        read_receipt(store, project, proposal, h.request.command_id)?.ok_or_else(invalid)?;
    if saved.head != h {
        return Err(invalid());
    }
    Ok(saved)
}
pub(super) fn duplicate(
    store: &Store,
    request: &StageLearningRequest,
    head: Option<&Saved>,
) -> Result<Option<LearningReceipt>> {
    let r = &request.reference;
    let Some(saved) = read_receipt(store, r.project_id, r.proposal_id, request.command_id)? else {
        return Ok(None);
    };
    if saved.head.request != *request
        || head.is_none_or(|h| {
            h.source.revision < saved.source.revision
                || h.source.event_sequence < saved.source.event_sequence
        })
    {
        return Err(invalid());
    }
    authenticate_version(store, &saved)?;
    Ok(Some(receipt(&saved, true)))
}
pub(super) fn receipt(s: &Saved, duplicate: bool) -> LearningReceipt {
    LearningReceipt {
        request: s.head.request.clone(),
        source: s.source.clone(),
        metadata: s.head.metadata.clone(),
        proposed_bundle: s.head.proposed_bundle.clone(),
        previous: s.head.previous.clone(),
        duplicate,
        state: LearningState::StagedUnevaluated,
        inference_available: false,
        evaluation_available: false,
        promotion_available: false,
        active: false,
    }
}
pub(super) fn resources(candidate: &LearningCandidate, metadata: &BlobRef) -> Result<Vec<BlobRef>> {
    let mut all = BTreeMap::new();
    // Metadata + proposed bundle + one baseline + two bodies per 16 evidence
    // entries. The fixed bound is 35; duplicate hashes retain one exact size.
    let mut sources = Vec::new();
    for e in candidate.evidence.iter().chain(candidate.baseline.iter()) {
        sources.extend(evidence::source_resources(e)?);
    }
    for b in std::iter::once(metadata)
        .chain(candidate.proposed_bundle.iter())
        .chain(sources.iter())
    {
        if all
            .insert(b.hash.clone(), b.clone())
            .is_some_and(|prior| prior != *b)
        {
            return Err(invalid());
        }
    }
    Ok(all.into_values().collect())
}
pub(super) fn commit(
    store: &Store,
    gate: &DispatchGuard<'_>,
    head: &Head,
    guards: &[ProjectionGuard],
) -> Result<LearningReceipt> {
    valid(head)?;
    let r = &head.request.reference;
    let value = serde_json::to_value(head).map_err(persist)?;
    let vkey = version_key(r.project_id, r.proposal_id, r.version);
    let mut inv = CommitInventory::project(&r.project_id.to_string(), 1);
    inv.primary.resources = head.resources.iter().map(InventoryResource::blob).collect();
    inv.command = inv.primary.clone();
    inv.events[0] = inv.primary.clone();
    inv.companions.insert(vkey.clone(), inv.primary.clone());
    #[cfg(test)]
    tests::point("beforeCommit")?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(r.project_id, r.proposal_id),
            head.request.expected_version,
            &command(r.project_id, r.proposal_id, head.request.command_id),
            &value,
            &[NewEvent::new(
                key(r.project_id, r.proposal_id),
                "learningProposalStaged",
                value.clone(),
            )],
            &[ProjectionUpdate {
                key: vkey,
                expected_revision: 0,
                value: value.clone(),
            }],
            guards,
            &inv,
        )
        .map_err(persist)?;
    #[cfg(test)]
    tests::point("afterCommit")?;
    Ok(receipt(
        &read_receipt(store, r.project_id, r.proposal_id, head.request.command_id)?
            .ok_or_else(invalid)?,
        false,
    ))
}
