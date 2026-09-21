//! Bounded authenticated journals and indexes. Immutable receipts are the source
//! of every mutable head; a later receipt/event rejects rolled-back projections.
use super::*;
use codeswitch_storage::DispatchGuard;
pub(super) const PENDING_KEY: &str = "worker.artifact.pending.v1";
pub(super) const PENDING_DOMAIN: &str = "application:worker-artifact-pending";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Journal {
    pub owner_nonce: Uuid,
    pub revision: u64,
    pub artifact_id: Uuid,
    pub request: Value,
    pub request_digest: String,
    pub source: WorkerArtifactSource,
    pub phase: ArtifactPhase,
    pub artifact: Option<WorkerArtifactRecord>,
    pub guards: Vec<ProjectionGuard>,
    pub fence_guards: Vec<ProjectionGuard>,
}
impl Journal {
    pub fn receipt(&self, duplicate: bool) -> Option<WorkerArtifactReceipt> {
        matches!(
            self.phase,
            ArtifactPhase::Committed | ArtifactPhase::Settled
        )
        .then(|| WorkerArtifactReceipt {
            record: self.artifact.clone().expect("validated committed artifact"),
            lifecycle_settled: self.phase == ArtifactPhase::Settled,
            duplicate,
        })
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PendingIndex {
    pub revision: u64,
    pub artifacts: Vec<Uuid>,
    pub source: Option<(Uuid, u64)>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Head {
    pub revision: u64,
    pub artifacts: Vec<Uuid>,
    pub source: Option<(Uuid, u64)>,
}
pub(super) struct PendingCommit {
    pub journal: Journal,
    pub index: Option<PendingIndex>,
    pub head: Option<Head>,
    pub next: OwnerState,
}

pub(super) fn journal_key(id: Uuid) -> String {
    format!("worker.artifact.journal.v1.{id}")
}
pub(super) fn head_key(id: Uuid) -> String {
    format!("worker.artifact.head.v1.{id}")
}
pub(super) fn journal_domain(id: Uuid) -> String {
    format!("worker-artifact:{id}")
}
pub(super) fn head_domain(id: Uuid) -> String {
    format!("worker-artifact-head:{id}")
}
fn command_prefix(id: Uuid) -> String {
    format!("artifact:{id}:")
}
fn command_id(id: Uuid, revision: u64) -> String {
    format!("{}{revision}", command_prefix(id))
}
fn empty_receipts(store: &Store, id: Uuid) -> Result<bool> {
    Ok(store
        .command_ids_with_prefix(&command_prefix(id), 1)
        .map_err(persist)?
        .is_empty())
}

// Decode only to validate/authenticate saved logical identity; this private type
// cannot be obtained as a live owner or lifecycle permit.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCommand {
    command_id: String,
    job_id: Uuid,
    observation: SavedObservationCommand,
    expected_artifact_revision: u64,
    expected_lifecycle_revision: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedObservationCommand {
    command_id: String,
    workspace_id: Uuid,
    expected_revision: u64,
    expected_lifecycle_revision: u64,
}
pub(super) fn request(j: &Journal) -> Result<WorkerArtifactCommand> {
    let c: SavedCommand = serde_json::from_value(j.request.clone()).map_err(|_| integrity())?;
    let o = c.observation;
    let command = WorkerArtifactCommand {
        command_id: c.command_id,
        job_id: c.job_id,
        observation: ObservationCommand {
            command_id: o.command_id,
            workspace_id: o.workspace_id,
            expected_revision: o.expected_revision,
            expected_lifecycle_revision: o.expected_lifecycle_revision,
        },
        expected_artifact_revision: c.expected_artifact_revision,
        expected_lifecycle_revision: c.expected_lifecycle_revision,
    };
    validate_command(&command).map_err(|_| integrity())?;
    Ok(command)
}

fn validate(j: &Journal) -> Result<()> {
    bounded(j)?;
    let request = request(j)?;
    let expected_phase = match j.revision {
        1 => ArtifactPhase::Reserved,
        2 => ArtifactPhase::Reading,
        3 => ArtifactPhase::ManifestStaged,
        4 => ArtifactPhase::Committed,
        5 => ArtifactPhase::Settled,
        _ => return Err(integrity()),
    };
    let command = j
        .request
        .get("command_id")
        .and_then(Value::as_str)
        .ok_or_else(integrity)?;
    let calculated = {
        let h = Sha256::digest(format!("CodeSwitchOS/worker-artifact/v1/{command}"));
        let mut a = [0; 16];
        a.copy_from_slice(&h[..16]);
        Uuid::from_bytes(a)
    };
    if j.owner_nonce.is_nil()
        || j.artifact_id != calculated
        || j.phase != expected_phase
        || j.request_digest != digest(&j.request)?
        || j.source.core_instance.is_nil()
        || j.source.core_generation == 0
        || j.source.lifecycle_operation_id
            != workspace_lifecycle::operation_id(&fence_command(j.artifact_id))
        || j.source.job.workspace_id != j.source.allocation.binding.workspace_id
        || j.source.job.project_id.to_string() != j.source.allocation.binding.project_id
        || j.source.job.volume_id != j.source.allocation.volume_id
        || j.source.job.capture_id != j.source.allocation.capture_id
        || j.source.allocation.binding.kind != WorkspaceKind::Worker
        || j.request["job_id"] != json(&j.source.job.job_id)?
        || j.request["observation"]["workspace_id"]
            != json(&j.source.allocation.binding.workspace_id)?
        || json(&j.source.observation.binding.allocation)? != json(&j.source.allocation)?
        || j.source.observation.conflicted_path_count != 0
        || j.guards.len() > 16
        || j.fence_guards.len() > 3
    {
        return Err(integrity());
    }
    let mut keys = std::collections::BTreeSet::new();
    if j.guards.iter().any(|g| !keys.insert(&g.key)) {
        return Err(integrity());
    }
    if (j.revision >= 3) != j.artifact.is_some() || (j.revision >= 2 && j.fence_guards.len() != 3) {
        return Err(integrity());
    }
    if let Some(a) = &j.artifact {
        a.archive.validate()?;
        if a.artifact_id != j.artifact_id
            || a.revision == 0
            || a.revision > MAX_ARTIFACT_VERSIONS
            || a.revision
                != request
                    .expected_artifact_revision
                    .checked_add(1)
                    .ok_or_else(integrity)?
            || json(&a.source)? != json(&j.source)?
            || !valid_hash(&a.working_tree_digest)
            || a.execution_available
            || a.archive.limits.max_files > EditedTreeLimits::default().max_files
            || a.archive.limits.max_file_bytes > EditedTreeLimits::default().max_file_bytes
            || a.archive.limits.max_total_bytes > EditedTreeLimits::default().max_total_bytes
        {
            return Err(integrity());
        }
    }
    Ok(())
}
fn evidence(
    store: &Store,
    id: Uuid,
    revision: u64,
) -> Result<(Journal, codeswitch_storage::CommandEvidence)> {
    let e = store
        .load_command_evidence(&journal_key(id), &command_id(id, revision))
        .map_err(persist)?
        .ok_or_else(integrity)?;
    let j: Journal = serde_json::from_value(e.projection.clone()).map_err(|_| integrity())?;
    validate(&j)?;
    let original = WorkspaceObservationService::new(store)
        .receipt(&request(&j)?.observation)?
        .ok_or_else(integrity)?;
    if json(&original.record)? != json(&j.source.observation)? {
        return Err(integrity());
    }
    let primary = e.events.first().ok_or_else(integrity)?;
    if j.artifact_id != id
        || j.revision != revision
        || e.result.revision != revision
        || e.events.len() != if matches!(revision, 1 | 4 | 5) { 2 } else { 1 }
        || primary.project_id != journal_domain(id)
        || primary.kind != "workerArtifactProgress"
        || primary.payload != e.projection
    {
        return Err(integrity());
    }
    Ok((j, e))
}
pub(super) fn read_journal(store: &Store, id: Uuid) -> Result<Option<Journal>> {
    if id.is_nil() {
        return Err(invalid());
    }
    let p = projection(store, &journal_key(id))?;
    let Some(p) = p else {
        if !empty_receipts(store, id)?
            || !store
                .replay(&journal_domain(id), 0, 1)
                .map_err(persist)?
                .is_empty()
        {
            return Err(integrity());
        }
        return Ok(None);
    };
    bounded(&p.value)?;
    if p.revision == 0 || p.revision >= MAX_JOURNAL_REVISION {
        return Err(integrity());
    }
    let ids = store
        .command_ids_with_prefix(&command_prefix(id), (MAX_JOURNAL_REVISION + 1) as usize)
        .map_err(persist)?;
    let expected = (1..=p.revision)
        .map(|r| command_id(id, r))
        .collect::<Vec<_>>();
    if ids != expected {
        return Err(integrity());
    }
    let mut original = None;
    let mut manifest = None;
    let mut latest = None;
    for revision in 1..=p.revision {
        let (j, e) = evidence(store, id, revision)?;
        let immutable = json(&(&j.owner_nonce, &j.request, &j.request_digest, &j.source))?;
        if original.as_ref().is_some_and(|v| *v != immutable) {
            return Err(integrity());
        }
        original = Some(immutable);
        if let Some(a) = &j.artifact {
            let a = json(a)?;
            if manifest.as_ref().is_some_and(|v| *v != a) {
                return Err(integrity());
            }
            manifest = Some(a);
        }
        if revision == p.revision {
            if e.projection != p.value
                || !store
                    .replay(&journal_domain(id), e.events[0].sequence, 1)
                    .map_err(persist)?
                    .is_empty()
            {
                return Err(integrity());
            }
            latest = Some(j);
        }
    }
    Ok(latest)
}
fn validate_ids(ids: &[Uuid], limit: usize) -> Result<()> {
    if ids.len() > limit
        || ids.iter().any(Uuid::is_nil)
        || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
    {
        return Err(integrity());
    }
    Ok(())
}
pub(super) fn read_pending(store: &Store) -> Result<PendingIndex> {
    let Some(p) = projection(store, PENDING_KEY)? else {
        if !store
            .replay(PENDING_DOMAIN, 0, 1)
            .map_err(persist)?
            .is_empty()
        {
            return Err(integrity());
        }
        // Orphan commands may survive projection loss; inspect only one immutable ID.
        if !store
            .command_ids_with_prefix("artifact:", 1)
            .map_err(persist)?
            .is_empty()
        {
            return Err(integrity());
        }
        return Ok(PendingIndex::default());
    };
    bounded(&p.value)?;
    let index: PendingIndex = serde_json::from_value(p.value.clone()).map_err(|_| integrity())?;
    validate_ids(&index.artifacts, MAX_PENDING_ARTIFACTS)?;
    let (id, r) = index.source.ok_or_else(integrity)?;
    let (_, e) = evidence(store, id, r)?;
    let ev = e
        .events
        .iter()
        .find(|e| e.project_id == PENDING_DOMAIN && e.kind == "workerArtifactPendingChanged")
        .ok_or_else(integrity)?;
    if index.revision != p.revision
        || index.revision == 0
        || ev.payload != p.value
        || !store
            .replay(PENDING_DOMAIN, ev.sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(integrity());
    }
    for id in &index.artifacts {
        let j = read_journal(store, *id)?.ok_or_else(integrity)?;
        if j.phase == ArtifactPhase::Settled {
            return Err(integrity());
        }
    }
    Ok(index)
}
pub(super) fn read_head(store: &Store, workspace: Uuid) -> Result<Head> {
    let domain = head_domain(workspace);
    let Some(p) = projection(store, &head_key(workspace))? else {
        if !store.replay(&domain, 0, 1).map_err(persist)?.is_empty() {
            return Err(integrity());
        }
        return Ok(Head::default());
    };
    bounded(&p.value)?;
    let head: Head = serde_json::from_value(p.value.clone()).map_err(|_| integrity())?;
    validate_ids(&head.artifacts, MAX_ARTIFACT_VERSIONS as usize)?;
    let (id, r) = head.source.ok_or_else(integrity)?;
    let (j, e) = evidence(store, id, r)?;
    let ev = e
        .events
        .iter()
        .find(|e| e.project_id == domain && e.kind == "workerArtifactHeadChanged")
        .ok_or_else(integrity)?;
    if head.revision != p.revision
        || head.revision != head.artifacts.len() as u64
        || head.revision == 0
        || head.artifacts.last() != Some(&id)
        || j.phase != ArtifactPhase::Committed
        || j.source.allocation.binding.workspace_id != workspace
        || ev.payload != p.value
        || !store
            .replay(&domain, ev.sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(integrity());
    }
    Ok(head)
}
pub(super) fn acknowledged(store: &Store, pending: &PendingCommit) -> Result<bool> {
    let j = &pending.journal;
    if let Some(existing) = store
        .load_command_evidence(
            &journal_key(j.artifact_id),
            &command_id(j.artifact_id, j.revision),
        )
        .map_err(persist)?
    {
        let (saved, _) = evidence(store, j.artifact_id, j.revision)?;
        if json(&saved)? != json(j)? || existing.projection != json(j)? {
            return Err(integrity());
        }
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn persist_pending(
    store: &Store,
    gate: &DispatchGuard<'_>,
    pending: &PendingCommit,
) -> Result<()> {
    let j = &pending.journal;
    validate(j)?;
    if acknowledged(store, pending)? {
        return Ok(());
    }
    let prior = read_journal(store, j.artifact_id)?;
    if prior.as_ref().map_or(0, |j| j.revision) != j.revision - 1 {
        return Err(integrity());
    }
    let mut events = vec![NewEvent::new(
        journal_domain(j.artifact_id),
        "workerArtifactProgress",
        bounded(j)?,
    )];
    let mut updates = Vec::new();
    if let Some(index) = &pending.index {
        let current = read_pending(store)?;
        if index.revision != current.revision.checked_add(1).ok_or_else(integrity)? {
            return Err(stale(index.revision - 1, current.revision));
        }
        updates.push(ProjectionUpdate {
            key: PENDING_KEY.into(),
            expected_revision: current.revision,
            value: bounded(index)?,
        });
        events.push(NewEvent::new(
            PENDING_DOMAIN,
            "workerArtifactPendingChanged",
            bounded(index)?,
        ));
    }
    if let Some(head) = &pending.head {
        let workspace = j.source.allocation.binding.workspace_id;
        updates.push(ProjectionUpdate {
            key: head_key(workspace),
            expected_revision: head.revision - 1,
            value: bounded(head)?,
        });
        events.push(NewEvent::new(
            head_domain(workspace),
            "workerArtifactHeadChanged",
            bounded(head)?,
        ));
    }
    let guards = j
        .guards
        .iter()
        .filter(|g| !updates.iter().any(|u| u.key == g.key))
        .cloned()
        .collect::<Vec<_>>();
    // Test-only old producer: exact pre-inventory Store fingerprints and bytes.
    #[cfg(test)]
    if super::tests::legacy_artifact_commits() {
        store
            .commit_with_updates_with_dispatch(
                gate,
                &journal_key(j.artifact_id),
                j.revision - 1,
                &command_id(j.artifact_id, j.revision),
                &bounded(j)?,
                &events,
                &updates,
                &guards,
            )
            .map_err(commit_error)?;
        return Ok(());
    }
    let inventory = inventory::for_commit(store, pending, prior.as_ref(), &updates, &events)?;
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &journal_key(j.artifact_id),
            j.revision - 1,
            &command_id(j.artifact_id, j.revision),
            &bounded(j)?,
            &events,
            &updates,
            &guards,
            &inventory,
        )
        .map_err(commit_error)?;
    Ok(())
}

fn commit_error(e: codeswitch_storage::Error) -> Error {
    match e {
        codeswitch_storage::Error::RevisionConflict { expected, actual }
        | codeswitch_storage::Error::GuardConflict {
            expected, actual, ..
        } => stale(expected, actual),
        codeswitch_storage::Error::IdempotencyConflict => integrity(),
        e => persist(e),
    }
}

#[cfg(test)]
pub(super) fn validate_for_test(j: &Journal) -> Result<()> {
    validate(j)
}

fn projection(store: &Store, key: &str) -> Result<Option<codeswitch_storage::Projection>> {
    let actual = store.load_projection(key).map_err(persist)?;
    #[cfg(test)]
    if let Some(overridden) = super::tests::projection_override(key) {
        return Ok(overridden);
    }
    Ok(actual)
}

// Authenticated publication receipt only; no owner or raw-ledger API escapes.
pub(super) fn publication_evidence(
    store: &Store,
    id: Uuid,
) -> Result<codeswitch_storage::CommandEvidence> {
    Ok(evidence(store, id, 4)?.1)
}
