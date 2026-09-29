//! Non-model checks share the existing execution revision/writer exclusion.
//! All transitions are atomic companions of authenticated check journals.
use super::*;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckExecutionRun {
    pub id: Uuid,
    pub project_id: Uuid,
    pub workspace_id: Uuid,
    pub candidate_id: Uuid,
    pub immutable_digest: String,
    pub lease: DurableWriterLease,
    pub claim_count: u32,
    pub result_count: u32,
    pub unknown: bool,
}
impl ExecutionSnapshot {
    pub(crate) fn unreleased_writer_leases(&self) -> impl Iterator<Item = &DurableWriterLease> {
        self.runs
            .values()
            .map(|r| &r.lease)
            .chain(self.check_runs.values().map(|r| &r.lease))
            .chain(self.application_runs.values().map(|r| &r.lease))
            .chain(self.scm_runs.values().flat_map(|r| r.leases.iter()))
            .chain(self.direct_chat_runs.values().flat_map(|r| r.leases.iter()))
            .filter(|lease| lease.state != LeaseState::Released)
    }
}
// Keep each authenticated reservation identity explicit at this private boundary.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reserve(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    project: Uuid,
    workspace: Uuid,
    candidate: Uuid,
    immutable_digest: String,
    scope: PhysicalScope,
) -> Result<(CheckExecutionRun, ProjectionUpdate, NewEvent)> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    if [id, project, workspace, candidate].iter().any(Uuid::is_nil)
        || next.scm_runs.contains_key(&id)
        || next.direct_chat_runs.contains_key(&id)
        || next.runs.contains_key(&id)
        || next.supervisor_runs.contains_key(&id)
        || next.check_runs.contains_key(&id)
        || next.application_runs.contains_key(&id)
        || next.check_runs.len() >= 64
        || next
            .check_runs
            .values()
            .any(|r| r.lease.state != LeaseState::Released)
        || !hex_digest(&immutable_digest)
    {
        return Err(invalid());
    }
    scope.verify()?;
    scm::check_git_alias(&next, &scope)?;
    for held in next.unreleased_writer_leases() {
        held.scope.verify()?;
        if scope.overlaps(&held.scope) {
            return Err(invalid());
        }
    }
    next.last_writer_generation = next
        .last_writer_generation
        .checked_add(1)
        .ok_or_else(invalid)?;
    let run = CheckExecutionRun {
        id,
        project_id: project,
        workspace_id: workspace,
        candidate_id: candidate,
        immutable_digest,
        lease: DurableWriterLease {
            generation: next.last_writer_generation,
            admitted_core_generation: session.generation(),
            scope,
            state: LeaseState::Held,
        },
        claim_count: 0,
        result_count: 0,
        unknown: false,
    };
    next.check_runs.insert(id, run.clone());
    let (update, event) = companion(next, session, id)?;
    Ok((run, update, event))
}
pub(crate) fn advance(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    prior_claims: u32,
    prior_results: u32,
    claim: bool,
) -> Result<(CheckExecutionRun, ProjectionUpdate, NewEvent)> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    if claim {
        ensure_dispatch_unused(&next, ids(id, prior_claims as usize).1)?;
    }
    let run = next.check_runs.get_mut(&id).ok_or_else(invalid)?;
    if run.lease.state != LeaseState::Held
        || run.lease.admitted_core_generation != session.generation()
        || run.unknown
        || run.claim_count != prior_claims
        || run.result_count != prior_results
    {
        return Err(invalid());
    }
    if claim {
        if run.claim_count != run.result_count || run.claim_count >= 32 {
            return Err(invalid());
        }
        run.claim_count += 1;
    } else {
        if run.claim_count != run.result_count + 1 {
            return Err(invalid());
        }
        run.result_count += 1;
        // The current helper supplies no independent descendant quiescence.
        run.unknown = true;
        run.lease.state = LeaseState::ReconciliationRequired;
    }
    let run = run.clone();
    let (update, event) = companion(next, session, id)?;
    Ok((run, update, event))
}
fn companion(
    mut next: ExecutionSnapshot,
    session: &CoreSession,
    id: Uuid,
) -> Result<(ProjectionUpdate, NewEvent)> {
    let expected = next.revision;
    next.revision = expected.checked_add(1).ok_or_else(invalid)?;
    let fact = serde_json::json!({"checkRunId":id,"coreGeneration":session.generation(),"run":next.check_runs[&id]});
    let value = serde_json::to_value(StoredExecution {
        snapshot: next,
        digest: digest(&fact)?,
    })
    .map_err(persistence)?;
    Ok((
        ProjectionUpdate {
            key: KEY.into(),
            expected_revision: expected,
            value,
        },
        NewEvent::new(EVENTS, "checkExecutionAuthorityChanged", fact),
    ))
}
fn invalid() -> Error {
    Error::Permission("Local check reservation is unavailable or requires reconciliation".into())
}

