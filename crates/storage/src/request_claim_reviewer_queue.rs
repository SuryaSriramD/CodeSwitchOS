//! Fixed metadata publisher for reviewer queue births/cancellation. A typed
//! queue occupancy is never a reviewer dispatch or runtime qualification.
use super::*;
use crate::commit_engine::execution_receipts::{self, original_companion};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
/// Borrowed cancellation/deadline for one retained enqueue worker. This can only
/// refuse a fresh write; it cannot grant access, inference or reviewer authority.
pub struct ReviewerEnqueueControl<'a> {
    stopped: &'a AtomicBool,
    parent_stopped: Option<&'a AtomicBool>,
    deadline: Instant,
}
impl<'a> ReviewerEnqueueControl<'a> {
    pub fn new(stopped: &'a AtomicBool, deadline: Instant) -> Self {
        Self {
            stopped,
            parent_stopped: None,
            deadline,
        }
    }
    pub fn with_parent_stop(mut self, parent_stopped: &'a AtomicBool) -> Self {
        self.parent_stopped = Some(parent_stopped);
        self
    }
    fn check(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire)
            || self
                .parent_stopped
                .is_some_and(|stop| stop.load(Ordering::Acquire))
            || Instant::now() >= self.deadline
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        Ok(())
    }
}
/// Closed queue metadata recipe. Its contents do not issue a dispatch permit.
pub struct ReviewerJobWrite<'a> {
    pub project: Uuid,
    pub name: &'a str,
    pub revision: u64,
    pub command: Uuid,
    pub value: &'a Value,
    pub updates: &'a [ProjectionUpdate],
    pub guards: &'a [ProjectionGuard],
    pub inventory: &'a CommitInventory,
}
const JOB: &str = "learning.review.job.v1.";
/// Private transaction binding. Only this fixed publisher can construct one;
/// generic commit callers cannot bypass the format2 job-write fence.
pub(crate) struct WritePermit {
    fingerprint: String,
    previous_root: String,
}
pub(in crate::request_claims) fn namespace_permit(
    fingerprint: &str,
    previous_root: &str,
) -> WritePermit {
    WritePermit {
        fingerprint: fingerprint.into(),
        previous_root: previous_root.into(),
    }
}
pub(crate) fn guard_write<'a>(
    c: &Connection,
    key: &[u8; 32],
    primary: &str,
    companions: impl Iterator<Item = &'a str>,
    fingerprint: &str,
    permit: Option<&WritePermit>,
) -> Result<()> {
    let (companion_job, companion_namespace) =
        companions.fold((false, false), |(job, namespace), name| {
            (
                job || name.starts_with(JOB),
                namespace || name == "learning.review.namespace.v1",
            )
        });
    let namespace = primary == "learning.review.namespace.v1";
    if !namespace && !primary.starts_with(JOB) && !companion_job && !companion_namespace {
        return Ok(());
    }
    let version: u64 = c.query_row(
        "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
        [],
        |r| r.get(0),
    )?;
    if version == 1 && !namespace && !companion_namespace {
        return Ok(());
    }
    if !matches!(version, 1 | 2) || companion_job || companion_namespace {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let permit = permit.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if permit.fingerprint != fingerprint
        || current_root(c, key)?.ok_or(Error::IntegrityFailed)?.digest != permit.previous_root
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn queue_id(project: Uuid, digest: &str) -> Uuid {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/automatic-review/evidence-request/v1\0");
    hash.update(project.as_bytes());
    hash.update(digest.as_bytes());
    let full = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&full[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}
pub(super) fn prospective_root(
    current: AuthenticatedRoot,
    leaf: &reviewer::ReviewerLeaf,
    proof: Proof,
    key: &[u8; 32],
) -> Result<PreparedHistoricalClaim> {
    if proof.leaf.is_some() || current.commit.body.version != 2 {
        return Err(Error::IdempotencyConflict);
    }
    let node = Node::ReviewerLeaf {
        value: leaf.clone(),
    };
    let mut root_hash = node_hash(&node)?;
    let mut nodes = vec![(root_hash.clone(), node)];
    let path = request_path(leaf.identity.request_id);
    for depth in (0..DEPTH).rev() {
        let (left, right) = if bit(&path, depth) {
            (proof.siblings[depth].clone(), root_hash)
        } else {
            (root_hash, proof.siblings[depth].clone())
        };
        let node = Node::Branch { depth, left, right };
        root_hash = node_hash(&node)?;
        nodes.push((root_hash.clone(), node));
    }
    let root = seal_root(
        key,
        RootBody {
            version: 2,
            epoch: current.commit.body.epoch.clone(),
            revision: current
                .commit
                .body
                .revision
                .checked_add(1)
                .filter(|v| *v < i64::MAX as u64)
                .ok_or(Error::InvalidInput)?,
            root_hash,
            previous_digest: Some(current.digest.clone()),
            command_id: leaf.identity.request_id.to_string(),
        },
    )?;
    Ok(PreparedHistoricalClaim {
        inner: PreparedRequestClaim {
            previous: current,
            root,
            nodes,
            // This wrapper checks only the root CAS. There is no Fresh inference
            // value; the actual lifecycle is checked by the fixed publisher below.
            lifecycle_guard: ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", leaf.identity.project_id),
                expected_revision: 0,
            },
        },
    })
}
// A known original alone permits only this fixed historical result. It never
// refreshes current opt-in, quota, a runtime or an inference claim.
fn original_queue_receipt(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    value: &Value,
    prepared: &commit_engine::PreparedCommit<'_>,
    budget: &mut reviewer_namespace::Budget,
) -> Result<Option<CommitResult>> {
    let name = prepared.key;
    let command = prepared.command_id;
    if !execution_receipts::command_evidence_present(c, command, &mut |n| budget.charge(n))? {
        return Ok(None);
    }
    original_companion::charge_original(c, name, command, &mut |n| budget.charge(n))?;
    let proof = inventory::authenticated_command_projection_in(c, name, command)?
        .ok_or(Error::IntegrityFailed)?;
    if proof.projection != *value
        || proof.ownership != InventoryOwnership::project(project.to_string())
    {
        return Err(Error::IdempotencyConflict);
    }
    execution_receipts::authenticate_guarded_witness_charged(c, key, prepared, &mut |n| {
        budget.charge(n)
    })?;
    budget.charge(0)?;
    let mut receipt = proof.result;
    receipt.duplicate = true;
    Ok(Some(receipt))
}
impl Store {
    /// A saved enabled row is insufficient: only the actual completed native
    /// current proof may permit a fresh job, inside this Immediate transaction.
    fn require_reviewer_enqueue_settings_in(
        &self,
        c: &Connection,
        project: Uuid,
        value: &Value,
        guards: &[ProjectionGuard],
        budget: &mut reviewer_namespace::Budget,
    ) -> Result<()> {
        let selected = NativeNamespaceSelection::LearningReviewSettings { project };
        let current =
            self.require_native_namespace_current_in(c, selected, &mut |n| budget.charge(n))?;
        let name = format!("learning.review.settings.v1.{project}");
        if current.value.get("enabled").and_then(Value::as_bool) != Some(true)
            || value.get("settingsRevision").and_then(Value::as_u64) != Some(current.revision)
            || !guards
                .iter()
                .any(|g| g.key == name && g.expected_revision == current.revision)
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        Ok(())
    }
    /// Commit a job birth and its typed global occupancy in one transaction.
    /// Existing jobs support cancellation only until the separate reservation
    /// publisher is installed. This API returns metadata, never Fresh authority.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_reviewer_job_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        name: &str,
        revision: u64,
        command: Uuid,
        value: &Value,
        updates: &[ProjectionUpdate],
        guards: &[ProjectionGuard],
        inventory: &CommitInventory,
    ) -> Result<CommitResult> {
        self.commit_reviewer_job_in(
            gate,
            ReviewerJobWrite {
                project,
                name,
                revision,
                command,
                value,
                updates,
                guards,
                inventory,
            },
            None,
        )
    }
    /// Fresh queue births require a retained worker's negative control. Existing
    /// exact receipts are recovered before evaluating Stop or current policy.
    pub fn commit_reviewer_job_controlled_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        write: ReviewerJobWrite<'_>,
        control: &ReviewerEnqueueControl<'_>,
    ) -> Result<CommitResult> {
        self.commit_reviewer_job_in(gate, write, Some(control))
    }
    fn require_reviewer_enqueue_lifecycle_in(
        &self,
        c: &Connection,
        project: Uuid,
        value: &Value,
        guards: &[ProjectionGuard],
        budget: &mut reviewer_namespace::Budget,
    ) -> Result<()> {
        let lifecycle =
            self.require_native_project_lifecycle_in(c, project, &mut |n| budget.charge(n))?;
        if lifecycle.state() != crate::NativeProjectLifecycleState::Active
            || value.get("lifecycleGeneration").and_then(Value::as_u64)
                != Some(lifecycle.generation())
            || !guards.iter().any(|g| {
                g.key == format!("project.lifecycle.v1.{project}")
                    && g.expected_revision == lifecycle.revision()
            })
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        Ok(())
    }
    fn commit_reviewer_job_in(
        &self,
        gate: &DispatchGuard<'_>,
        write: ReviewerJobWrite<'_>,
        control: Option<&ReviewerEnqueueControl<'_>>,
    ) -> Result<CommitResult> {
        let ReviewerJobWrite {
            project,
            name,
            revision,
            command,
            value,
            updates,
            guards,
            inventory,
        } = write;
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() || command.is_nil() || revision >= i64::MAX as u64 - 1 {
            return Err(Error::InvalidInput);
        }
        let job = uuid(name.strip_prefix(JOB).ok_or(Error::InvalidInput)?)?;
        let owner = InventoryOwnership::project(project.to_string());
        if inventory.primary.ownership != owner
            || inventory.command.ownership != owner
            || !inventory.events.is_empty()
            || inventory.companions.values().any(|v| v.ownership != owner)
            || updates.iter().any(|u| u.key.starts_with(JOB))
        {
            return Err(Error::InvalidInput);
        }
        let command_text = command.to_string();
        let mut c = self.lock()?;
        let namespace_before = crate::namespace_initialization::current::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u64 = tx.query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get(0),
        )?;
        if version == 1 {
            let prepared = commit_engine::PreparedCommit::new(
                name,
                revision,
                &command_text,
                value,
                &[],
                updates,
                guards,
                Some(inventory),
                0,
            )?;
            let mut budget = reviewer_namespace::Budget::new();
            // Exact historical recovery precedes new opt-in requirements. The
            // original recipe includes its saved guards; current heads do not
            // replace those original inputs or authorize a second publication.
            if let Some(receipt) =
                original_queue_receipt(&tx, &self.key, project, value, &prepared, &mut budget)?
            {
                tx.commit()?;
                return Ok(receipt);
            }
            if revision == 0 {
                control
                    .ok_or(Error::RequestClaimArchiveUnavailable)?
                    .check()?;
                self.require_reviewer_enqueue_lifecycle_in(
                    &tx,
                    project,
                    value,
                    guards,
                    &mut budget,
                )?;
                self.require_reviewer_enqueue_settings_in(
                    &tx,
                    project,
                    value,
                    guards,
                    &mut budget,
                )?;
            }
            budget.charge(0)?;
            if revision == 0 {
                control
                    .ok_or(Error::RequestClaimArchiveUnavailable)?
                    .check()?;
            }
            let receipt = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
            tx.commit()?;
            if !receipt.duplicate {
                self.advance_namespace_cache_after_native_commit(
                    &c,
                    namespace_before,
                    &command_text,
                );
            }
            return Ok(receipt);
        }
        if version != 2 {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        reviewer_namespace::import::require_ready(&tx, &self.key)?;
        let mut budget = reviewer_namespace::Budget::new();
        let root = census_point::authenticated_root(&tx, &self.key, &mut |n| budget.charge(n))?;
        let previous_root = root.digest.clone();
        budget.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
        let proof = prove(&tx, &root.commit.body.root_hash, job)?;
        let mut events = vec![];
        let mut inventory = inventory.clone();
        let claim = if revision == 0 {
            let leaf = reviewer::from_original(
                &execution_receipts::census_range::review_namespace::JobOriginal {
                    command: command_text.clone(),
                    name: name.into(),
                    revision: 1,
                    value: value.clone(),
                },
            )?
            .ok_or(Error::IntegrityFailed)?;
            if leaf.identity.domain != ReviewerRequestDomain::ReviewQueue
                || leaf.identity.project_id != project
                || queue_id(project, &leaf.identity.manifest_digest) != job
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(ClaimLeaf::Reviewer(existing)) = &proof.leaf {
                if existing != &leaf {
                    return Err(Error::IdempotencyConflict);
                }
                let (receipt, _) =
                    reviewer::authenticate_original(&tx, &self.key, existing, &mut |n| {
                        budget.charge(n)
                    })?;
                tx.commit()?;
                return Ok(receipt);
            }
            if proof.leaf.is_some() {
                return Err(Error::IdempotencyConflict);
            }
            // A tree-negative observation after the completed namespace proof
            // still cannot overwrite a surviving known original or witness.
            if execution_receipts::fixed_original_evidence_present(
                &tx,
                name,
                &command_text,
                &mut |n| budget.charge(n),
            )? {
                return Err(Error::IntegrityFailed);
            }
            control
                .ok_or(Error::RequestClaimArchiveUnavailable)?
                .check()?;
            self.require_reviewer_enqueue_lifecycle_in(&tx, project, value, guards, &mut budget)?;
            self.require_reviewer_enqueue_settings_in(&tx, project, value, guards, &mut budget)?;
            let claim = prospective_root(root, &leaf, proof, &self.key)?;
            events.push(claim.root_event()?);
            inventory.events.push(InventoryAttribution {
                ownership: InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
                resources: vec![],
            });
            Some(claim)
        } else {
            let Some(ClaimLeaf::Reviewer(queue)) = proof.leaf else {
                return Err(Error::IntegrityFailed);
            };
            if queue.identity.domain != ReviewerRequestDomain::ReviewQueue
                || queue.identity.project_id != project
                || command == job
            {
                return Err(Error::IdempotencyConflict);
            }
            reviewer::authenticate_original(&tx, &self.key, &queue, &mut |n| budget.charge(n))?;
            budget.charge(CLAIM_PROJECTION_BYTES + 512)?;
            let current = inventory::authenticated_latest_projection_in(&tx, name)?
                .ok_or(Error::IntegrityFailed)?;
            original_companion::authenticate_primary(
                &tx,
                &self.key,
                name,
                &current.command_id,
                &Projection {
                    revision: current.result.revision,
                    value: current.projection.clone(),
                },
                &mut |n| budget.charge(n),
            )?;
            if current.ownership != owner
                || current.result.revision != revision
                || current.projection.get("phase").and_then(Value::as_str) != Some("queued")
                || current.projection.get("attempts").and_then(Value::as_u64) != Some(0)
                || current.projection.get("attempt").is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            let mut cancelled = current.projection;
            cancelled["revision"] = Value::from(revision + 1);
            cancelled["phase"] = Value::from("cancelled");
            if cancelled != *value || !updates.is_empty() {
                return Err(Error::IntegrityFailed);
            }
            None
        };
        let prepared = commit_engine::PreparedCommit::new(
            name,
            revision,
            &command_text,
            value,
            &events,
            updates,
            guards,
            Some(&inventory),
            claim
                .as_ref()
                .map_or(Ok(0), PreparedHistoricalClaim::additional_commit_bytes)?,
        )?;
        budget.charge(prepared.commit_bytes)?;
        let permit = WritePermit {
            fingerprint: prepared.reviewer_fingerprint().into(),
            previous_root,
        };
        let prepared = prepared.with_reviewer(permit);
        if let Some(claim) = &claim {
            claim.validate(&tx, &self.key)?;
        }
        if revision == 0 {
            control
                .ok_or(Error::RequestClaimArchiveUnavailable)?
                .check()?;
        }
        let receipt = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        if let Some(claim) = claim {
            claim.publish(&tx, &receipt)?;
        }
        budget.charge(0)?;
        tx.commit()?;
        self.advance_namespace_cache_after_native_commit(&c, namespace_before, &command_text);
        Ok(receipt)
    }
}

#[cfg(test)]
#[path = "request_claim_reviewer_queue_settings_tests.rs"]
mod settings_tests;
