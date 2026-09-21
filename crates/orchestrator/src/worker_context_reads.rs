//! Current recipient evidence for one originally submitted managed worker.
//! These reads do not move startup delivery prefixes or consumed artifact pins.
use super::*;
use crate::{
    context::OmissionReason,
    plans::TeamPlanSnapshot,
    team_context::{self, TeamContextService, TeamContextSnapshot},
    team_context_preview::{TeamContextPreviewService, TeamEvidenceReadRequest},
    team_inbox::{InboxRole, RecipientInboxEntry, TeamInboxService},
};
use codeswitch_providers::session::WorkerReadRequest;
use codeswitch_storage::redact_text;
use serde_json::{json, Value};
use std::sync::Arc;

const PAGE: u64 = 16;
const MAX_SNAPSHOTS: usize = 16;
const MAX_HANDLES: usize = 256;
const MAX_CALLS: usize = 32;
const MAX_RESPONSE: usize = 65_536;
const MAX_TOTAL: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "tool", deny_unknown_fields)]
enum Request {
    #[serde(rename = "team.snapshot")]
    Snapshot {
        #[serde(default, deserialize_with = "present_cursor")]
        cursor: Option<String>,
    },
    #[serde(rename = "evidence.read", rename_all = "camelCase")]
    Evidence {
        snapshot_id: String,
        sequence: u64,
        update_id: String,
    },
}

#[derive(Clone)]
struct Cursor {
    id: Uuid,
    captured_head: u64,
    upper: u64,
}
#[derive(Clone)]
struct Page {
    id: Uuid,
    entries: Vec<RecipientInboxEntry>,
    next: Option<Cursor>,
}

/// Non-Clone and non-deserializable. Only the original managed submission can
/// mint this owner. Persisted read observations cannot reconstruct it.
pub struct LiveWorkerReads<'store, 'core> {
    store: &'store Store,
    session: &'core CoreSession,
    dispatch_id: Uuid,
    binding: TurnBinding,
    profile_digest: String,
    attempt_digest: String,
    sealed: TeamContextSnapshot,
    excluded: BTreeSet<String>,
    owner: Arc<()>,
    seen_calls: BTreeSet<String>,
    total_bytes: usize,
    pending: Option<Uuid>,
    written: BTreeSet<Uuid>,
    pages: BTreeMap<Uuid, Page>,
    cursors: BTreeMap<Uuid, Cursor>,
}

/// An exact, inert sample retained through uncertain persistence. No public
/// constructor, Clone or Deserialize exists; only its original reader can use it.
pub struct PreparedWorkerRead {
    owner: Arc<()>,
    id: Uuid,
    request: WorkerReadRequest,
    response: String,
    response_digest: String,
    evidence: Value,
    page: Option<Page>,
}
impl PreparedWorkerRead {
    pub fn response_json(&self) -> &str {
        &self.response
    }
    /// Matches the provider's exact contentItems/success reply wrapper digest.
    pub fn response_digest(&self) -> &str {
        &self.response_digest
    }
    pub fn evidence(&self) -> &Value {
        &self.evidence
    }
    pub fn matches_request(&self, request: &WorkerReadRequest) -> bool {
        self.request.request_id() == request.request_id() && self.request.call() == request.call()
    }
}

struct Current {
    execution: ExecutionSnapshot,
    team: TeamPlanSnapshot,
}

