//! Live original Skills output owner. Journal observations never reconstruct it.
use super::*;
#[path = "skills_export_history.rs"]
mod history;
#[path = "skills_export_journal.rs"]
mod journal;
pub use history::{
    SkillSaveHistoryCursor, SkillSaveHistoryEntry, SkillSaveHistoryPage, SkillSaveHistoryRequest,
};
use journal::{Intent, Record, Stage};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillSaveRequest {
    pub save_request_id: Uuid,
    pub scope: SkillScope,
    pub reference: SkillVersionRef,
    pub expected_registry_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSaveStatus {
    pub request: SkillSaveRequest,
    pub stage: SkillSaveStage,
    pub content_hash: String,
    pub file_count: usize,
    pub raw_bytes: usize,
    pub content_bytes: u64,
    pub file_name: Option<String>,
    pub written_bytes: u64,
    pub receipt_revision: u64,
    pub effective_enabled: bool,
    pub execution_available: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillSaveStage {
    Prepared,
    WriteClaimed,
    Cancelled,
    Saved,
    RecoveryRequired,
}
/// A result from the fixed native writer, not a serialized receipt or capability.
pub struct SkillSaveFileResult {
    pub verified: bool,
    pub written_bytes: u64,
}
pub enum SkillSavePreparation {
    Original(Box<OriginalSkillSave>),
    Historical(Box<SkillSaveStatus>),
}
enum Phase {
    Unretained,
    Chooser,
    Spent,
}
pub struct OriginalSkillSave {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    request: SkillSaveRequest,
    prepared: Option<PreparedSkillExport>,
    intent: Intent,
    record: Option<Record>,
    phase: Phase,
}
fn validate_request(r: &SkillSaveRequest) -> Result<()> {
    bundle::validate_ref(&r.reference)?;
    if r.save_request_id.is_nil()
        || r.scope.expected_project_id.is_nil()
        || r.scope.expected_project_revision == 0
        || r.scope.expected_project_revision > MAX_REV
        || r.expected_registry_revision == 0
        || r.expected_registry_revision > MAX_REV
    {
        return Err(invalid());
    }
    Ok(())
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}
fn status(record: &Record) -> SkillSaveStatus {
    SkillSaveStatus {
        request: record.intent.request.clone(),
        stage: match record.stage {
            Stage::Prepared => SkillSaveStage::Prepared,
            Stage::WriteClaimed => SkillSaveStage::WriteClaimed,
            Stage::Cancelled => SkillSaveStage::Cancelled,
            Stage::Saved => SkillSaveStage::Saved,
            Stage::RecoveryRequired => SkillSaveStage::RecoveryRequired,
        },
        content_hash: record.intent.blob.hash.clone(),
        file_count: record.intent.file_count,
        raw_bytes: record.intent.raw_bytes,
        content_bytes: record.intent.blob.size,
        file_name: record.file_name.clone(),
        written_bytes: record.written_bytes,
        receipt_revision: record.revision,
        effective_enabled: false,
        execution_available: false,
    }
}
impl CoordinatorService {
    /// Exact metadata recovery remains available after deletion. It requires
    /// current native Core and catalog membership, never reads the source blob,
    /// invokes a chooser or adopts an unfinished original after restart.
    pub fn skill_save_status(
        &self,
        session: &CoreSession,
        request: &SkillSaveRequest,
    ) -> Result<Option<SkillSaveStatus>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        registered(self, session, request.scope.expected_project_id)?;
        Ok(journal::read(&self.store, &gate, request)?
            .as_ref()
            .map(status))
    }
    /// No durable preparation occurs here. The desktop must install this exact
    /// original in its bounded native registry before calling retain_intent.
    pub fn prepare_skill_save(
        self: &Arc<Self>,
        session: &Arc<CoreSession>,
        request: &SkillSaveRequest,
        blobs: &Arc<BlobStore>,
    ) -> Result<SkillSavePreparation> {
        validate_request(request)?;
        if let Some(saved) = self.skill_save_status(session, request)? {
            return Ok(SkillSavePreparation::Historical(Box::new(saved)));
        }
        let prepared = self.prepare_skill_export(
            session,
            &request.scope,
            request.expected_registry_revision,
            &request.reference,
            blobs,
        )?;
        let c = &prepared.captured;
        let intent = Intent {
            request: request.clone(),
            source: c.source.clone(),
            blob: c.record.blob.clone(),
            file_count: c.view.file_count,
            raw_bytes: c.view.raw_bytes,
            core_instance: session.instance(),
            core_generation: session.generation(),
            lifecycle_generation: c.lifecycle.generation,
            lifecycle_revision: c.lifecycle.projection_guard.expected_revision,
        };
        Ok(SkillSavePreparation::Original(Box::new(
            OriginalSkillSave {
                service: Arc::clone(self),
                session: Arc::clone(session),
                request: request.clone(),
                prepared: Some(prepared),
                intent,
                record: None,
                phase: Phase::Unretained,
            },
        )))
    }
}
impl OriginalSkillSave {
    pub fn request(&self) -> &SkillSaveRequest {
        &self.request
    }
    /// Canonical retained source bytes plus bounded metadata/headroom. Shared
    /// service/Store allocations are not duplicated by this owner's Arc handles.
    pub fn retained_bytes(&self) -> usize {
        let source = self.prepared.as_ref().map_or(0, |p| {
            p.view().content.len().saturating_add(
                serde_json::to_vec(&(&p.captured.record, &p.captured.source))
                    .map_or(usize::MAX, |v| v.len()),
            )
        });
        source
            .checked_add(
                serde_json::to_vec(&(&self.intent, &self.request)).map_or(usize::MAX, |v| v.len()),
            )
            // Covers the later bounded journal record and held path/FD metadata.
            .and_then(|n| n.checked_add(128 * 1024))
            .unwrap_or(usize::MAX)
    }
    /// Mark the single attempt spent before SQL. An unknown result cannot open
    /// the chooser, even if later exact inspection finds this same intent.
    pub fn retain_intent(&mut self) -> Result<SkillSaveStatus> {
        if !matches!(self.phase, Phase::Unretained) {
            return Err(invalid());
        }
        self.phase = Phase::Spent;
        let service = Arc::clone(&self.service);
        let gate = service.store.dispatch_guard().map_err(persist)?;
        if journal::read(&service.store, &gate, &self.request)?.is_some() {
            return Err(invalid());
        }
        let guards = self.current_guards()?;
        let record = Record {
            format: 1,
            revision: 1,
            intent: self.intent.clone(),
            stage: Stage::Prepared,
            previous_digest: None,
            file_name: None,
            written_bytes: 0,
            guards,
        };
        self.record = Some(record.clone());
        journal::commit(&service.store, &gate, &record)?;
        self.phase = Phase::Chooser;
        Ok(status(&record))
    }
    fn current_guards(&self) -> Result<Vec<ProjectionGuard>> {
        let p = self.prepared.as_ref().ok_or_else(invalid)?;
        recheck(
            &self.service,
            &self.session,
            &self.request.scope,
            &p.captured,
        )?;
        let (mut guards, lifecycle) =
            active_selected(&self.service, &self.session, &self.request.scope)?;
        same_lifecycle(&p.captured.lifecycle, &lifecycle)?;
        guards.push(ProjectionGuard {
            key: format!("skill-registry:{}", self.request.scope.expected_project_id),
            expected_revision: self.intent.source.revision,
        });
        guards.push(lifecycle.projection_guard);
        Ok(guards)
    }
    fn original(&self, gate: &DispatchGuard<'_>) -> Result<Record> {
        let prior = journal::read(&self.service.store, gate, &self.request)?.ok_or_else(invalid)?;
        if self.record.as_ref() != Some(&prior) || prior.stage != Stage::Prepared {
            return Err(invalid());
        }
        Ok(prior)
    }
    /// Cancellation is a zero-file-effect terminal result. If access has already
    /// changed, the original remains held instead of manufacturing a close ACK.
    pub fn cancel_before_create(&mut self) -> Result<SkillSaveStatus> {
        if !matches!(self.phase, Phase::Chooser) {
            return Err(invalid());
        }
        self.phase = Phase::Spent;
        let service = Arc::clone(&self.service);
        let gate = service.store.dispatch_guard().map_err(persist)?;
        let prior = self.original(&gate)?;
        let record = journal::next(&prior, Stage::Cancelled, None, 0, self.current_guards()?)?;
        self.record = Some(record.clone());
        journal::commit(&service.store, &gate, &record)?;
        self.prepared = None;
        Ok(status(&record))
    }
    /// The fixed native callback runs at most once and must retain any created
    /// descriptor on failure. It cannot call Coordinator/Store: dispatch remains
    /// held across original source validation, WriteClaimed, file I/O and result.
    pub fn write_once(
        &mut self,
        file_name: &str,
        writer: impl FnOnce(&SkillExport) -> SkillSaveFileResult,
    ) -> Result<SkillSaveStatus> {
        if !matches!(self.phase, Phase::Chooser) || !valid_name(file_name) {
            return Err(invalid());
        }
        self.phase = Phase::Spent;
        let service = Arc::clone(&self.service);
        let gate = service.store.dispatch_guard().map_err(persist)?;
        let prior = self.original(&gate)?;
        let guards = self.current_guards()?;
        let prepared = self.prepared.as_ref().ok_or_else(invalid)?;
        if body(&prepared.blobs, &prepared.captured.record)? != prepared.view().content.as_bytes() {
            return Err(invalid());
        }
        let claimed = journal::next(
            &prior,
            Stage::WriteClaimed,
            Some(file_name.into()),
            0,
            guards.clone(),
        )?;
        self.record = Some(claimed.clone());
        journal::commit(&service.store, &gate, &claimed)?;
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| writer(prepared.view())));
        let outcome = match result {
            Ok(result)
                if result.written_bytes <= self.intent.blob.size
                    && (!result.verified || result.written_bytes == self.intent.blob.size) =>
            {
                result
            }
            _ => SkillSaveFileResult {
                verified: false,
                written_bytes: 0,
            },
        };
        // The outcome is frozen before its first SQL attempt. A lost result ACK
        // has only exact read recovery; this method can never execute again.
        let record = journal::next(
            &claimed,
            if outcome.verified {
                Stage::Saved
            } else {
                Stage::RecoveryRequired
            },
            claimed.file_name.clone(),
            outcome.written_bytes,
            guards,
        )?;
        self.record = Some(record.clone());
        journal::commit(&service.store, &gate, &record)?;
        self.prepared = None;
        Ok(status(&record))
    }
}

#[cfg(test)]
#[path = "skills_export_save_tests.rs"]
mod tests;
