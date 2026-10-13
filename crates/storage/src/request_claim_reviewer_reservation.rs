//! One atomic reviewer identity/quota/global-slot reservation. A fresh identity
//! is not qualified runtime, spending admission, an outbound permit or a writer.
use super::*;
use crate::commit_engine::execution_receipts::{self, original_companion};
use crate::NativeNamespaceSelection;
use std::time::{SystemTime, UNIX_EPOCH};
const SCHEDULER: &str = "learning.review.scheduler.v1";
const WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_REV: u64 = 9_007_199_254_740_991;
/// Native admission prepares the exact next shared account/project counters.
/// No renderer decoder exists. All guards are compared in the same transaction.
pub struct ReviewerReservationSpec {
    pub project: Uuid,
    pub job: Uuid,
    pub expected_job_revision: u64,
    pub expected_settings_revision: u64,
    pub policy_digest: String,
    pub admission_binding: Value,
    pub core_guard: ProjectionGuard,
    pub lifecycle_guard: ProjectionGuard,
    pub guards: Vec<ProjectionGuard>,
    pub admission_update: ProjectionUpdate,
}
/// Exactly one reservation can produce this native value. Loading/recovering a
/// job returns only Existing. Native restricted qualification and shared spending
/// admission must separately be retained at the actual outbound boundary.
pub struct FreshReviewerClaim {
    identity: ReviewerRequestIdentity,
}
impl FreshReviewerClaim {
    pub fn into_identity(self) -> ReviewerRequestIdentity {
        self.identity
    }
}
pub enum ReviewerAttemptReservation {
    Fresh {
        receipt: CommitResult,
        claim: FreshReviewerClaim,
        job: Value,
    },
    Existing {
        receipt: CommitResult,
        identity: ReviewerRequestIdentity,
        job: Value,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reservation {
    original: Uuid,
    reserved_at_ms: u64,
    unknown: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Quota {
    format: u32,
    project: Uuid,
    revision: u64,
    clock_high_water_ms: u64,
    reservations: Vec<Reservation>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scheduler {
    format: u32,
    revision: u64,
    genesis: Uuid,
    clock_high_water_ms: u64,
    active: Option<ReviewerRequestIdentity>,
}
fn application() -> InventoryAttribution {
    InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    }
}
fn current(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    owner: &InventoryOwnership,
    b: &mut reviewer_namespace::Budget,
) -> Result<Projection> {
    b.charge(512)?;
    let (revision,length):(u64,usize)=c.query_row("SELECT revision,length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",[name],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if length > CLAIM_PROJECTION_BYTES {
        return Err(Error::InvalidInput);
    }
    b.charge(length)?;
    let bytes: String = c.query_row(
        "SELECT value_json FROM projections WHERE projection_key=?1",
        [name],
        |r| bounded_text(r, 0, CLAIM_PROJECTION_BYTES),
    )?;
    let projection = Projection {
        revision,
        value: serde_json::from_str(&bytes)?,
    };
    if inventory::projection_revision_with_ownership_in(c, name)? != Some((revision, owner.clone()))
    {
        return Err(Error::IntegrityFailed);
    }
    b.charge(512)?;
    let original:String=c.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[name],|r|bounded_text(r,0,256))?;
    let primary: String = c.query_row(
        "SELECT projection_key FROM commands WHERE command_id=?1",
        [&original],
        |r| bounded_text(r, 0, 256),
    )?;
    if primary == name {
        original_companion::authenticate_primary(c, key, name, &original, &projection, &mut |n| {
            b.charge(n)
        })?;
    } else {
        original_companion::authenticate(
            c,
            key,
            &primary,
            &original,
            name,
            &projection,
            &mut |n| b.charge(n),
        )?;
    }
    Ok(projection)
}
impl Quota {
    fn reserve(&mut self, project: Uuid, revision: u64, attempt: Uuid, now: u64) -> Result<()> {
        if self.format != 1
            || self.project != project
            || self.revision != revision
            || revision >= MAX_REV - 1
            || now > MAX_REV
            || now < self.clock_high_water_ms
            || self.reservations.len() > 3
            || self
                .reservations
                .iter()
                .any(|r| r.original.is_nil() || r.reserved_at_ms > self.clock_high_water_ms)
            || self.reservations.iter().enumerate().any(|(i, r)| {
                self.reservations[..i]
                    .iter()
                    .any(|old| old.original == r.original)
            })
        {
            return Err(Error::IntegrityFailed);
        }
        // Unknown submission is never recycled, even after a day or restart.
        self.reservations
            .retain(|r| r.unknown || now.saturating_sub(r.reserved_at_ms) < WINDOW_MS);
        if self.reservations.len() >= 3 {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        self.reservations.push(Reservation {
            original: attempt,
            reserved_at_ms: now,
            unknown: true,
        });
        self.clock_high_water_ms = now;
        self.revision += 1;
        Ok(())
    }
}
impl Store {
    /// Native-only bookkeeping producer. The caller holds current Core/runtime
    /// and foreground ownership while deriving shared admission counters. This
    /// method cannot send input; a dropped Fresh result cannot be reconstructed.
    pub fn reserve_reviewer_attempt_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        spec: &ReviewerReservationSpec,
    ) -> Result<ReviewerAttemptReservation> {
        self.validate_dispatch_guard(gate)?;
        if spec.project.is_nil()
            || spec.job.is_nil()
            || !valid_hash(&spec.policy_digest)
            || !spec.admission_binding.is_object()
            || serde_json::to_vec(&spec.admission_binding)?.len() > 64 * 1024
            || format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&spec.admission_binding)?)
            ) != spec.policy_digest
            || spec.expected_job_revision == 0
            || spec.expected_job_revision >= MAX_REV - 1
            || spec.expected_settings_revision == 0
            || spec.expected_settings_revision >= MAX_REV
            || spec.core_guard.key != "execution.authority.v1"
            || spec.core_guard.expected_revision == 0
            || spec.lifecycle_guard.key != format!("project.lifecycle.v1.{}", spec.project)
            || spec.admission_update.key != "execution.admission.v1"
            || spec.admission_update.expected_revision == 0
        {
            return Err(Error::InvalidInput);
        }
        let now = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Error::InvalidInput)?
                .as_millis(),
        )
        .map_err(|_| Error::InvalidInput)?;
        let name = format!("learning.review.job.v1.{}", spec.job);
        let project = InventoryAttribution::project(spec.project.to_string());
        let mut c = self.lock()?;
        let namespace_before = crate::namespace_initialization::current::stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        reviewer_namespace::import::require_ready(&tx, &self.key)?;
        let genesis = reviewer_namespace::import::scheduler_origin(&tx, &self.key)?;
        let mut b = reviewer_namespace::Budget::new();
        let root = census_point::authenticated_root(&tx, &self.key, &mut |n| b.charge(n))?;
        if root.commit.body.version != 2 {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        b.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
        let Some(ClaimLeaf::Reviewer(queue)) =
            prove(&tx, &root.commit.body.root_hash, spec.job)?.leaf
        else {
            return Err(Error::IntegrityFailed);
        };
        if queue.identity.domain != ReviewerRequestDomain::ReviewQueue
            || queue.identity.project_id != spec.project
        {
            return Err(Error::IdempotencyConflict);
        }
        reviewer::authenticate_original(&tx, &self.key, &queue, &mut |n| b.charge(n))?;
        let job = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::LearningReviewJob {
                project: spec.project,
                job: spec.job,
            },
            &mut |n| b.charge(n),
        )?;
        if let Some(attempt) = job.value.get("attempt") {
            let request = uuid(
                attempt
                    .get("original")
                    .and_then(Value::as_str)
                    .ok_or(Error::IntegrityFailed)?,
            )?;
            b.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
            let Some(ClaimLeaf::Reviewer(leaf)) =
                prove(&tx, &root.commit.body.root_hash, request)?.leaf
            else {
                return Err(Error::IntegrityFailed);
            };
            if leaf.identity.domain != ReviewerRequestDomain::ReviewAttempt
                || leaf.identity.job_id != spec.job
                || leaf.identity.project_id != spec.project
                || leaf.identity.manifest_digest != queue.identity.manifest_digest
                || job.revision < leaf.projection_revision
                || job.value.get("attempts").and_then(Value::as_u64) != Some(1)
                || job.value.get("evidenceDigest").and_then(Value::as_str)
                    != Some(&queue.identity.manifest_digest)
                || attempt.get("manifestDigest").and_then(Value::as_str)
                    != Some(&leaf.identity.manifest_digest)
                || attempt.get("settingsRevision").and_then(Value::as_u64)
                    != Some(leaf.identity.settings_revision)
                || attempt.get("lifecycleGeneration").and_then(Value::as_u64)
                    != Some(leaf.identity.lifecycle_generation)
                || attempt.get("policyDigest").and_then(Value::as_str)
                    != leaf.identity.policy_digest.as_deref()
            {
                return Err(Error::IntegrityFailed);
            }
            let (receipt, _) =
                reviewer::authenticate_original(&tx, &self.key, &leaf, &mut |n| b.charge(n))?;
            tx.commit()?;
            return Ok(ReviewerAttemptReservation::Existing {
                receipt,
                identity: leaf.identity,
                job: job.value,
            });
        }
        if job.revision != spec.expected_job_revision
            || job.value.get("phase").and_then(Value::as_str) != Some("queued")
            || job.value.get("attempts").and_then(Value::as_u64) != Some(0)
            || job.value.get("evidenceDigest").and_then(Value::as_str)
                != Some(&queue.identity.manifest_digest)
        {
            return Err(Error::IntegrityFailed);
        }
        let settings_name = format!("learning.review.settings.v1.{}", spec.project);
        let settings = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::LearningReviewSettings {
                project: spec.project,
            },
            &mut |n| b.charge(n),
        )?;
        if settings.revision != spec.expected_settings_revision
            || settings.value.get("enabled").and_then(Value::as_bool) != Some(true)
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        // Counter and Core CAS alone do not authenticate same-revision public
        // bytes. Their exact inventoried originals must still be intact.
        let core = current(
            &tx,
            &self.key,
            &spec.core_guard.key,
            &application().ownership,
            &mut b,
        )?;
        let admission = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::Admission,
            &mut |n| b.charge(n),
        )?;
        if core.revision != spec.core_guard.expected_revision
            || admission.revision != spec.admission_update.expected_revision
            || spec
                .admission_update
                .value
                .get("revision")
                .and_then(Value::as_u64)
                != admission.revision.checked_add(1)
        {
            return Err(Error::IntegrityFailed);
        }
        let scheduler = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::LearningReviewScheduler,
            &mut |n| b.charge(n),
        )?;
        let mut slot: Scheduler = serde_json::from_value(scheduler.value)?;
        if slot.format != 1
            || slot.revision != scheduler.revision
            || slot.revision >= MAX_REV - 1
            || slot.genesis != genesis
            || slot.clock_high_water_ms > now
            || now > MAX_REV
            || slot.active.is_some()
        {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        active_lifecycle(&tx, &spec.lifecycle_guard)?;
        let generation:Option<u64>=tx.query_row("SELECT json_extract(value_json,'$.generation') FROM projections WHERE projection_key=?1",[&spec.lifecycle_guard.key],|r|r.get(0)).optional()?;
        let generation = generation.unwrap_or(0);
        if job.value.get("lifecycleGeneration").and_then(Value::as_u64) != Some(generation) {
            return Err(Error::IntegrityFailed);
        }
        let quota_name = format!("learning.review.quota.v1.{}", spec.project);
        let quota = self.require_native_namespace_current_in(
            &tx,
            NativeNamespaceSelection::LearningReviewQuota {
                project: spec.project,
            },
            &mut |n| b.charge(n),
        )?;
        let mut budget: Quota = serde_json::from_value(quota.value)?;
        let request = Uuid::new_v4();
        #[cfg(test)]
        fault::observe("identity_chosen", request)?;
        b.charge((DEPTH + 1) * (NODE_BYTES + 256))?;
        let proof = prove(&tx, &root.commit.body.root_hash, request)?;
        if proof.leaf.is_some()
            || execution_receipts::command_evidence_present(&tx, &request.to_string(), &mut |n| {
                b.charge(n)
            })?
        {
            // A collision is an error. Never generate another attempt identity.
            return Err(Error::IdempotencyConflict);
        }
        budget.reserve(spec.project, quota.revision, request, now)?;
        let identity = ReviewerRequestIdentity {
            domain: ReviewerRequestDomain::ReviewAttempt,
            request_id: request,
            project_id: spec.project,
            job_id: spec.job,
            manifest_digest: queue.identity.manifest_digest,
            settings_revision: settings.revision,
            lifecycle_generation: generation,
            policy_digest: Some(spec.policy_digest.clone()),
        };
        slot.active = Some(identity.clone());
        slot.clock_high_water_ms = now;
        slot.revision += 1;
        let mut value = job.value;
        value["revision"] = Value::from(job.revision + 1);
        value["phase"] = Value::from("attemptReserved");
        value["attempts"] = Value::from(1);
        value["attempt"] = serde_json::json!({"original":request,"manifestDigest":identity.manifest_digest,"settingsRevision":identity.settings_revision,"lifecycleGeneration":generation,"policyDigest":spec.policy_digest,"reservedAtMs":now,"admission":spec.admission_binding});
        let leaf = reviewer::from_original(
            &execution_receipts::census_range::review_namespace::JobOriginal {
                command: request.to_string(),
                name: name.clone(),
                revision: job.revision + 1,
                value: value.clone(),
            },
        )?
        .ok_or(Error::IntegrityFailed)?;
        if leaf.identity != identity {
            return Err(Error::IntegrityFailed);
        }
        let previous_root = root.digest.clone();
        let claim = reviewer_queue::prospective_root(root, &leaf, proof, &self.key)?;
        let events = [claim.root_event()?];
        let updates = [
            ProjectionUpdate {
                key: quota_name.clone(),
                expected_revision: quota.revision,
                value: serde_json::to_value(budget)?,
            },
            ProjectionUpdate {
                key: SCHEDULER.into(),
                expected_revision: scheduler.revision,
                value: serde_json::to_value(slot)?,
            },
            spec.admission_update.clone(),
        ];
        let inventory = CommitInventory {
            primary: project.clone(),
            command: project.clone(),
            events: vec![application()],
            companions: [
                (quota_name, project),
                (SCHEDULER.into(), application()),
                (spec.admission_update.key.clone(), application()),
            ]
            .into(),
        };
        let mut guards = spec.guards.clone();
        guards.extend([
            spec.core_guard.clone(),
            spec.lifecycle_guard.clone(),
            ProjectionGuard {
                key: settings_name,
                expected_revision: settings.revision,
            },
        ]);
        let command = request.to_string();
        let prepared = commit_engine::PreparedCommit::new(
            &name,
            job.revision,
            &command,
            &value,
            &events,
            &updates,
            &guards,
            Some(&inventory),
            claim.additional_commit_bytes()?,
        )?;
        b.charge(prepared.commit_bytes)?;
        let permit =
            reviewer_queue::namespace_permit(prepared.reviewer_fingerprint(), &previous_root);
        let prepared = prepared.with_reviewer(permit);
        claim.validate(&tx, &self.key)?;
        #[cfg(test)]
        fault::observe("prepared_validated", request)?;
        let receipt = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        #[cfg(test)]
        fault::observe("companions_staged", request)?;
        claim.publish(&tx, &receipt)?;
        #[cfg(test)]
        fault::observe("root_staged", request)?;
        b.charge(0)?;
        #[cfg(test)]
        fault::observe("before_commit", request)?;
        tx.commit()?;
        #[cfg(test)]
        fault::observe("committed", request)?;
        self.advance_namespace_cache_after_native_commit(&c, namespace_before, &command);
        Ok(ReviewerAttemptReservation::Fresh {
            receipt,
            claim: FreshReviewerClaim { identity },
            job: value,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_refuses_backward_clock_and_retains_unknown_reservations_forever() {
        let project = Uuid::new_v4();
        let mut quota = Quota {
            format: 1,
            project,
            revision: 1,
            clock_high_water_ms: 500,
            reservations: vec![],
        };
        assert!(quota.reserve(project, 1, Uuid::new_v4(), 499).is_err());
        for _ in 0..3 {
            quota
                .reserve(project, quota.revision, Uuid::new_v4(), 500)
                .unwrap();
        }
        assert_eq!(quota.reservations.len(), 3);
        assert!(quota
            .reserve(project, quota.revision, Uuid::new_v4(), 500 + WINDOW_MS * 2)
            .is_err());
        assert!(quota.reservations.iter().all(|r| r.unknown));
        // Only separately authenticated settlement may supply a settled row.
        quota.reservations[0].unknown = false;
        quota
            .reserve(project, quota.revision, Uuid::new_v4(), 500 + WINDOW_MS)
            .unwrap();
        assert_eq!(quota.reservations.len(), 3);
        assert_eq!(quota.clock_high_water_ms, 500 + WINDOW_MS);
    }
}

// Test-binary-only observation; no production callback, environment switch or
// dispatch/recovery authority is added. Only the actual child thread arms it.
#[cfg(test)]
pub(super) mod fault {
    use super::*;
    use std::cell::Cell;
    type Observer = fn(&str, Uuid) -> Result<()>;
    thread_local! {
        static OBSERVER: Cell<Option<Observer>> = const { Cell::new(None) };
    }
    pub(in crate::request_claims) fn arm(observer: Observer) {
        OBSERVER.with(|slot| assert!(slot.replace(Some(observer)).is_none()));
    }
    pub(super) fn observe(point: &str, original: Uuid) -> Result<()> {
        OBSERVER.with(|slot| {
            slot.get()
                .map_or(Ok(()), |observe| observe(point, original))
        })
    }
}
