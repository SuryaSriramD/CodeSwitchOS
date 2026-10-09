//! The original native outcome may be retained across a failed Store reply.
//! This token cannot be reconstructed from IPC, journal rows or matching Git state.
use super::*;

/// Issued only by the original one-shot native work. Not Clone or Deserialize.
/// The terminal command identity, timestamp and observation bytes are frozen.
pub struct SourceControlCompletion {
    record: Record,
    prior_stage: Stage,
}
impl SourceControlCompletion {
    pub fn request_id(&self) -> Uuid {
        self.record.request.request_id
    }
}

impl CoordinatorService {
    /// Execute the original once and retain its classification independently of
    /// result persistence. A known Git outcome requires no subsequent Store read
    /// to construct this token, so a transient Store error cannot erase it.
    pub fn observe_source_control_completion(
        &self,
        session: &CoreSession,
        mut work: SourceControlWork,
    ) -> Result<SourceControlCompletion> {
        self.observe_source_control_completion_retained(session, &mut work)
    }

    /// Borrows the actual one-shot work so errors cannot discard native custody.
    /// A spent work item never executes again, even if its Store reply was lost.
    pub fn observe_source_control_completion_retained(
        &self,
        session: &CoreSession,
        work: &mut SourceControlWork,
    ) -> Result<SourceControlCompletion> {
        if work.attempted {
            return Err(invalid());
        }
        work.attempted = true;
        current(&self.store, session)?;
        let mut claimed = false;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            work.engine.execute_with_preflight(
                &work.repository,
                &work.record.request.state_token,
                &work.record.request.action,
                || {
                    let guard = self
                        .claim_source_control(session, work)
                        .map_err(|e| e.to_string())?;
                    claimed = true;
                    Ok(guard)
                },
            )
        }));
        let (prior_stage, phase, message, output) = match outcome {
            Ok(Ok(result)) => {
                if !claimed {
                    return Err(invalid());
                }
                (
                    Stage::Started,
                    if result.unknown {
                        ScmOperationPhase::Unknown
                    } else if result.succeeded {
                        ScmOperationPhase::Succeeded
                    } else {
                        ScmOperationPhase::Failed
                    },
                    result.message,
                    result.output,
                )
            }
            outcome => {
                // Preserve existing conservative classification for exceptions.
                // Missing durable state never becomes a no-launch observation.
                let saved =
                    load(&self.store, work.record.request.request_id)?.ok_or_else(invalid)?;
                exact_request(&saved, &work.record.request, &work.record.request_digest)?;
                if saved.stage == Stage::Finished {
                    return Err(invalid());
                }
                match outcome {
                    Ok(Err(error)) if saved.stage == Stage::Intent =>
                        (Stage::Intent, ScmOperationPhase::Failed, error.to_string(), String::new()),
                    _ => (saved.stage, ScmOperationPhase::Unknown,
                        "Git completion could not be proved. This repository remains reserved. Inspect its local and remote state; do not repeat commit, pull, or push. Reconciliation is required.".into(), String::new()),
                }
            }
        };
        let mut record = work.record.clone();
        record.revision = match prior_stage {
            Stage::Intent => 1,
            Stage::Started => 2,
            Stage::Finished => return Err(invalid()),
        };
        record.stage = Stage::Finished;
        record.view.phase = phase;
        record.view.message = safe(&message, 2048);
        record.view.output = safe(&output, 65536);
        record.view.finished_at = Some(now());
        advance(&mut record)?;
        Ok(SourceControlCompletion {
            record,
            prior_stage,
        })
    }

    /// A live original may retry only persistence, using identical terminal
    /// command bytes. An uncertain native outcome remains uncertain.
    pub fn persist_source_control_completion(
        &self,
        session: &CoreSession,
        completion: &SourceControlCompletion,
    ) -> Result<ScmOperation> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let state = current(&self.store, session)?;
        let terminal = &completion.record;
        if terminal.core_instance != session.instance()
            || terminal.core_generation != session.generation()
        {
            return Err(invalid());
        }
        let record = load(&self.store, completion.request_id())?.ok_or_else(invalid)?;
        original_matches(&record, terminal)?;
        let owner = state
            .scm_runs
            .get(&completion.request_id())
            .ok_or_else(invalid)?;
        if record.stage == Stage::Finished {
            return exact_completion(&record, owner, completion);
        }
        if record.stage != completion.prior_stage
            || record.revision + 1 != terminal.revision
            || record.view.phase != ScmOperationPhase::Running
            || record.view.reconciliation.is_some()
        {
            return Err(invalid());
        }
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, terminal.view.project_id)?;
        let update = scm::transition(
            &self.store,
            session,
            completion.request_id(),
            false,
            Some(terminal.view.phase == ScmOperationPhase::Unknown),
        )?;
        commit(
            &self.store,
            &gate,
            terminal,
            update,
            &[lifecycle.projection_guard],
        )?;
        // Retire a native token only after exact authenticated observation. A
        // lost commit acknowledgment leaves the same token available to inspect.
        let state = current(&self.store, session)?;
        let record = load(&self.store, completion.request_id())?.ok_or_else(invalid)?;
        exact_completion(
            &record,
            state
                .scm_runs
                .get(&completion.request_id())
                .ok_or_else(invalid)?,
            completion,
        )
    }

    /// Current-scope polling can persist the retained original observation, but
    /// cannot substitute a different request, repository, core or writer.
    pub fn reconcile_source_control_completion(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
        completion: &SourceControlCompletion,
    ) -> Result<ScmOperation> {
        catalog::project(self, session, &request.scope)?;
        if request.request_id != completion.request_id()
            || request.scope.expected_project_id != completion.record.view.project_id
            || request.scope.repository_id != completion.record.view.repository_id
        {
            return Err(invalid());
        }
        self.persist_source_control_completion(session, completion)
    }

    /// Native registry capacity is checked before issuing original work. Retain
    /// a normal failed receipt instead of leaving a renderer with an absent ID.
    pub fn reject_source_control_capacity(
        &self,
        session: &CoreSession,
        request: &ScmOperationRequest,
    ) -> Result<ScmOperation> {
        catalog::project(self, session, &request.scope)?;
        self.reject_source_control(session, request, Error::Permission(
            "Source control is retaining original native outcomes. Check their saved status before starting another operation.".into()
        )).map(|prepared| prepared.operation)
    }
}

