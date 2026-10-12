//! Protected historical import. A native completed coverage owner is required
//! for every cut. Importing occupied job/attempt identities never yields Fresh.
use super::*;
use crate::commit_engine::execution_receipts::original_companion;
const NAMESPACE: &str = "learning.review.namespace.v1";
pub(in crate::request_claims) const SCHEDULER: &str = "learning.review.scheduler.v1";
fn initial_scheduler(original: Uuid) -> Value {
    serde_json::json!({"format":1,"revision":1,"genesis":original,"clockHighWaterMs":0,"active":null})
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    revision: u64,
    command: Uuid,
    epoch: Uuid,
    coverage_digest: String,
    original_records: u64,
    physical_rows: u64,
    namespace_writes: u64,
    after_original: u64,
    imported_identities: u64,
    complete: bool,
    root_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduler_origin: Option<Uuid>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerBackfillProgress {
    pub after_original: u64,
    pub imported_identities: u64,
    pub historical_iteration_complete: bool,
    pub namespace_ready: bool,
    pub format_two_published: bool,
}
pub(super) struct Import {
    originals: review_namespace::Backfill,
    imported: u64,
    record: Option<Record>,
}
impl Import {
    fn progress(&self) -> Result<ReviewerBackfillProgress> {
        Ok(ReviewerBackfillProgress {
            after_original: self.originals.sequence(),
            imported_identities: self.imported,
            historical_iteration_complete: self.originals.complete()?,
            namespace_ready: self.record.as_ref().is_some_and(|r| r.complete),
            format_two_published: self.record.is_some(),
        })
    }
}
fn validate(record: &Record) -> Result<()> {
    if record.format != 1
        || record.revision == 0
        || record.revision >= i64::MAX as u64
        || record.command.is_nil()
        || record.epoch.is_nil()
        || !valid_hash(&record.coverage_digest)
        || record.scheduler_origin.is_some_and(|id| id.is_nil())
        || record.root_revision < 2
        || record.after_original > record.original_records
        || record.imported_identities > record.after_original
        || (record.complete && record.after_original != record.original_records)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn read(c: &Connection, key: &[u8; 32], budget: &mut Budget) -> Result<Option<Record>> {
    budget.charge(512)?;
    let original = crate::latest_command::latest_command_id_in(c, NAMESPACE)?;
    let metadata:Option<(u64,usize)>=c.query_row("SELECT revision,length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",[NAMESPACE],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((revision, size)) = metadata else {
        if original.is_some() {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    if size > 16384 {
        return Err(Error::InvalidInput);
    }
    budget.charge(size)?;
    let command = original.ok_or(Error::IntegrityFailed)?;
    let bytes: String = c.query_row(
        "SELECT value_json FROM projections WHERE projection_key=?1",
        [NAMESPACE],
        |r| bounded_text(r, 0, 16384),
    )?;
    let value: Value = serde_json::from_str(&bytes)?;
    let record: Record = serde_json::from_value(value.clone())?;
    validate(&record)?;
    if record.revision != revision
        || record.command.to_string() != command
        || inventory::projection_revision_with_ownership_in(c, NAMESPACE)?
            != Some((
                revision,
                InventoryOwnership {
                    application: true,
                    projects: vec![],
                },
            ))
    {
        return Err(Error::IntegrityFailed);
    }
    original_companion::authenticate_primary(
        c,
        key,
        NAMESPACE,
        &command,
        &Projection { revision, value },
        &mut |n| budget.charge(n),
    )?;
    // Current and selected root allocations are bounded and precharged. The
    // protected primary recipe separately binds the original root event bytes.
    budget.charge(4 * ROOT_BYTES + 4096)?;
    census_point::authenticated_root(c, key, &mut |n| budget.charge(n))?;
    authenticate_typed_root_anchor(
        c,
        key,
        record.epoch,
        record.root_revision,
        record.command,
        RootAnchorDomain::ReviewerNamespace,
    )?;
    let root_json: String = c.query_row(
        "SELECT commit_json FROM request_claim_roots WHERE revision=?1",
        [record.root_revision],
        |r| bounded_text(r, 0, ROOT_BYTES),
    )?;
    if serde_json::from_str::<RootCommit>(&root_json)?.body.version != 2 {
        return Err(Error::IntegrityFailed);
    }
    if let Some(original) = record.scheduler_origin {
        original_companion::authenticate(
            c,
            key,
            NAMESPACE,
            &original.to_string(),
            SCHEDULER,
            &Projection {
                revision: 1,
                value: initial_scheduler(original),
            },
            &mut |n| budget.charge(n),
        )?;
    }
    Ok(Some(record))
}
pub(in crate::request_claims) fn scheduler_origin(c: &Connection, key: &[u8; 32]) -> Result<Uuid> {
    let mut budget = Budget::new();
    let record = read(c, key, &mut budget)?
        .filter(|r| r.complete)
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    record
        .scheduler_origin
        .ok_or(Error::RequestClaimArchiveUnavailable)
}
/// Called on Store open/restore only after the reader-format selector is 2.
/// Partial imports remain readable history, but never namespace-ready by version.
pub(crate) fn verify_activated(c: &Connection, key: &[u8; 32]) -> Result<()> {
    let mut budget = Budget::new();
    let record = read(c, key, &mut budget)?.ok_or(Error::IntegrityFailed)?;
    let root = census_point::authenticated_root(c, key, &mut |n| budget.charge(n))?;
    if root.commit.body.version != 2 || root.commit.body.epoch != record.epoch.to_string() {
        return Err(Error::IntegrityFailed);
    }
    budget.charge(0)
}
/// Only the authenticated protected completion record permits a negative tree
/// observation during format2. Partial import keeps every Fresh path closed.
pub(crate) fn require_ready(c: &Connection, key: &[u8; 32]) -> Result<()> {
    let mut budget = Budget::new();
    if !read(c, key, &mut budget)?.is_some_and(|record| record.complete) {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    budget.charge(0)
}

fn prepare_root(
    c: &Connection,
    key: &[u8; 32],
    current: AuthenticatedRoot,
    leaf: Option<&reviewer::ReviewerLeaf>,
    command: Uuid,
    budget: &mut Budget,
) -> Result<PreparedHistoricalClaim> {
    if current.commit.body.revision >= i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let mut nodes = vec![];
    let mut root_hash = current.commit.body.root_hash.clone();
    if let Some(leaf) = leaf {
        reviewer::authenticate_original(c, key, leaf, &mut |n| budget.charge(n))?;
        budget.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
        let proof = prove(c, &root_hash, leaf.identity.request_id)?;
        match proof.leaf {
            Some(ClaimLeaf::Reviewer(existing)) if existing == *leaf => {}
            Some(_) => return Err(Error::IdempotencyConflict),
            None => {
                let node = Node::ReviewerLeaf {
                    value: leaf.clone(),
                };
                root_hash = node_hash(&node)?;
                nodes.push((root_hash.clone(), node));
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
            }
        }
    }
    let root = seal_root(
        key,
        RootBody {
            version: 2,
            epoch: current.commit.body.epoch.clone(),
            revision: current.commit.body.revision + 1,
            root_hash,
            previous_digest: Some(current.digest.clone()),
            command_id: command.to_string(),
        },
    )?;
    Ok(PreparedHistoricalClaim {
        inner: PreparedRequestClaim {
            previous: current,
            root,
            nodes,
            lifecycle_guard: ProjectionGuard {
                key: NAMESPACE.into(),
                expected_revision: 0,
            },
        },
    })
}
impl Store {
    /// Walk the exact original cut and atomically import typed occupied leaves.
    /// This never submits inference or returns a Fresh claim. The caller keeps
    /// the original native owner; after restart a new full census is required.
    pub fn advance_reviewer_namespace_backfill_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        run: &mut ReviewerNamespaceCensus,
    ) -> Result<ReviewerBackfillProgress> {
        self.validate_dispatch_guard(gate)?;
        if run.failed || run.instance != self.archive_instance || !run.scan.complete()? {
            return Err(Error::InvalidInput);
        }
        run.failed = true;
        let mut c = self.lock()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut budget = Budget::new();
        let prior = read(&tx, &self.key, &mut budget)?;
        if prior.is_none() && run.scan.control_seen() {
            return Err(Error::IntegrityFailed);
        }
        if run.import.is_none() {
            run.import = Some(Import {
                originals: run.scan.backfill()?,
                imported: 0,
                record: prior.clone(),
            });
        }
        let state = run.import.as_mut().ok_or(Error::IntegrityFailed)?;
        if state.record != prior {
            return Err(Error::IntegrityFailed);
        }
        if state.originals.complete()? {
            run.failed = false;
            return state.progress();
        }
        let source = state
            .originals
            .next(&tx, &self.key, &mut |n| budget.charge(n))?;
        let leaf = source
            .as_ref()
            .map(reviewer::from_original)
            .transpose()?
            .flatten();
        if let Some(source) = source.as_ref().filter(|s| s.revision > 1) {
            // A status or attempt must follow the already imported queue birth.
            // Merely mentioning a UUID in retained JSON is not occupancy proof.
            let current =
                census_point::authenticated_root(&tx, &self.key, &mut |n| budget.charge(n))?;
            let job = uuid(
                source
                    .name
                    .strip_prefix("learning.review.job.v1.")
                    .ok_or(Error::IntegrityFailed)?,
            )?;
            budget.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
            let Some(ClaimLeaf::Reviewer(queue)) =
                prove(&tx, &current.commit.body.root_hash, job)?.leaf
            else {
                return Err(Error::IntegrityFailed);
            };
            if queue.identity.domain != ReviewerRequestDomain::ReviewQueue
                || source.value.get("project").and_then(Value::as_str)
                    != Some(&queue.identity.project_id.to_string())
                || source.value.get("evidenceDigest").and_then(Value::as_str)
                    != Some(&queue.identity.manifest_digest)
            {
                return Err(Error::IntegrityFailed);
            }
            reviewer::authenticate_original(&tx, &self.key, &queue, &mut |n| budget.charge(n))?;
            if let Some(attempt) = source.value.get("attempt").filter(|_| leaf.is_none()) {
                let request = uuid(
                    attempt
                        .get("original")
                        .and_then(Value::as_str)
                        .ok_or(Error::IntegrityFailed)?,
                )?;
                budget.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
                let Some(ClaimLeaf::Reviewer(prior_attempt)) =
                    prove(&tx, &current.commit.body.root_hash, request)?.leaf
                else {
                    return Err(Error::IntegrityFailed);
                };
                if prior_attempt.identity.domain != ReviewerRequestDomain::ReviewAttempt
                    || prior_attempt.identity.job_id != job
                    || prior_attempt.identity.project_id != queue.identity.project_id
                    || prior_attempt.identity.manifest_digest != queue.identity.manifest_digest
                {
                    return Err(Error::IntegrityFailed);
                }
                reviewer::authenticate_original(&tx, &self.key, &prior_attempt, &mut |n| {
                    budget.charge(n)
                })?;
            }
        }
        if leaf.is_some() {
            state.imported = state.imported.checked_add(1).ok_or(Error::InvalidInput)?;
        }
        // Before the first typed identity there is no version write or empty
        // activation shortcut. The original iteration remains native custody.
        if prior.is_none() && leaf.is_none() {
            tx.commit()?;
            if stamp(&c)? != run.stamp {
                return Err(Error::IntegrityFailed);
            }
            run.failed = false;
            return state.progress();
        }
        let current = census_point::authenticated_root(&tx, &self.key, &mut |n| budget.charge(n))?;
        let version: u64 = tx.query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get(0),
        )?;
        if (prior.is_none()
            && (version != 1
                || current.commit.body.version != 1
                || leaf
                    .as_ref()
                    .is_none_or(|l| l.identity.domain != ReviewerRequestDomain::ReviewQueue)))
            || (prior.is_some() && (version != 2 || current.commit.body.version != 2))
        {
            return Err(Error::IntegrityFailed);
        }
        let command = Uuid::new_v4();
        let claim = prepare_root(&tx, &self.key, current, leaf.as_ref(), command, &mut budget)?;
        let before = prior.as_ref().map_or(0, |r| r.revision);
        let mut updates = vec![];
        let scheduler_origin =
            if let Some(original) = prior.as_ref().and_then(|r| r.scheduler_origin) {
                Some(original)
            } else {
                // This retained native cut covers every protected namespace write
                // and every physical survivor. Missing public heads alone cannot
                // establish scheduler absence or replace an old global owner.
                if run.scan.scheduler_seen() {
                    return Err(Error::RequestClaimArchiveUnavailable);
                }
                updates.push(ProjectionUpdate {
                    key: SCHEDULER.into(),
                    expected_revision: 0,
                    value: initial_scheduler(command),
                });
                Some(command)
            };
        let record = Record {
            format: 1,
            revision: before.checked_add(1).ok_or(Error::InvalidInput)?,
            command,
            epoch: uuid(&claim.inner.root.body.epoch)?,
            coverage_digest: run.scan.digest().into(),
            original_records: run.scan.originals(),
            physical_rows: run.scan.rows(),
            namespace_writes: run.scan.namespace_writes(),
            after_original: state.originals.sequence(),
            imported_identities: state.imported,
            complete: state.originals.complete()?,
            root_revision: claim.inner.root.body.revision,
            scheduler_origin,
        };
        validate(&record)?;
        let value = serde_json::to_value(&record)?;
        let events = [claim.root_event()?];
        let application = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let inventory = CommitInventory {
            primary: application.clone(),
            command: application.clone(),
            companions: updates
                .iter()
                .map(|u| (u.key.clone(), application.clone()))
                .collect(),
            events: vec![application],
        };
        let command_text = command.to_string();
        let prepared = commit_engine::PreparedCommit::new(
            NAMESPACE,
            before,
            &command_text,
            &value,
            &events,
            &updates,
            &[],
            Some(&inventory),
            claim.additional_commit_bytes()?,
        )?;
        budget.charge(prepared.commit_bytes)?;
        let permit = reviewer_queue::namespace_permit(
            prepared.reviewer_fingerprint(),
            &claim.inner.previous.digest,
        );
        let prepared = prepared.with_reviewer(permit);
        claim.validate(&tx, &self.key)?;
        let receipt = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        claim.publish(&tx, &receipt)?;
        if version==1&&tx.execute("UPDATE storage_format_versions SET version=2 WHERE format='request_claim_archive' AND version=1",[])?!=1 {return Err(Error::IntegrityFailed);}
        budget.charge(0)?;
        tx.commit()?;
        run.stamp = stamp(&c)?;
        state.record = Some(record);
        run.failed = false;
        state.progress()
    }
}

#[cfg(test)]
#[path = "request_claim_reviewer_import_tests.rs"]
mod tests;