pub(crate) fn ids(batch: Uuid, index: usize) -> (Uuid, Uuid, Uuid) {
    fn id(batch: Uuid, index: usize, kind: u8) -> Uuid {
        let mut h = Sha256::new();
        h.update(b"integration-check-v1");
        h.update(batch.as_bytes());
        h.update((index as u64).to_be_bytes());
        h.update([kind]);
        let hash = h.finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&hash[..16]);
        Uuid::from_bytes(bytes)
    }
    (
        id(batch, index, 0),
        id(batch, index, 1),
        id(batch, index, 2),
    )
}
pub(super) fn dispatch_used(state: &ExecutionSnapshot, dispatch: Uuid) -> bool {
    state
        .check_runs
        .values()
        .any(|r| (0..r.claim_count).any(|i| ids(r.id, i as usize).1 == dispatch))
}

/// One immutable reservation event per batch makes removal/rollback of the
/// shared execution projection unable to erase an unreleased check writer.
pub(crate) fn reservation_event(run: &CheckExecutionRun) -> Result<NewEvent> {
    Ok(NewEvent::new(
        "application:check-reservations",
        "localCheckReserved",
        serde_json::to_value(run).map_err(persistence)?,
    ))
}
pub(crate) fn authenticate_reservations(store: &Store, state: &ExecutionSnapshot) -> Result<()> {
    let events = store
        .replay("application:check-reservations", 0, 65)
        .map_err(persistence)?;
    if events.len() > 64 || state.check_runs.len() != events.len() {
        return Err(invalid());
    }
    let mut ids = std::collections::BTreeSet::new();
    for event in events {
        let original: CheckExecutionRun =
            serde_json::from_value(event.payload.clone()).map_err(persistence)?;
        let id = original.id;
        if !ids.insert(id)
            || id.is_nil()
            || event.kind != "localCheckReserved"
            || original.claim_count != 0
            || original.result_count != 0
            || original.unknown
            || original.lease.state != LeaseState::Held
        {
            return Err(invalid());
        }
        let evidence = store
            .load_command_evidence(
                &format!("integration.check.batch.v1.{id}"),
                &format!("integration-check:{id}:001"),
            )
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        if evidence.events.len() != 3
            || evidence.events[2] != event
            || evidence.events[1].payload != event.payload
        {
            return Err(invalid());
        }
        let run = state.check_runs.get(&id).ok_or_else(invalid)?;
        if run.id != id
            || run.project_id != original.project_id
            || run.workspace_id != original.workspace_id
            || run.candidate_id != original.candidate_id
            || run.immutable_digest != original.immutable_digest
            || run.lease.scope != original.lease.scope
            || run.lease.generation != original.lease.generation
            || run.lease.admitted_core_generation != original.lease.admitted_core_generation
            || run.lease.state == LeaseState::Released
            || run.claim_count > 32
            || run.result_count > run.claim_count
            || run.claim_count - run.result_count > 1
        {
            return Err(invalid());
        }
    }
    Ok(())
}