impl<'store, 'workspace> ManagedWorkerAdmission<'store, 'workspace> {
    /// Consumes the original permit through the ordinary managed claim exactly
    /// once. A failed queue callback returns no reader and does not permit replay.
    pub fn submit_once_with_worker_reads<'core>(
        &self,
        session: &'core CoreSession,
        permit: DispatchPermit,
        frame: &OutboundFrame,
        submit: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<LiveWorkerReads<'store, 'core>> {
        if !frame
            .profile()
            .is_some_and(|p| p.has_worker_context_reads_v1())
        {
            return Err(unavailable());
        }
        let mut attempt = self
            .service
            .snapshot()?
            .attempts
            .get(&permit.dispatch_id)
            .cloned()
            .ok_or_else(unavailable)?;
        let AdmissionSubject::Worker {
            run_id, action_id, ..
        } = attempt.subject
        else {
            return Err(unavailable());
        };
        let sealed = TeamContextService::new(self.service.store)
            .snapshot(run_id, action_id)?
            .ok_or_else(unavailable)?;
        if attempt.state != AdmissionState::Reserved
            || attempt.core_instance != session.instance()
            || attempt.core_generation != session.generation()
            || sealed.core_instance != session.instance()
            || sealed.core_generation != session.generation()
            || sealed.recipient.role != InboxRole::Worker
            || sealed.recipient.project_id != attempt.project_id
            || sealed.recipient.conversation_id != attempt.conversation_id
            || sealed.package.manifest.content_hash != attempt.context_hash
            || frame.profile_digest() != Some(attempt.profile_hash.as_str())
        {
            return Err(unavailable());
        }
        attempt.state = AdmissionState::Claimed;
        let owner = LiveWorkerReads {
            store: self.service.store,
            session,
            dispatch_id: attempt.dispatch_id,
            binding: frame.binding().cloned().ok_or_else(unavailable)?,
            profile_digest: attempt.profile_hash.clone(),
            attempt_digest: digest(&attempt)?,
            excluded: sealed
                .package
                .manifest
                .omissions
                .iter()
                .filter(|o| o.reason == OmissionReason::UserExcluded)
                .map(|o| o.event_id.clone())
                .collect(),
            sealed,
            owner: Arc::new(()),
            seen_calls: BTreeSet::new(),
            total_bytes: 0,
            pending: None,
            written: BTreeSet::new(),
            pages: BTreeMap::new(),
            cursors: BTreeMap::new(),
        };
        self.submit_once(session, permit, frame, submit)?;
        {
            let _gate = self.claimed_write_guard(session, owner.dispatch_id)?;
            owner.current()?;
        }
        Ok(owner)
    }
}

impl LiveWorkerReads<'_, '_> {
    /// Samples only under the original managed workspace/dependency guard. The
    /// request carries parser correlation; it cannot choose authority or scope.
    pub fn prepare(
        &mut self,
        managed: &ManagedWorkerAdmission<'_, '_>,
        request: &WorkerReadRequest,
    ) -> Result<PreparedWorkerRead> {
        if !std::ptr::eq(self.store, managed.service.store)
            || request.call().binding() != &self.binding
            || self.pending.is_some()
            || self.seen_calls.contains(request.call().call_id())
            || self.seen_calls.len() >= MAX_CALLS
        {
            return Err(unavailable());
        }
        let input = request
            .call()
            .core_request_json()
            .map_err(|_| unavailable())?;
        if input.len() > 1024 {
            return Err(unavailable());
        }
        let parsed: Request = serde_json::from_str(&input).map_err(|_| unavailable())?;
        let _gate = managed.claimed_write_guard(self.session, self.dispatch_id)?;
        let current = self.current()?;
        let (result, page) = match parsed {
            Request::Snapshot { cursor } => self.snapshot(&current, cursor.as_deref())?,
            Request::Evidence {
                snapshot_id,
                sequence,
                update_id,
            } => (
                self.detail(
                    &current,
                    canonical_uuid(&snapshot_id)?,
                    sequence,
                    &update_id,
                )?,
                None,
            ),
        };
        let response = serde_json::to_string(&result).map_err(|_| unavailable())?;
        let total = self
            .total_bytes
            .checked_add(response.len())
            .ok_or_else(unavailable)?;
        if response.len() > MAX_RESPONSE || total > MAX_TOTAL {
            return Err(unavailable());
        }
        // Reauthenticate current owner after source reads. Peer arrivals are not
        // compared to the captured head: this is an immutable as-of response.
        self.current()?;
        let response_digest =
            digest(&json!({"contentItems":[{"type":"inputText","text":response}],"success":true}))?;
        let id = Uuid::new_v4();
        let evidence = json!({
            "schemaVersion":1,"sampleId":id,"dispatchId":self.dispatch_id,
            "binding":self.binding,"profileDigest":self.profile_digest,
            "requestId":request.request_id(),"callId":request.call().call_id(),
            "argumentDigest":request.call().argument_digest(),
            "responseDigest":response_digest,"responseJsonDigest":hash(response.as_bytes()),
            "sample":result,"readOnly":true,"executionAvailable":false
        });
        self.seen_calls.insert(request.call().call_id().into());
        self.total_bytes = total;
        self.pending = Some(id);
        Ok(PreparedWorkerRead {
            owner: self.owner.clone(),
            id,
            request: request.clone(),
            response,
            response_digest,
            evidence,
            page,
        })
    }

