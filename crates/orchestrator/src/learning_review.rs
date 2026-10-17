//! Opt-in durable review scheduling. Stored jobs and quota are bookkeeping;
//! they do not issue provider authority or promote learning proposals.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    learning::{LearningNativePin, LearningScope},
    service::CoordinatorService,
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, ProjectionGuard,
    ProjectionUpdate,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
#[path = "learning_review_enqueue.rs"]
mod enqueue;
pub use enqueue::LearningReviewEnqueuePreparation;
#[path = "learning_review_journal.rs"]
mod journal;
#[path = "learning_review_metadata.rs"]
mod metadata;
#[path = "learning_review_native.rs"]
mod native;
#[path = "learning_review_native_result.rs"]
mod native_result;
pub use metadata::{ReviewMetadataOperation, ReviewMetadataResult, ReviewMetadataSubmission};
pub use native::{
    LearningReviewerDispatch, LearningReviewerPreparation, NativeLearningReview,
    PreparedReviewerLaunch, PreparedReviewerWrite, SubmissionPhase,
};
const FORMAT: u32 = 1;
const PAGE: u64 = 64;
const MAX_REV: u64 = 9_007_199_254_740_991;
const WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
pub const REVIEW_DEADLINE_SECONDS: u64 = 120;
fn unavailable() -> Error {
    Error::InvalidState("Automatic review state is unavailable. Inspect the original queue; no review was dispatched.".into())
}
fn fail(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn key(family: &str, project: Uuid) -> String {
    format!("learning.review.{family}.v1.{project}")
}
fn job_key(original: Uuid) -> String {
    format!("learning.review.job.v1.{original}")
}
fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(fail)?)
    ))
}
fn now_ms() -> Result<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(fail)?
            .as_millis(),
    )
    .map_err(fail)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSettings {
    pub format: u32,
    pub project: Uuid,
    pub revision: u64,
    pub enabled: bool,
    pub original_request: Option<ReviewSettingsRequest>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reservation {
    original: Uuid,
    reserved_at_ms: u64,
    unknown: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Quota {
    format: u32,
    project: Uuid,
    revision: u64,
    clock_high_water_ms: u64,
    reservations: Vec<Reservation>,
}
impl Quota {
    fn validate(&self, project: Uuid, revision: u64) -> Result<()> {
        if self.format != FORMAT
            || self.project != project
            || self.revision != revision
            || self.reservations.len() > 3
            || self.clock_high_water_ms > MAX_REV
            || self
                .reservations
                .iter()
                .any(|r| r.original.is_nil() || r.reserved_at_ms > self.clock_high_water_ms)
            || self.reservations.iter().enumerate().any(|(i, r)| {
                self.reservations[..i]
                    .iter()
                    .any(|p| p.original == r.original)
            })
        {
            return Err(unavailable());
        }
        Ok(())
    }
    fn available(&self, observed_ms: u64) -> usize {
        let clock = self.clock_high_water_ms.max(observed_ms);
        3usize.saturating_sub(
            self.reservations
                .iter()
                .filter(|r| r.unknown || clock.saturating_sub(r.reserved_at_ms) < WINDOW_MS)
                .count(),
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    format: u32,
    project: Uuid,
    revision: u64,
    next: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatalogPage {
    format: u32,
    project: Uuid,
    page: u64,
    originals: Vec<Uuid>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewPhase {
    Queued,
    Cancelled,
    AttemptReserved,
    SubmissionUnknown,
    ProposalAvailable,
    Rejected,
    Expired,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewEvidence {
    pub pin: LearningNativePin,
    pub source_digest: String,
    pub redacted_digest: String,
    pub redacted_context: String,
    pub omissions: Vec<String>,
}
/// Historical original reservation; restoring these bytes grants no dispatch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAttempt {
    pub original: Uuid,
    pub manifest_digest: String,
    pub settings_revision: u64,
    pub lifecycle_generation: u64,
    pub policy_digest: String,
    pub reserved_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<serde_json::Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewJob {
    pub format: u32,
    pub original: Uuid,
    pub project: Uuid,
    pub revision: u64,
    pub sequence: u64,
    pub lifecycle_generation: u64,
    pub settings_revision: u64,
    pub queued_at_ms: u64,
    pub evidence_digest: String,
    pub evidence: ReviewEvidence,
    pub phase: ReviewPhase,
    pub attempts: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<ReviewAttempt>,
    pub deadline_seconds: u64,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewQueue {
    pub project: Uuid,
    pub settings: Option<ReviewSettings>,
    pub jobs: Vec<ReviewJob>,
    pub after: u64,
    pub upper_bound: u64,
    pub has_more: bool,
    pub quota_remaining: Option<usize>,
    pub execution_available: bool,
    pub omissions: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEnqueueReceipt {
    pub original: Option<Uuid>,
    pub phase: Option<ReviewPhase>,
    pub duplicate: bool,
    pub omitted: Option<String>,
    pub execution_available: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSettingsRequest {
    pub scope: LearningScope,
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub enabled: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewCancelRequest {
    pub project: Uuid,
    pub original: Uuid,
    pub expected_revision: u64,
    pub command_id: Uuid,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewQueueRequest {
    pub project: Uuid,
    pub after: u64,
    pub upper_bound: Option<u64>,
    pub limit: usize,
}

/// Only inserted atomically alongside a genuinely new native project. Existing
/// missing state remains unavailable; enabling cannot initialize an empty quota.
pub(crate) fn fresh_project_state(project: Uuid) -> Vec<ProjectionUpdate> {
    let values = [
        (
            key("settings", project),
            serde_json::to_value(ReviewSettings {
                format: FORMAT,
                project,
                revision: 1,
                enabled: false,
                original_request: None,
            })
            .expect("fixed settings"),
        ),
        (
            key("quota", project),
            serde_json::to_value(Quota {
                format: FORMAT,
                project,
                revision: 1,
                clock_high_water_ms: 0,
                reservations: vec![],
            })
            .expect("fixed quota"),
        ),
        (
            format!("{}.head", key("catalog", project)),
            serde_json::to_value(Catalog {
                format: FORMAT,
                project,
                revision: 1,
                next: 0,
            })
            .expect("fixed catalog"),
        ),
    ];
    values
        .into_iter()
        .map(|(key, value)| ProjectionUpdate {
            key,
            expected_revision: 0,
            value,
        })
        .collect()
}
pub(crate) fn registered(
    service: &CoordinatorService,
    core: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let execution = ExecutionAuthority::new(&service.store).snapshot()?;
    if project.is_nil()
        || execution.core_instance != Some(core.instance())
        || execution.core_generation != core.generation()
        || !service
            .project_catalog(core)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
    {
        return Err(unavailable());
    }
    Ok(vec![
        ProjectionGuard {
            key: crate::execution::KEY.into(),
            expected_revision: execution.revision,
        },
        crate::project_lifecycle::active_project_fence(&service.store, project)?.projection_guard,
    ])
}
fn selected(
    service: &CoordinatorService,
    core: &CoreSession,
    scope: &LearningScope,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = registered(service, core, scope.expected_project_id)?;
    let catalog = service.project_catalog(core)?;
    if catalog.selected_project_id != Some(scope.expected_project_id)
        || catalog.project_revision != scope.expected_project_revision
    {
        return Err(unavailable());
    }
    guards.push(ProjectionGuard {
        key: crate::service::PROJECTION_KEY.into(),
        expected_revision: scope.expected_project_revision,
    });
    Ok(guards)
}
pub(crate) fn settings(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
) -> Result<Option<ReviewSettings>> {
    let Some((revision, value)) =
        journal::read::<ReviewSettings>(service, gate, project, &key("settings", project))?
    else {
        return Ok(None);
    };
    if value.format != FORMAT
        || value.project != project
        || value.revision != revision
        || (revision == 1) != value.original_request.is_none()
        || value.original_request.as_ref().is_some_and(|r| {
            r.command_id.is_nil()
                || r.scope.expected_project_id != project
                || r.expected_revision.checked_add(1) != Some(revision)
                || r.enabled != value.enabled
        })
    {
        return Err(unavailable());
    }
    Ok(Some(value))
}
fn quota(service: &CoordinatorService, gate: &DispatchGuard<'_>, project: Uuid) -> Result<Quota> {
    let (revision, value) = journal::read::<Quota>(service, gate, project, &key("quota", project))?
        .ok_or_else(unavailable)?;
    value.validate(project, revision)?;
    Ok(value)
}
fn catalog(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
) -> Result<Catalog> {
    let (revision, value) = journal::read::<Catalog>(
        service,
        gate,
        project,
        &format!("{}.head", key("catalog", project)),
    )?
    .ok_or_else(unavailable)?;
    if value.format != FORMAT
        || value.project != project
        || value.revision != revision
        || value.next >= MAX_REV
    {
        return Err(unavailable());
    }
    Ok(value)
}
fn page(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    number: u64,
) -> Result<(u64, CatalogPage)> {
    let (revision, value) = journal::read::<CatalogPage>(
        service,
        gate,
        project,
        &format!("{}.page.{number:016}", key("catalog", project)),
    )?
    .ok_or_else(unavailable)?;
    if value.format != FORMAT
        || value.project != project
        || value.page != number
        || value.originals.is_empty()
        || value.originals.len() > PAGE as usize
        || value.originals.iter().any(Uuid::is_nil)
        || value
            .originals
            .iter()
            .enumerate()
            .any(|(i, id)| value.originals[..i].contains(id))
    {
        return Err(unavailable());
    }
    Ok((revision, value))
}
pub(crate) fn read_job(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    original: Uuid,
) -> Result<ReviewJob> {
    let (revision, job) = journal::read::<ReviewJob>(service, gate, project, &job_key(original))?
        .ok_or_else(unavailable)?;
    if job.format != FORMAT
        || job.project != project
        || job.original != original
        || job.revision != revision
        || job.sequence >= MAX_REV
        || job.deadline_seconds != REVIEW_DEADLINE_SECONDS
        || journal::identity(project, &job.evidence_digest) != original
        || job.attempts > 1
        || match &job.attempt {
            None => job.attempts != 0,
            Some(attempt) => {
                job.attempts != 1
                    || attempt.original.is_nil()
                    || attempt.original == job.original
                    || attempt.manifest_digest != job.evidence_digest
                    || attempt.settings_revision == 0
                    || attempt.lifecycle_generation != job.lifecycle_generation
                    || attempt.policy_digest.len() != 64
                    || !attempt.policy_digest.bytes().all(|b| b.is_ascii_hexdigit())
                    || attempt.reserved_at_ms > MAX_REV
            }
        }
        || job.execution_available
        || job.evidence.redacted_context.len() > crate::learning::native::MAX_BYTES
        || hash(&job.evidence)? != job.evidence_digest
        || job.evidence.redacted_digest
            != format!(
                "{:x}",
                Sha256::digest(job.evidence.redacted_context.as_bytes())
            )
    {
        return Err(unavailable());
    }
    Ok(job)
}
impl CoordinatorService {
    pub fn learning_review_queue(
        &self,
        core: &CoreSession,
        request: &ReviewQueueRequest,
    ) -> Result<ReviewQueue> {
        let gate = self.store.dispatch_guard().map_err(fail)?;
        self.learning_review_queue_held(&gate, core, request)
    }
    fn learning_review_queue_held(
        &self,
        gate: &DispatchGuard<'_>,
        core: &CoreSession,
        request: &ReviewQueueRequest,
    ) -> Result<ReviewQueue> {
        if request.limit == 0 || request.limit > 64 {
            return Err(unavailable());
        }
        let budget = self.store.evidence_read_budget(gate).map_err(fail)?;
        registered(self, core, request.project)?;
        let setting = settings(self, gate, request.project)?;
        let Some(setting) = setting else {
            return Ok(ReviewQueue{project:request.project,settings:None,jobs:vec![],after:request.after,upper_bound:0,has_more:false,quota_remaining:None,execution_available:false,omissions:vec!["Legacy automatic-review state is unavailable; learning remains disabled until authenticated migration.".into()]});
        };
        let c = catalog(self, gate, request.project)?;
        let q = quota(self, gate, request.project)?;
        let upper = request.upper_bound.unwrap_or(c.next);
        if request.after > upper || upper > c.next {
            return Err(unavailable());
        }
        let end = upper.min(request.after.saturating_add(request.limit as u64));
        let mut jobs = vec![];
        let mut loaded: Option<(u64, CatalogPage)> = None;
        for sequence in request.after..end {
            let number = sequence / PAGE;
            if loaded.as_ref().is_none_or(|(n, _)| *n != number) {
                loaded = Some((number, page(self, gate, request.project, number)?.1));
            }
            let id = *loaded
                .as_ref()
                .ok_or_else(unavailable)?
                .1
                .originals
                .get((sequence % PAGE) as usize)
                .ok_or_else(unavailable)?;
            let job = read_job(self, gate, request.project, id)?;
            if job.sequence != sequence {
                return Err(unavailable());
            }
            jobs.push(job);
        }
        budget.check().map_err(fail)?;
        Ok(ReviewQueue{project:request.project,settings:Some(setting),jobs,after:end,upper_bound:upper,has_more:end<upper,quota_remaining:Some(q.available(now_ms()?)),execution_available:false,omissions:vec!["Automatic dispatch awaits a qualified restricted reviewer and typed request-claim activation. Queued jobs do not spend provider quota or promote learning.".into()]})
    }
    pub fn set_learning_review_settings(
        &self,
        core: &CoreSession,
        request: &ReviewSettingsRequest,
    ) -> Result<ReviewSettings> {
        let gate = self.store.dispatch_guard().map_err(fail)?;
        self.set_learning_review_settings_held(&gate, core, request)
    }
    fn set_learning_review_settings_held(
        &self,
        gate: &DispatchGuard<'_>,
        core: &CoreSession,
        request: &ReviewSettingsRequest,
    ) -> Result<ReviewSettings> {
        if request.command_id.is_nil()
            || request.expected_revision == 0
            || request.expected_revision >= MAX_REV
        {
            return Err(unavailable());
        }
        let project = request.scope.expected_project_id;
        registered(self, core, project)?;
        if let Some(prior) = journal::original::<ReviewSettings>(
            self,
            gate,
            project,
            &key("settings", project),
            request.command_id,
        )? {
            if prior.revision != request.expected_revision + 1
                || prior.enabled != request.enabled
                || prior.project != project
                || prior.original_request.as_ref() != Some(request)
            {
                return Err(unavailable());
            }
            return Ok(prior);
        }
        let mut guards = selected(self, core, &request.scope)?;
        let mut current = settings(self, gate, project)?.ok_or_else(unavailable)?;
        let q = quota(self, gate, project)?;
        let c = catalog(self, gate, project)?;
        if current.revision != request.expected_revision {
            return Err(unavailable());
        }
        guards.extend([
            ProjectionGuard {
                key: key("quota", project),
                expected_revision: q.revision,
            },
            ProjectionGuard {
                key: format!("{}.head", key("catalog", project)),
                expected_revision: c.revision,
            },
        ]);
        current.revision = current
            .revision
            .checked_add(1)
            .filter(|n| *n < MAX_REV)
            .ok_or_else(unavailable)?;
        current.enabled = request.enabled;
        current.original_request = Some(request.clone());
        journal::commit(
            self,
            gate,
            project,
            journal::Write {
                key: &key("settings", project),
                revision: request.expected_revision,
                command: request.command_id,
                value: &current,
                updates: &[],
                guards: &guards,
            },
        )?;
        Ok(current)
    }
    /// This fixed producer accepts only an exact authenticated native evidence
    /// pin. Disabled learning performs no evidence read and no provider work.
    pub fn enqueue_learning_review(
        &self,
        core: &CoreSession,
        project: Uuid,
        pin: &LearningNativePin,
    ) -> Result<ReviewEnqueueReceipt> {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let control = codeswitch_storage::ReviewerEnqueueControl::new(
            &stop,
            std::time::Instant::now() + std::time::Duration::from_secs(REVIEW_DEADLINE_SECONDS),
        );
        self.enqueue_learning_review_controlled(core, project, pin, &control)
    }
    fn enqueue_learning_review_controlled(
        &self,
        core: &CoreSession,
        project: Uuid,
        pin: &LearningNativePin,
        control: &codeswitch_storage::ReviewerEnqueueControl<'_>,
    ) -> Result<ReviewEnqueueReceipt> {
        let gate = self.store.dispatch_guard().map_err(fail)?;
        self.enqueue_learning_review_held(&gate, core, project, pin, control)
    }
    fn enqueue_learning_review_held(
        &self,
        gate: &DispatchGuard<'_>,
        core: &CoreSession,
        project: Uuid,
        pin: &LearningNativePin,
        control: &codeswitch_storage::ReviewerEnqueueControl<'_>,
    ) -> Result<ReviewEnqueueReceipt> {
        let mut guards = registered(self, core, project)?;
        let Some(setting) = settings(self, gate, project)? else {
            return Ok(ReviewEnqueueReceipt {
                original: None,
                phase: None,
                duplicate: false,
                omitted: Some("Automatic review state is unavailable; no job created.".into()),
                execution_available: false,
            });
        };
        if !setting.enabled {
            return Ok(ReviewEnqueueReceipt {
                original: None,
                phase: None,
                duplicate: false,
                omitted: Some("Automatic learning is disabled.".into()),
                execution_available: false,
            });
        }
        let budget = self.store.evidence_read_budget(gate).map_err(fail)?;
        let source = crate::learning::native::resolve(self, project, pin)?;
        let decoded: serde_json::Value = serde_json::from_str(&source.context).map_err(fail)?;
        let redacted_context =
            serde_json::to_string(&codeswitch_storage::redact_value(&decoded)).map_err(fail)?;
        codeswitch_storage::screen_bytes(redacted_context.as_bytes()).map_err(fail)?;
        let mut omissions = source.omissions;
        omissions.push("Only the selected retained native observation is included. Known credential patterns are redacted; this is not a general sensitive-data detector. No tools or promotion authority accompany this evidence.".into());
        let evidence = ReviewEvidence {
            pin: pin.clone(),
            source_digest: source.context_digest,
            redacted_digest: format!("{:x}", Sha256::digest(redacted_context.as_bytes())),
            redacted_context,
            omissions,
        };
        let evidence_digest = hash(&evidence)?;
        let original = journal::identity(project, &evidence_digest);
        if let Some(prior) =
            journal::original::<ReviewJob>(self, gate, project, &job_key(original), original)?
        {
            if prior.project != project
                || prior.original != original
                || prior.evidence_digest != evidence_digest
            {
                return Err(unavailable());
            }
            let current = read_job(self, gate, project, original)?;
            return Ok(ReviewEnqueueReceipt {
                original: Some(original),
                phase: Some(current.phase),
                duplicate: true,
                omitted: None,
                execution_available: false,
            });
        }
        let mut c = catalog(self, gate, project)?;
        let q = quota(self, gate, project)?;
        let number = c.next / PAGE;
        let (page_revision, mut p) = if c.next % PAGE == 0 {
            (
                0,
                CatalogPage {
                    format: FORMAT,
                    project,
                    page: number,
                    originals: vec![],
                },
            )
        } else {
            page(self, gate, project, number)?
        };
        if p.originals.len() as u64 != c.next % PAGE {
            return Err(unavailable());
        }
        p.originals.push(original);
        let job = ReviewJob {
            format: FORMAT,
            original,
            project,
            revision: 1,
            sequence: c.next,
            lifecycle_generation: source.lifecycle_generation,
            settings_revision: setting.revision,
            queued_at_ms: now_ms()?,
            evidence_digest: evidence_digest.clone(),
            evidence,
            phase: ReviewPhase::Queued,
            attempts: 0,
            attempt: None,
            deadline_seconds: REVIEW_DEADLINE_SECONDS,
            execution_available: false,
        };
        let previous_catalog = c.revision;
        c.revision += 1;
        c.next += 1;
        guards.extend([
            ProjectionGuard {
                key: key("settings", project),
                expected_revision: setting.revision,
            },
            ProjectionGuard {
                key: key("quota", project),
                expected_revision: q.revision,
            },
        ]);
        let updates = [
            ProjectionUpdate {
                key: format!("{}.head", key("catalog", project)),
                expected_revision: previous_catalog,
                value: serde_json::to_value(c).map_err(fail)?,
            },
            ProjectionUpdate {
                key: format!("{}.page.{number:016}", key("catalog", project)),
                expected_revision: page_revision,
                value: serde_json::to_value(p).map_err(fail)?,
            },
            ProjectionUpdate {
                key: format!("{}.{evidence_digest}", key("evidence", project)),
                expected_revision: 0,
                value: serde_json::json!({"format":FORMAT,"project":project,"original":original,"evidenceDigest":evidence_digest}),
            },
        ];
        budget.check().map_err(fail)?;
        journal::commit_controlled(
            self,
            gate,
            project,
            journal::Write {
                key: &job_key(original),
                revision: 0,
                command: original,
                value: &job,
                updates: &updates,
                guards: &guards,
            },
            Some(control),
        )?;
        Ok(ReviewEnqueueReceipt {
            original: Some(original),
            phase: Some(ReviewPhase::Queued),
            duplicate: false,
            omitted: None,
            execution_available: false,
        })
    }
    pub fn cancel_learning_review(
        &self,
        core: &CoreSession,
        request: &ReviewCancelRequest,
    ) -> Result<ReviewJob> {
        let gate = self.store.dispatch_guard().map_err(fail)?;
        self.cancel_learning_review_held(&gate, core, request)
    }
    fn cancel_learning_review_held(
        &self,
        gate: &DispatchGuard<'_>,
        core: &CoreSession,
        request: &ReviewCancelRequest,
    ) -> Result<ReviewJob> {
        if request.original.is_nil()
            || request.command_id.is_nil()
            || request.expected_revision == 0
            || request.expected_revision >= MAX_REV
        {
            return Err(unavailable());
        }
        let guards = registered(self, core, request.project)?;
        if let Some(prior) = journal::original::<ReviewJob>(
            self,
            gate,
            request.project,
            &job_key(request.original),
            request.command_id,
        )? {
            if prior.original != request.original
                || prior.revision != request.expected_revision + 1
                || prior.phase != ReviewPhase::Cancelled
            {
                return Err(unavailable());
            }
            return Ok(prior);
        }
        let mut job = read_job(self, gate, request.project, request.original)?;
        if job.revision != request.expected_revision
            || job.phase != ReviewPhase::Queued
            || job.attempts != 0
        {
            return Err(unavailable());
        }
        job.revision = job
            .revision
            .checked_add(1)
            .filter(|n| *n < MAX_REV)
            .ok_or_else(unavailable)?;
        job.phase = ReviewPhase::Cancelled;
        journal::commit(
            self,
            gate,
            request.project,
            journal::Write {
                key: &job_key(request.original),
                revision: request.expected_revision,
                command: request.command_id,
                value: &job,
                updates: &[],
                guards: &guards,
            },
        )?;
        Ok(job)
    }
}
#[cfg(test)]
#[path = "learning_review_tests.rs"]
mod tests;
