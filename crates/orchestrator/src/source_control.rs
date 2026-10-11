//! Scoped human Git operations. Durable intent precedes launch; receipts never replay Git.
mod catalog;
mod content_reads;
pub use content_reads::{
    ProcessFreeScmRead, ScmDiffRead, ScmHistory, ScmHistoryRead, ScmHistoryRequest,
    ScmRepositoryRead, ScmRepositoryRequest, ScmRepositoryValue, ScmScoped, ScmStatusRead,
    ScmWorkingCopies, ScmWorkingCopiesRead, ScmWorkingCopiesRequest, ScmWorktreeRecords,
};
mod completion;
mod receipt_publication;
mod reconciliation;
pub(crate) mod reservations;
#[cfg(test)]
mod tests;
mod types;
use crate::{
    execution::{self, scm, CoreSession, ExecutionAuthority, PhysicalScope},
    service::{CoordinatorService, PROJECTION_KEY},
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent,
    ProjectionGuard, Store,
};
use codeswitch_workspace::source_control::{GitEngine, GitRepository};
pub use completion::SourceControlCompletion;
pub use reservations::{ScmReservationObservation, ScmReservationState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub use types::*;
use uuid::Uuid;

const PREFIX: &str = "source.control.operation.v1.";
// Authenticated Store readers accept at most 1 MiB of projection JSON. Reserve
// room for the bounded native output, terminal message and later findings.
const MAX_INTENT_BYTES: usize = 512 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Stage {
    Intent,
    Started,
    Finished,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    revision: u64,
    command_id: String,
    request_digest: String,
    request: ScmOperationRequest,
    core_instance: Uuid,
    core_generation: u64,
    stage: Stage,
    owner: Option<scm::ScmExecutionRun>,
    view: ScmOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preimage: Option<codeswitch_workspace::source_control::ScmPreimage>,
}
/// Owned work is issued once after durable reservation. No Clone/Deserialize.
pub struct SourceControlWork {
    attempted: bool,
    engine: GitEngine,
    repository: GitRepository,
    record: Record,
}
pub struct SourceControlPrepared {
    pub operation: ScmOperation,
    pub work: Option<SourceControlWork>,
}

impl CoordinatorService {
    /// Read-only catalogue discovery does not need a working-tree state token.
    /// Ownership is informational here and is checked again during any write.
    pub fn source_control_working_copies(
        &self,
        session: &CoreSession,
        request: &ScmScope,
    ) -> Result<Vec<codeswitch_workspace::source_control::ScmWorkingCopy>> {
        catalog::project(self, session, request)?;
        let engine = GitEngine::discover().map_err(git_error)?;
        self.working_copies_content(session, request, &engine)
    }
    fn working_copies_content(
        &self,
        session: &CoreSession,
        request: &ScmScope,
        engine: &impl catalog::Reader,
    ) -> Result<Vec<codeswitch_workspace::source_control::ScmWorkingCopy>> {
        let project = catalog::project(self, session, request)?;
        let (_, mut copies) = catalog::resolve(self, session, engine, &project, request)?;
        let execution = current(&self.store, session)?;
        for copy in &mut copies {
            if copy.blocked_reason.is_some() {
                continue;
            }
            copy.blocked_reason = match engine.open(std::path::Path::new(&copy.path)) {
                Ok(repo) => match catalog::scopes(engine, &repo) {
                    Ok(scopes) => catalog::blocked(&self.store, &execution, &scopes),
                    Err(_) => Some("A related working copy cannot be verified.".into()),
                },
                Err(_) => Some("This working copy is not mounted or cannot be verified. Recover its existing owner first.".into()),
            };
            copy.writable = copy.blocked_reason.is_none();
        }
        catalog::project(self, session, request)?;
        Ok(copies)
    }

    pub fn source_control_status(
        &self,
        session: &CoreSession,
        request: &ScmScope,
    ) -> Result<ScmStatus> {
        self.observe_source_control_status(session, request)?
            .deliver(self, session)
    }
    fn source_control_status_content(
        &self,
        session: &CoreSession,
        request: &ScmScope,
    ) -> Result<ScmStatus> {
        let project = catalog::project(self, session, request)?;
        let engine = codeswitch_workspace::source_control::NativeGitRead;
        let (repository, mut copies) = catalog::resolve(self, session, &engine, &project, request)?;
        let mut git = engine.status(&repository).map_err(git_error)?;
        let mut pending_operation = None;
        let execution = current(&self.store, session)?;
        for owner in execution
            .scm_runs
            .values()
            .filter(|owner| !owner.finished && owner.project_id == request.expected_project_id)
        {
            let record = load(&self.store, owner.id)?.ok_or_else(invalid)?;
            if record.view.repository_id == repository.id() {
                // Restart recovery is completed before the content Access is
                // captured. This pass must never change its own revision.
                if owner.unknown && record.stage != Stage::Finished {
                    return Err(Error::Permission(
                        "Git recovery changed; refresh this read.".into(),
                    ));
                }
                let view = record.view;
                if matches!(
                    view.phase,
                    ScmOperationPhase::Running | ScmOperationPhase::Unknown
                ) {
                    pending_operation = Some(ScmPendingOperation {
                        request: record.request,
                        operation: view,
                    });
                }
            }
        }
        let execution = current(&self.store, session)?;
        let reason = copies.iter().find(|copy|copy.id==repository.id()).and_then(|copy|copy.blocked_reason.clone()).or_else(|| match catalog::scopes(&engine, &repository) {
            Ok(scopes) => catalog::blocked(&self.store, &execution, &scopes),
            Err(_) => Some("A related Git working copy cannot be verified. Inspect or repair its existing registration before writing.".into()),
        });
        for copy in &mut copies {
            if copy.blocked_reason.is_some() {
                continue;
            }
            if let Ok(repo) = engine.open(std::path::Path::new(&copy.path)) {
                copy.blocked_reason = match catalog::scopes(&engine, &repo) {
                    Ok(scopes) => catalog::blocked(&self.store, &execution, &scopes),
                    Err(_) => Some("A related working copy cannot be verified.".into()),
                };
                copy.writable = copy.blocked_reason.is_none();
            } else {
                copy.writable = false;
                copy.blocked_reason = Some("This working copy is not mounted or cannot be verified. Recover its existing owner first.".into());
            }
        }
        git.working_copies = copies;
        catalog::project(self, session, request)?;
        Ok(ScmStatus {
            pending_operation,
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            repository_id: repository.id().to_owned(),
            git,
            writable: reason.is_none(),
            write_blocked_reason: reason,
            observed_at: now(),
        })
    }
    pub fn source_control_diff(
        &self,
        session: &CoreSession,
        request: &ScmDiffRequest,
    ) -> Result<ScmDiff> {
        self.observe_source_control_diff(session, request)?
            .deliver(self, session)
    }
    fn source_control_diff_content(
        &self,
        session: &CoreSession,
        request: &ScmDiffRequest,
    ) -> Result<ScmDiff> {
        let project = catalog::project(self, session, &request.scope)?;
        let engine = codeswitch_workspace::source_control::NativeGitRead;
        let (repo, _) = catalog::resolve(self, session, &engine, &project, &request.scope)?;
        let git = engine
            .diff(&repo, &request.state_token, &request.path, request.layer)
            .map_err(git_error)?;
        catalog::project(self, session, &request.scope)?;
        Ok(ScmDiff {
            project_id: request.scope.expected_project_id,
            project_revision: request.scope.expected_project_revision,
            repository_id: repo.id().to_owned(),
            git,
        })
    }
    pub fn source_control_existing_request(
        &self,
        session: &CoreSession,
        request: &ScmOperationRequest,
    ) -> Result<Option<ScmOperation>> {
        catalog::project(self, session, &request.scope)?;
        let Some(record) = load(&self.store, request.request_id)? else {
            return Ok(None);
        };
        exact_request(&record, request, &request_digest(request)?)?;
        Ok(Some(record.view))
    }
    pub fn prepare_source_control_operation(
        &self,
        session: &CoreSession,
        request: &ScmOperationRequest,
    ) -> Result<SourceControlPrepared> {
        match self.prepare_source_control_inner(session, request) {
            Ok(prepared) => Ok(prepared),
            Err(Error::Persistence(message)) => Err(Error::Persistence(message)),
            Err(error) => self.reject_source_control(session, request, error),
        }
    }
    fn reject_source_control(
        &self,
        session: &CoreSession,
        request: &ScmOperationRequest,
        error: Error,
    ) -> Result<SourceControlPrepared> {
        let digest = request_digest(request)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let execution = current(&self.store, session)?;
        let state = self.snapshot()?;
        if state.project.as_ref().map(|p| p.id.as_str())
            != Some(request.scope.expected_project_id.to_string().as_str())
        {
            return Err(error);
        }
        if let Some(record) = load(&self.store, request.request_id)? {
            exact_request(&record, request, &digest)?;
            return Ok(SourceControlPrepared {
                operation: record.view,
                work: None,
            });
        }
        let view = ScmOperation {
            request_id: request.request_id,
            project_id: request.scope.expected_project_id,
            repository_id: request.scope.repository_id.clone(),
            kind: action_kind(request)?,
            phase: ScmOperationPhase::Failed,
            message: safe(&error.to_string(), 2048),
            output: String::new(),
            started_at: now(),
            finished_at: Some(now()),
            reconciliation: None,
        };
        let record = Record {
            revision: 1,
            command_id: command(request.request_id, 1),
            request_digest: digest,
            request: request.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            stage: Stage::Finished,
            owner: None,
            view: view.clone(),
            preimage: None,
        };
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(request.request_id),
                0,
                &record.command_id,
                &serde_json::to_value(&record).map_err(persist)?,
                &[NewEvent::new(
                    view.project_id.to_string(),
                    "sourceControlRejected",
                    serde_json::to_value(&view).map_err(persist)?,
                )],
                &[],
                &[
                    ProjectionGuard {
                        key: PROJECTION_KEY.into(),
                        expected_revision: state.revision,
                    },
                    ProjectionGuard {
                        key: execution::KEY.into(),
                        expected_revision: execution.revision,
                    },
                ],
                &CommitInventory::project(&record.view.project_id.to_string(), 1),
            )
            .map_err(persist)?;
        Ok(SourceControlPrepared {
            operation: view,
            work: None,
        })
    }
    /// Metadata+reservation commits before the owner is spawned. Duplicate => no work.
    fn prepare_source_control_inner(
        &self,
        session: &CoreSession,
        request: &ScmOperationRequest,
    ) -> Result<SourceControlPrepared> {
        if request.scope.repository_id == "original" {
            return Err(Error::InvalidInput(
                "Refresh Git status and use its resolved repository ID before making changes."
                    .into(),
            ));
        }
        let project = catalog::project(self, session, &request.scope)?;
        let digest = request_digest(request)?;
        if let Some(record) = load(&self.store, request.request_id)? {
            exact_request(&record, request, &digest)?;
            return Ok(SourceControlPrepared {
                operation: self
                    .source_control_operation(
                        session,
                        &ScmOperationLookup {
                            scope: request.scope.clone(),
                            request_id: request.request_id,
                        },
                    )?
                    .ok_or_else(invalid)?,
                work: None,
            });
        }
        let engine = GitEngine::discover().map_err(git_error)?;
        let (repository, copies) =
            catalog::resolve(self, session, &engine, &project, &request.scope)?;
        if copies
            .iter()
            .any(|copy| copy.id == repository.id() && copy.blocked_reason.is_some())
        {
            return Err(Error::Permission(
                "The selected Git working copy is locked or unavailable.".into(),
            ));
        }
        let status = engine
            .status_for_token(&repository, &request.state_token)
            .map_err(git_error)?;
        let preimage = codeswitch_workspace::source_control::capture_scm_preimage(
            &repository,
            &status,
            &request.action,
        );
        let scopes = catalog::scopes(&engine, &repository)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        catalog::project(self, session, &request.scope)?;
        if let Some(record) = load(&self.store, request.request_id)? {
            exact_request(&record, request, &digest)?;
            return Ok(SourceControlPrepared {
                operation: record.view,
                work: None,
            });
        }
        repository.verify().map_err(git_error)?;
        let (owner, update, mut guards) = scm::reserve(
            &self.store,
            session,
            request.request_id,
            request.scope.expected_project_id,
            digest.clone(),
            scopes,
        )?;
        guards.push(project_guard(&request.scope));
        let kind = serde_json::to_value(&request.action)
            .map_err(persist)?
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(invalid)?
            .to_owned();
        let view = ScmOperation {
            request_id: request.request_id,
            project_id: request.scope.expected_project_id,
            repository_id: repository.id().to_owned(),
            kind,
            phase: ScmOperationPhase::Running,
            message: "Git operation is reserved and waiting for its owner.".into(),
            output: String::new(),
            started_at: now(),
            finished_at: None,
            reconciliation: None,
        };
        let record = Record {
            revision: 1,
            command_id: command(request.request_id, 1),
            request_digest: digest,
            request: request.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            stage: Stage::Intent,
            owner: Some(owner),
            view: view.clone(),
            preimage: Some(preimage),
        };
        if serde_json::to_vec(&record).map_err(persist)?.len() > MAX_INTENT_BYTES {
            return Err(Error::InvalidInput(
                "Git recovery metadata exceeds the supported bound. Reduce the selected paths before starting a new request.".into(),
            ));
        }
        commit(&self.store, &gate, &record, update, &guards)?;
        drop(gate);
        Ok(SourceControlPrepared {
            operation: view,
            work: Some(SourceControlWork {
                attempted: false,
                engine,
                repository,
                record,
            }),
        })
    }
    /// Runs only the freshly issued owner. Calling prepare/get again cannot enter this path.
    pub fn run_source_control_operation(
        &self,
        session: &CoreSession,
        work: SourceControlWork,
    ) -> Result<ScmOperation> {
        let completion = self.observe_source_control_completion(session, work)?;
        self.persist_source_control_completion(session, &completion)
    }
    fn claim_source_control<'a>(
        &'a self,
        session: &CoreSession,
        work: &SourceControlWork,
    ) -> Result<DispatchGuard<'a>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        catalog::project(self, session, &work.record.request.scope)?;
        let mut record = load(&self.store, work.record.request.request_id)?.ok_or_else(invalid)?;
        if record.stage != Stage::Intent
            || record.request_digest != work.record.request_digest
            || record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Err(invalid());
        }
        work.repository.verify().map_err(git_error)?;
        let update = scm::transition(&self.store, session, record.view.request_id, true, None)?;
        record.stage = Stage::Started;
        record.view.message = "Git operation is running.".into();
        advance(&mut record)?;
        commit(
            &self.store,
            &gate,
            &record,
            update,
            &[project_guard(&record.request.scope)],
        )?;
        Ok(gate)
    }
    fn finish_source_control(
        &self,
        session: &CoreSession,
        id: Uuid,
        phase: ScmOperationPhase,
        message: &str,
        output: &str,
    ) -> Result<ScmOperation> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let mut record = load(&self.store, id)?.ok_or_else(invalid)?;
        if record.stage == Stage::Finished {
            return Ok(record.view);
        }
        let update = scm::transition(
            &self.store,
            session,
            id,
            false,
            Some(phase == ScmOperationPhase::Unknown),
        )?;
        record.stage = Stage::Finished;
        record.view.phase = phase;
        record.view.message = safe(message, 2048);
        record.view.output = safe(output, 65536);
        record.view.finished_at = Some(now());
        advance(&mut record)?;
        // Completion may arrive after project navigation. Persist original scoped history only.
        commit(&self.store, &gate, &record, update, &[])?;
        Ok(record.view)
    }
    /// Trusted native owner registry calls this only after its exact worker ended.
    /// Absence of that owner proves no future launch for Intent, never absent effects for Started.
    pub fn source_control_owner_ended(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
    ) -> Result<()> {
        catalog::project(self, session, &request.scope)?;
        let Some(record) = load(&self.store, request.request_id)? else {
            return Ok(());
        };
        if record.view.project_id != request.scope.expected_project_id
            || record.view.repository_id != request.scope.repository_id
        {
            return Err(invalid());
        }
        if record.stage == Stage::Finished {
            return Ok(());
        }
        if record.core_instance != session.instance()
            || record.core_generation != session.generation()
        {
            return Ok(());
        }
        let unstarted = record.stage == Stage::Intent;
        self.finish_source_control(session, request.request_id,
            if unstarted { ScmOperationPhase::Failed } else { ScmOperationPhase::Unknown },
            if unstarted { "The Git owner ended before launch. No command was replayed. Refresh before a new request." }
            else { "The Git owner ended without durable completion. The repository remains reserved. Inspect local and remote state; do not repeat commit, pull, or push. Reconciliation is required." }, "")?;
        Ok(())
    }
    pub fn source_control_operation(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
    ) -> Result<Option<ScmOperation>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.source_control_operation_with_dispatch(&gate, session, request)
    }
    fn source_control_operation_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        request: &ScmOperationLookup,
    ) -> Result<Option<ScmOperation>> {
        self.store.validate_dispatch_guard(gate).map_err(persist)?;
        catalog::project(self, session, &request.scope)?;
        let Some(mut record) = load(&self.store, request.request_id)? else {
            return Ok(None);
        };
        if record.view.project_id != request.scope.expected_project_id
            || !(record.view.repository_id == request.scope.repository_id
                || (request.scope.repository_id == "original"
                    && record.request.scope.repository_id == "original"))
        {
            return Err(invalid());
        }
        let state = current(&self.store, session)?;
        let owner = state.scm_runs.get(&request.request_id);
        if record.stage != Stage::Finished && owner.is_some_and(|owner| owner.unknown) {
            record = load(&self.store, request.request_id)?.ok_or_else(invalid)?;
            if record.stage != Stage::Finished {
                let unstarted = record.stage == Stage::Intent;
                let update = scm::recover(&self.store, session, request.request_id, unstarted)?;
                record.stage = Stage::Finished;
                record.view.phase = if unstarted {
                    ScmOperationPhase::Failed
                } else {
                    ScmOperationPhase::Unknown
                };
                record.view.message = if unstarted { "The original owner ended before Git launch. No Git command was replayed. Refresh before making a new request." } else { "The original Git owner ended without a verified completion. This repository remains reserved. Inspect local and remote state; do not repeat commit, pull, or push. Reconciliation is required." }.into();
                record.view.finished_at = Some(now());
                advance(&mut record)?;
                commit(&self.store, gate, &record, update, &[])?;
            }
        }
        catalog::project(self, session, &request.scope)?;
        Ok(Some(record.view))
    }
}
fn current(store: &Store, session: &CoreSession) -> Result<execution::ExecutionSnapshot> {
    let value = ExecutionAuthority::new(store).snapshot()?;
    if value.core_instance != Some(session.instance())
        || value.core_generation != session.generation()
    {
        return Err(Error::Permission(
            "Core ownership changed. Refresh the application.".into(),
        ));
    }
    Ok(value)
}
fn commit(
    store: &Store,
    gate: &DispatchGuard<'_>,
    record: &Record,
    update: codeswitch_storage::ProjectionUpdate,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let mut inventory = CommitInventory::project(&record.view.project_id.to_string(), 1);
    // The execution aggregate is shared application state, never exclusively
    // owned or deletable by the original SCM project.
    inventory.companions.insert(
        update.key.clone(),
        InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        },
    );
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(record.view.request_id),
            record.revision - 1,
            &record.command_id,
            &serde_json::to_value(record).map_err(persist)?,
            &[NewEvent::new(
                record.view.project_id.to_string(),
                "sourceControlOperation",
                serde_json::to_value(&record.view).map_err(persist)?,
            )],
            &[update],
            guards,
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
fn load(store: &Store, id: Uuid) -> Result<Option<Record>> {
    let Some(proof) = store
        .authenticated_latest_projection(&key(id))
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let record: Record = serde_json::from_value(proof.projection).map_err(persist)?;
    if record.revision != proof.result.revision
        || proof.ownership != InventoryOwnership::project(record.view.project_id.to_string())
        || record.view.request_id != id
        || record.view.project_id != record.request.scope.expected_project_id
        || record.view.repository_id != record.request.scope.repository_id
        || proof.command_id != record.command_id
        || record.command_id != command(id, record.revision)
        || record.request.request_id != id
        || request_digest(&record.request)? != record.request_digest
    {
        return Err(invalid());
    }
    Ok(Some(record))
}
pub(crate) fn authenticated_owner(store: &Store, id: Uuid) -> Result<scm::ScmExecutionRun> {
    let original = store
        .authenticated_command_projection(&key(id), &command(id, 1))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let record: Record = serde_json::from_value(original.projection).map_err(persist)?;
    let owner = record.owner.ok_or_else(invalid)?;
    if original.result.revision != 1
        || original.ownership != InventoryOwnership::project(record.view.project_id.to_string())
        || record.revision != 1
        || record.command_id != command(id, 1)
        || record.stage != Stage::Intent
        || record.request.request_id != id
        || record.view.request_id != id
        || owner.id != id
        || owner.project_id != record.view.project_id
        || record.view.project_id != record.request.scope.expected_project_id
        || record.view.repository_id != record.request.scope.repository_id
        || record.request_digest != owner.request_digest
        || request_digest(&record.request)? != record.request_digest
    {
        return Err(invalid());
    }
    Ok(owner)
}
pub(crate) fn authenticate_completion(store: &Store, owner: &scm::ScmExecutionRun) -> Result<()> {
    let record = load(store, owner.id)?.ok_or_else(invalid)?;
    if owner.finished
        && (record.stage != Stage::Finished || record.view.phase == ScmOperationPhase::Unknown)
        || owner.started && record.stage == Stage::Intent
    {
        return Err(invalid());
    }
    Ok(())
}
fn exact_request(record: &Record, request: &ScmOperationRequest, digest: &str) -> Result<()> {
    if record.request_digest != digest || record.request.request_id != request.request_id {
        return Err(Error::InvalidInput(
            "This request ID already belongs to different Git input.".into(),
        ));
    }
    Ok(())
}
fn request_digest(request: &ScmOperationRequest) -> Result<String> {
    let bytes = serde_json::to_vec(request).map_err(persist)?;
    if request.request_id.is_nil() || bytes.len() > 128 * 1024 || request.state_token.len() > 128 {
        return Err(invalid());
    }
    codeswitch_storage::screen_bytes(&bytes).map_err(|_| {
        Error::InvalidInput(
            "Git request contains recognized credential material. Remove it before continuing."
                .into(),
        )
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn advance(record: &mut Record) -> Result<()> {
    record.revision = record.revision.checked_add(1).ok_or_else(invalid)?;
    record.command_id = command(record.view.request_id, record.revision);
    Ok(())
}
fn project_guard(scope: &ScmScope) -> ProjectionGuard {
    ProjectionGuard {
        key: PROJECTION_KEY.into(),
        expected_revision: scope.expected_project_revision,
    }
}
fn key(id: Uuid) -> String {
    format!("{PREFIX}{id}")
}
fn command(id: Uuid, revision: u64) -> String {
    format!("scm:{id}:{revision}")
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn safe(value: &str, limit: usize) -> String {
    codeswitch_storage::redact_text(value)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(limit)
        .collect()
}
fn invalid() -> Error {
    Error::Permission(
        "Source-control request or durable ownership is invalid. Refresh the project.".into(),
    )
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn git_error(e: impl std::fmt::Display) -> Error {
    Error::InvalidState(safe(&e.to_string(), 2048))
}

fn action_kind(request: &ScmOperationRequest) -> Result<String> {
    serde_json::to_value(&request.action)
        .map_err(persist)?
        .get("kind")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .ok_or_else(invalid)
}