    /// The caller has acquired the actual managed claimed-write guard for this
    /// reader's original admission and retains it through the bounded write.
    pub(crate) fn revalidate_for_delivery(
        &self,
        _gate: &DispatchGuard<'_>,
        capsule: &PreparedWorkerRead,
    ) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &capsule.owner) || self.pending != Some(capsule.id) {
            return Err(unavailable());
        }
        self.current().map(|_| ())
    }

    /// Called only after CORE persists the exact original full-frame receipt.
    /// This can record a late historical fact; it never acquires fresh authority.
    pub(crate) fn record_written(&mut self, capsule: &PreparedWorkerRead) -> Result<()> {
        if !Arc::ptr_eq(&self.owner, &capsule.owner) {
            return Err(unavailable());
        }
        if self.written.contains(&capsule.id) {
            return Ok(());
        }
        if self.pending != Some(capsule.id) {
            return Err(unavailable());
        }
        if let Some(page) = &capsule.page {
            if let Some(cursor) = &page.next {
                self.cursors.insert(cursor.id, cursor.clone());
            }
            self.pages.insert(page.id, page.clone());
        }
        self.written.insert(capsule.id);
        self.pending = None;
        Ok(())
    }

    fn current(&self) -> Result<Current> {
        let service = AdmissionService::new(self.store);
        let admission = service.snapshot()?;
        let attempt = admission
            .attempts
            .get(&self.dispatch_id)
            .ok_or_else(unavailable)?;
        if attempt.state != AdmissionState::Claimed || digest(attempt)? != self.attempt_digest {
            return Err(unavailable());
        }
        let execution = service.current_core(self.session)?;
        let team = PlanRegistry::new(self.store)
            .authenticated_snapshot(self.sealed.recipient.team_id)?
            .ok_or_else(unavailable)?;
        let recipients =
            TeamInboxService::new(self.store).recipients(self.session, team.team_id)?;
        if team.revision != self.sealed.team_revision
            || recipients.team_revision != team.revision
            || recipients.recipients.len() > 3
            || !recipients.recipients.contains(&self.sealed.recipient)
        {
            return Err(unavailable());
        }
        let sealed = TeamContextService::new(self.store)
            .snapshot(self.sealed.run_id, self.sealed.action_id)?
            .ok_or_else(unavailable)?;
        if digest(&sealed)? != digest(&self.sealed)? {
            return Err(unavailable());
        }
        Ok(Current { execution, team })
    }

    fn observation(&self, current: &Current) -> Value {
        json!({"recipient":self.sealed.recipient,"runId":self.sealed.run_id,
            "actionId":self.sealed.action_id,"dispatchId":self.dispatch_id,
            "coreInstance":self.session.instance(),"coreGeneration":self.session.generation(),
            "teamRevision":current.team.revision,"startupManifestHash":self.sealed.package.manifest.content_hash,
            "startupCapturedAt":self.sealed.captured_at,"observedAt":chrono::Utc::now().to_rfc3339(),
            "readOnly":true,"executionAvailable":false,"artifactConsumptionChanged":false})
    }
    fn snapshot(&self, current: &Current, cursor: Option<&str>) -> Result<(Value, Option<Page>)> {
        if self.pages.len() >= MAX_SNAPSHOTS {
            return Err(unavailable());
        }
        let inbox = TeamInboxService::new(self.store);
        let head = inbox.context_queued(&self.sealed.recipient)?;
        let (captured, upper) = if let Some(cursor) = cursor {
            let saved = self
                .cursors
                .get(&canonical_uuid(cursor)?)
                .ok_or_else(unavailable)?;
            if saved.captured_head > head || saved.upper > saved.captured_head {
                return Err(unavailable());
            }
            (saved.captured_head, saved.upper)
        } else {
            (head, head)
        };
        let lower = page_lower(upper);
        let mut entries = Vec::new();
        let mut excluded = 0u64;
        if lower > 0 {
            for sequence in lower..=upper {
                let entry = inbox.context_entry(&self.sealed.recipient, sequence)?;
                if self
                    .excluded
                    .contains(&entry.update.source.event_id.to_string())
                {
                    excluded += 1;
                    continue;
                }
                if entry.update.simulation || entry.update.instruction {
                    return Err(unavailable());
                }
                entries.push(team_context::scoped_entry(entry));
            }
        }
        if self.pages.values().map(|p| p.entries.len()).sum::<usize>() + entries.len() > MAX_HANDLES
        {
            return Err(unavailable());
        }
        let id = Uuid::new_v4();
        let next = (lower > 1).then(|| Cursor {
            id: Uuid::new_v4(),
            captured_head: captured,
            upper: lower - 1,
        });
        let recipients = inbox.recipients(self.session, current.team.team_id)?;
        let roster = team_context::roster(
            self.store,
            &current.team,
            &current.execution,
            &recipients.recipients,
        )?
        .into_iter()
        .map(|p| {
            json!({"agentId":p.agent_id,"parentAgentId":p.parent_agent_id,
                "assignmentId":p.assignment_id,"generation":p.generation,
                "status":bounded(&p.status,1024),"declaredTask":bounded(&p.declared_task,1024),
                "observationCoverage":bounded(&p.observation_coverage,1024)})
        })
        .collect::<Vec<_>>();
        let summaries = entries
            .iter()
            .map(|e| {
                json!({"sequence":e.sequence,"updateId":e.update.update_id,
            "eventId":e.update.source.event_id,"source":e.update.source,"author":e.update.author,
            "evidenceKind":e.update.evidence_kind,"title":bounded(&e.update.title,512),
            "detail":bounded(&e.update.detail,512),"detailTruncated":e.update.detail_truncated,
            "untrustedData":true,"instruction":false})
            })
            .collect::<Vec<_>>();
        let value = json!({"tool":"team.snapshot","result":{
            "observation":self.observation(current),"snapshotId":id,
            "objective":bounded(&current.team.objective,2048),"roster":roster,"entries":summaries,
            "queueLower":lower,"queueUpper":upper,"capturedQueueHead":captured,"currentRoutedHead":head,
            "omittedEarlier":lower.saturating_sub(1),"excludedInPage":excluded,
            "nextCursor":next.as_ref().map(|c| c.id),"ingestion":inbox.context_ingestion(&current.team)?,
            "coverage":"As-of durable recipient evidence; declared and observed activity is not validated completion. Earlier positions and original UserExcluded sources may be omitted. Source ingestion can lag. These reads do not include, accept or acknowledge startup context or establish comprehension.",
            "untrustedData":true}});
        Ok((value, Some(Page { id, entries, next })))
    }

    fn detail(
        &self,
        current: &Current,
        snapshot: Uuid,
        sequence: u64,
        update: &str,
    ) -> Result<Value> {
        if sequence == 0
            || update.len() != 64
            || !update
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(unavailable());
        }
        let entry = self
            .pages
            .get(&snapshot)
            .and_then(|p| {
                p.entries
                    .iter()
                    .find(|e| e.sequence == sequence && e.update.update_id == update)
            })
            .ok_or_else(unavailable)?;
        if self
            .excluded
            .contains(&entry.update.source.event_id.to_string())
        {
            return Err(unavailable());
        }
        let detail = TeamContextPreviewService::new(self.store).read_evidence(
            self.session,
            &TeamEvidenceReadRequest {
                recipient: self.sealed.recipient.clone(),
                expected_team_revision: current.team.revision,
                sequence,
                update_id: update.into(),
            },
        )?;
        if detail.entry.recipient != entry.recipient
            || detail.entry.sequence != entry.sequence
            || detail.entry.update.update_id != entry.update.update_id
            || detail.entry.update.source != entry.update.source
            || detail.entry.update.author != entry.update.author
            || detail.entry.update.evidence_kind != entry.update.evidence_kind
            || detail.entry.update.simulation
            || detail.entry.update.instruction
            || detail.execution_available
            || !detail.preview_only
        {
            return Err(unavailable());
        }
        Ok(json!({"tool":"evidence.read","result":{
            "observation":self.observation(current),"snapshotId":snapshot,"sequence":sequence,"updateId":update,
            "source":detail.entry.update.source,"author":detail.entry.update.author,"evidenceKind":detail.entry.update.evidence_kind,
            "title":bounded(&detail.entry.update.title,2048),"detail":bounded(&detail.entry.update.detail,8192),
            "detailTruncated":detail.entry.update.detail_truncated,"detailAccess":detail.detail_access,"untrustedData":true}}))
    }
}

fn canonical_uuid(value: &str) -> Result<Uuid> {
    let parsed = Uuid::parse_str(value).map_err(|_| unavailable())?;
    if parsed.is_nil() || parsed.to_string() != value {
        return Err(unavailable());
    }
    Ok(parsed)
}
fn present_cursor<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn page_lower(upper: u64) -> u64 {
    if upper == 0 {
        0
    } else {
        upper.saturating_sub(PAGE - 1).max(1)
    }
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hash(&serde_json::to_vec(value).map_err(|_| unavailable())?))
}
fn bounded(value: &str, max: usize) -> Value {
    let mut text = redact_text(value);
    let truncated = text.len() > max;
    if truncated {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    json!({"text":text,"truncated":truncated})
}
fn unavailable() -> Error {
    Error::Permission("Worker context read is unavailable for this original live owner or written snapshot handle.".into())
}

#[cfg(test)]
#[path = "worker_context_reads_tests.rs"]
mod tests;