fn original_matches(record: &Record, terminal: &Record) -> Result<()> {
    if record.request_digest != terminal.request_digest
        || request_digest(&record.request)? != terminal.request_digest
        || record.core_instance != terminal.core_instance
        || record.core_generation != terminal.core_generation
        || record.owner != terminal.owner
        || record.view.request_id != terminal.view.request_id
        || record.view.project_id != terminal.view.project_id
        || record.view.repository_id != terminal.view.repository_id
        || record.view.kind != terminal.view.kind
        || record.view.started_at != terminal.view.started_at
    {
        return Err(invalid());
    }
    Ok(())
}
fn exact_completion(
    record: &Record,
    owner: &scm::ScmExecutionRun,
    completion: &SourceControlCompletion,
) -> Result<ScmOperation> {
    let terminal = &completion.record;
    original_matches(record, terminal)?;
    if record.stage != Stage::Finished
        || serde_json::to_value(record).map_err(persist)?
            != serde_json::to_value(terminal).map_err(persist)?
    {
        return Err(invalid());
    }
    let original = terminal.owner.as_ref().ok_or_else(invalid)?;
    let unknown = terminal.view.phase == ScmOperationPhase::Unknown;
    if owner.id != original.id
        || owner.project_id != original.project_id
        || owner.request_digest != original.request_digest
        || owner.started != (completion.prior_stage == Stage::Started)
        || owner.finished == unknown
        || owner.unknown != unknown
        || owner.leases.len() != original.leases.len()
        || owner.leases.is_empty()
        || owner
            .leases
            .iter()
            .zip(&original.leases)
            .any(|(current, original)| {
                current.scope != original.scope
                    || current.generation != original.generation
                    || current.admitted_core_generation != original.admitted_core_generation
                    || current.state
                        != if unknown {
                            execution::LeaseState::ReconciliationRequired
                        } else {
                            execution::LeaseState::Released
                        }
            })
    {
        return Err(invalid());
    }
    Ok(record.view.clone())
}
