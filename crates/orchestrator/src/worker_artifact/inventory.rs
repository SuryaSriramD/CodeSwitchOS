//! Fresh writes only. Historical ACKs never acquire new inventory attribution.
use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
};
use std::collections::BTreeMap;

/// Original source proofs, without current selection, source IO or live-owner
/// reconstruction. In particular, a settled journal can outlive navigation and
/// dependency withdrawal, while its exact immutable provenance remains required.
fn authenticate_source(store: &Store, j: &Journal) -> Result<()> {
    let original = WorkspaceObservationService::new(store)
        .receipt(&ledger::request(j)?.observation)?
        .ok_or_else(integrity)?;
    if json(&original.record)? != json(&j.source.observation)? {
        return Err(integrity());
    }
    let input = crate::worker_repository_input::authenticate(
        store,
        &j.source.allocation,
        Some(&j.source.job),
    )?;
    if input.capture.project_id != j.source.job.project_id || input.pin()? != j.source.consumption {
        return Err(integrity());
    }
    Ok(())
}

fn references(j: &Journal) -> Result<Vec<InventoryResource>> {
    let mut refs = BTreeMap::new();
    for reference in std::iter::once(&j.source.observation.evidence)
        .chain(j.artifact.iter().flat_map(|a| a.archive.chunks.iter()))
    {
        let resource = InventoryResource::blob(reference);
        if refs
            .insert(reference.hash.clone(), resource.clone())
            .is_some_and(|old| old != resource)
        {
            return Err(integrity());
        }
    }
    Ok(refs.into_values().collect())
}

pub(super) fn for_commit(
    store: &Store,
    pending: &PendingCommit,
    prior: Option<&Journal>,
    updates: &[ProjectionUpdate],
    events: &[NewEvent],
) -> Result<CommitInventory> {
    let j = &pending.journal;
    authenticate_source(store, j)?;
    if let Some(prior) = prior {
        if json(&(
            &prior.owner_nonce,
            &prior.request,
            &prior.request_digest,
            &prior.source,
        ))? != json(&(&j.owner_nonce, &j.request, &j.request_digest, &j.source))?
        {
            return Err(integrity());
        }
    }
    let project = j.source.job.project_id.to_string();
    let project_only = InventoryAttribution::project(&project);
    let mut journal = project_only.clone();
    journal.resources = references(j)?;
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let workspace = j.source.allocation.binding.workspace_id;
    // Authenticate the original publication behind a head before extending it;
    // matching a workspace-shaped key alone never attributes that head.
    if let Some(next) = &pending.head {
        let head = read_head(store, workspace)?;
        if let Some((id, _)) = head.source {
            let previous = read_journal(store, id)?.ok_or_else(integrity)?;
            authenticate_source(store, &previous)?;
            if previous.source.job.project_id != j.source.job.project_id
                || previous.source.allocation.binding.workspace_id != workspace
            {
                return Err(integrity());
            }
        }
        let mut ids = head.artifacts;
        ids.push(j.artifact_id);
        if j.phase != ArtifactPhase::Committed
            || next.artifacts != ids
            || next.revision != head.revision.checked_add(1).ok_or_else(integrity)?
            || next.source != Some((j.artifact_id, j.revision))
        {
            return Err(integrity());
        }
    }
    let expects_index = matches!(j.phase, ArtifactPhase::Reserved | ArtifactPhase::Settled);
    let expects_head = j.phase == ArtifactPhase::Committed;
    if pending.index.is_some() != expects_index
        || pending.head.is_some() != expects_head
        || updates.len() != usize::from(expects_index || expects_head)
        || events.len() != 1 + usize::from(expects_index || expects_head)
        || events[0].project_id != ledger::journal_domain(j.artifact_id)
        || events[0].kind != "workerArtifactProgress"
        || events[0].payload != bounded(j)?
    {
        return Err(integrity());
    }
    let mut inventory = CommitInventory {
        primary: journal.clone(),
        command: journal.clone(),
        companions: BTreeMap::new(),
        events: vec![journal],
    };
    if let Some(index) = &pending.index {
        if updates[0].key != ledger::PENDING_KEY
            || updates[0].value != bounded(index)?
            || events[1].project_id != ledger::PENDING_DOMAIN
            || events[1].kind != "workerArtifactPendingChanged"
            || events[1].payload != bounded(index)?
        {
            return Err(integrity());
        }
        inventory
            .companions
            .insert(updates[0].key.clone(), application.clone());
        inventory.events.push(application);
    }
    if let Some(head) = &pending.head {
        if updates[0].key != head_key(workspace)
            || updates[0].value != bounded(head)?
            || events[1].project_id != ledger::head_domain(workspace)
            || events[1].kind != "workerArtifactHeadChanged"
            || events[1].payload != bounded(head)?
        {
            return Err(integrity());
        }
        inventory
            .companions
            .insert(updates[0].key.clone(), project_only.clone());
        inventory.events.push(project_only);
    }
    Ok(inventory)
}
