//! Positive typed reviewer identities in the global UUID tree. These readers
//! never report non-use or mint dispatch authority. Format-2 activation is a
//! separate protected cutover; format 2 requires its authenticated original
//! namespace control and root. Partial import never supplies a negative claim.
use super::*;
use crate::commit_engine::execution_receipts::original_companion;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ReviewerRequestDomain {
    ReviewQueue,
    ReviewAttempt,
}

/// Persistable provenance only. A queue UUID has already been used by its
/// enqueue command; an attempt UUID is a distinct, permanently bound original.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewerRequestIdentity {
    pub domain: ReviewerRequestDomain,
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub job_id: Uuid,
    pub manifest_digest: String,
    pub settings_revision: u64,
    pub lifecycle_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<String>,
}
impl ReviewerRequestIdentity {
    fn validate(&self) -> Result<()> {
        if [self.request_id, self.project_id, self.job_id]
            .iter()
            .any(Uuid::is_nil)
            || !valid_hash(&self.manifest_digest)
            || self.settings_revision == 0
            || self.settings_revision >= i64::MAX as u64
            || self.lifecycle_generation >= i64::MAX as u64
            || match self.domain {
                ReviewerRequestDomain::ReviewQueue => {
                    self.request_id != self.job_id || self.policy_digest.is_some()
                }
                ReviewerRequestDomain::ReviewAttempt => {
                    self.request_id == self.job_id
                        || !self.policy_digest.as_ref().is_some_and(|v| valid_hash(v))
                }
            }
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    fn projection_key(&self) -> String {
        format!("learning.review.job.v1.{}", self.job_id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReviewerLeaf {
    pub(super) identity: ReviewerRequestIdentity,
    pub(super) projection_revision: u64,
    pub(super) projection_digest: String,
}
impl ReviewerLeaf {
    pub(super) fn validate(&self) -> Result<()> {
        self.identity.validate()?;
        if !valid_hash(&self.projection_digest)
            || self.projection_revision >= i64::MAX as u64
            || match self.identity.domain {
                ReviewerRequestDomain::ReviewQueue => self.projection_revision != 1,
                ReviewerRequestDomain::ReviewAttempt => self.projection_revision < 2,
            }
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}

/// Reconstruct only typed historical occupancy from an authenticated original.
/// Later cancellation/status records do not allocate another request identity.
pub(super) fn from_original(
    source: &crate::commit_engine::execution_receipts::census_range::review_namespace::JobOriginal,
) -> Result<Option<ReviewerLeaf>> {
    let job = source
        .name
        .strip_prefix("learning.review.job.v1.")
        .ok_or(Error::IntegrityFailed)?;
    let job = uuid(job)?;
    let value = &source.value;
    let project = uuid(
        value
            .get("project")
            .and_then(Value::as_str)
            .ok_or(Error::IntegrityFailed)?,
    )?;
    if value.get("original").and_then(Value::as_str) != Some(&job.to_string())
        || value.get("revision").and_then(Value::as_u64) != Some(source.revision)
    {
        return Err(Error::IntegrityFailed);
    }
    let (domain, selected) = if source.revision == 1 {
        (ReviewerRequestDomain::ReviewQueue, value)
    } else if let Some(attempt) = value.get("attempt") {
        if attempt.get("original").and_then(Value::as_str) != Some(&source.command) {
            // Subsequent status uses the existing attempt; authenticate its
            // original during the dense scan instead of allocating its status.
            return Ok(None);
        }
        (ReviewerRequestDomain::ReviewAttempt, attempt)
    } else {
        if value.get("phase").and_then(Value::as_str) != Some("cancelled")
            || value.get("attempts").and_then(Value::as_u64) != Some(0)
            || value.get("executionAvailable").and_then(Value::as_bool) != Some(false)
        {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    let leaf = ReviewerLeaf {
        identity: ReviewerRequestIdentity {
            domain,
            request_id: uuid(&source.command)?,
            project_id: project,
            job_id: job,
            manifest_digest: value
                .get("evidenceDigest")
                .and_then(Value::as_str)
                .ok_or(Error::IntegrityFailed)?
                .into(),
            settings_revision: selected
                .get("settingsRevision")
                .and_then(Value::as_u64)
                .ok_or(Error::IntegrityFailed)?,
            lifecycle_generation: selected
                .get("lifecycleGeneration")
                .and_then(Value::as_u64)
                .ok_or(Error::IntegrityFailed)?,
            policy_digest: if domain == ReviewerRequestDomain::ReviewAttempt {
                Some(
                    selected
                        .get("policyDigest")
                        .and_then(Value::as_str)
                        .ok_or(Error::IntegrityFailed)?
                        .into(),
                )
            } else {
                None
            },
        },
        projection_revision: source.revision,
        projection_digest: projection_digest(&source.name, source.revision, value)?,
    };
    leaf.validate()?;
    validate_original(&leaf, value)?;
    Ok(Some(leaf))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewerRequestInspection {
    /// Includes missing activation or non-membership. Neither proves that a
    /// raw UUID is unused: pre-cutover protected queue originals may exist.
    Unavailable,
    Occupied {
        epoch: Uuid,
        root_revision: u64,
        identity: ReviewerRequestIdentity,
        receipt: CommitResult,
    },
}

impl Store {
    /// Exact positive typed lookup under the caller's existing native Store
    /// guard. No scan, write, quota reservation, Fresh value or inference occurs.
    pub fn inspect_reviewer_request_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        request: Uuid,
    ) -> Result<ReviewerRequestInspection> {
        self.validate_dispatch_guard(gate)?;
        if project.is_nil() || request.is_nil() {
            return Err(Error::InvalidInput);
        }
        let at = Instant::now();
        let mut bytes = 0usize;
        let mut charge = |n: usize| -> Result<()> {
            bytes = bytes.checked_add(n).ok_or(Error::InvalidInput)?;
            if bytes > 16 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        // Dormant is only unavailable. Authenticate occupied roots through
        // their original protected P/Q/private footprint before reading a leaf.
        let revision: u64 = tx.query_row(
            "SELECT revision FROM request_claim_head WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        let root = if revision == 0 {
            if current_root(&tx, &self.key)?.is_some() {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(ReviewerRequestInspection::Unavailable);
        } else {
            census_point::authenticated_root(&tx, &self.key, &mut charge)?
        };
        charge((DEPTH + 1) * (NODE_BYTES + 256))?;
        let result = match prove(&tx, &root.commit.body.root_hash, request)?.leaf {
            None => ReviewerRequestInspection::Unavailable,
            Some(ClaimLeaf::Ordinary(_)) => return Err(Error::IdempotencyConflict),
            Some(ClaimLeaf::Reviewer(leaf)) => {
                if leaf.identity.project_id != project {
                    return Err(Error::IdempotencyConflict);
                }
                let (receipt, _) = authenticate_original(&tx, &self.key, &leaf, &mut charge)?;
                ReviewerRequestInspection::Occupied {
                    epoch: uuid(&root.commit.body.epoch)?,
                    root_revision: root.commit.body.revision,
                    identity: leaf.identity,
                    receipt,
                }
            }
        };
        charge(0)?;
        tx.commit()?;
        self.validate_dispatch_guard(gate)?;
        Ok(result)
    }
}

/// Authenticate the exact original, not the latest visible job. History edits,
/// redaction and later status changes cannot replace the original binding.
pub(super) fn authenticate_original(
    c: &Connection,
    key: &[u8; 32],
    leaf: &ReviewerLeaf,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(CommitResult, String)> {
    leaf.validate()?;
    let name = leaf.identity.projection_key();
    let command = leaf.identity.request_id.to_string();
    original_companion::charge_original(c, &name, &command, charge)?;
    let source = inventory::authenticated_command_projection_bounded_in(
        c,
        &name,
        &command,
        CLAIM_PROJECTION_BYTES,
    )?
    .ok_or(Error::IntegrityFailed)?;
    if source.ownership != InventoryOwnership::project(leaf.identity.project_id.to_string())
        || source.result.revision != leaf.projection_revision
        || projection_digest(&name, source.result.revision, &source.projection)?
            != leaf.projection_digest
    {
        return Err(Error::IntegrityFailed);
    }
    validate_original(leaf, &source.projection)?;
    original_companion::authenticate_primary(
        c,
        key,
        &name,
        &command,
        &Projection {
            revision: source.result.revision,
            value: source.projection.clone(),
        },
        charge,
    )?;
    let record_digest = digest(&source.projection)?;
    let mut receipt = source.result;
    receipt.duplicate = true;
    charge(0)?;
    Ok((receipt, record_digest))
}

fn validate_original(leaf: &ReviewerLeaf, value: &Value) -> Result<()> {
    let id = &leaf.identity;
    if value.get("format").and_then(Value::as_u64) != Some(1)
        || value.get("original").and_then(Value::as_str) != Some(&id.job_id.to_string())
        || value.get("project").and_then(Value::as_str) != Some(&id.project_id.to_string())
        || value.get("revision").and_then(Value::as_u64) != Some(leaf.projection_revision)
        || value.get("evidenceDigest").and_then(Value::as_str) != Some(&id.manifest_digest)
        || value.get("executionAvailable").and_then(Value::as_bool) != Some(false)
        || value.get("deadlineSeconds").and_then(Value::as_u64) != Some(120)
    {
        return Err(Error::IntegrityFailed);
    }
    let selected = match id.domain {
        ReviewerRequestDomain::ReviewQueue => {
            if value.get("phase").and_then(Value::as_str) != Some("queued")
                || value.get("attempts").and_then(Value::as_u64) != Some(0)
                || value.get("attempt").is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            value
        }
        ReviewerRequestDomain::ReviewAttempt => {
            let attempt = value.get("attempt").ok_or(Error::IntegrityFailed)?;
            if value.get("phase").and_then(Value::as_str) != Some("attemptReserved")
                || value.get("attempts").and_then(Value::as_u64) != Some(1)
                || attempt.get("original").and_then(Value::as_str)
                    != Some(&id.request_id.to_string())
                || attempt.get("manifestDigest").and_then(Value::as_str)
                    != Some(&id.manifest_digest)
                || attempt.get("policyDigest").and_then(Value::as_str)
                    != id.policy_digest.as_deref()
            {
                return Err(Error::IntegrityFailed);
            }
            attempt
        }
    };
    if selected.get("settingsRevision").and_then(Value::as_u64) != Some(id.settings_revision)
        || selected.get("lifecycleGeneration").and_then(Value::as_u64)
            != Some(id.lifecycle_generation)
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

#[cfg(test)]
#[path = "request_claim_reviewer_tests.rs"]
mod tests;
