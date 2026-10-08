//! Private shared-writer bookkeeping for a future authenticated Apply journal.
//! None of these values grants filesystem authority or reconstructs an owner.
use super::*;
#[path = "execution_application_census.rs"]
pub(crate) mod census;
use codeswitch_storage::CommandEvidence;
use serde_json::Value;
const RESERVATIONS: &str = "application:application-reservations";
const FENCES: &str = "application:application-fences";
const MAX_RUNS: usize = 64;
const MAX_STEPS: u64 = 13_000_000;
const MAX_HEAD: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    key: String,
    command_id: String,
    revision: u64,
    projection_digest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ApplicationExecutionRun {
    pub(crate) id: Uuid,
    pub(crate) dispatch_id: Uuid,
    pub(crate) project_id: Uuid,
    pub(crate) candidate_id: Uuid,
    pub(crate) operation_id: Uuid,
    pub(crate) manifest_digest: String,
    pub(crate) immutable_digest: String,
    pub(crate) lease: DurableWriterLease,
    pub(crate) claim_count: u64,
    pub(crate) observation_count: u64,
    pending_claim: Option<String>,
    last_observation: Option<String>,
    /// Exact journal progression, independent from later Stop/restart fencing.
    journal_unknown: bool,
    pub(crate) unknown: bool,
    pub(crate) stop_requested: bool,
    source: Source,
}
/// Rust-only metadata for resource exclusion, never an Apply authorization.
#[allow(dead_code)] // The authenticated Apply producer is deliberately a later increment.
pub(crate) struct Reservation {
    pub(crate) id: Uuid,
    pub(crate) dispatch_id: Uuid,
    pub(crate) project_id: Uuid,
    pub(crate) candidate_id: Uuid,
    pub(crate) operation_id: Uuid,
    pub(crate) manifest_digest: String,
    pub(crate) immutable_digest: String,
    pub(crate) scope: PhysicalScope,
}
/// Exact compact primary journal bytes. A retained caller retries this same
/// value; neither receipt lookup nor these staged companions creates an owner.
#[allow(dead_code)]
pub(crate) struct Journal {
    source: Source,
    projection: Value,
}
#[allow(dead_code)]
impl Journal {
    pub(crate) fn step(run: Uuid, revision: u64, projection: Value) -> Result<Self> {
        if run.is_nil() || revision == 0 || revision > 2 * MAX_STEPS + 1 {
            return Err(invalid());
        }
        Self::new(
            journal_key(run),
            format!("application-journal:{run}:{revision:09}"),
            revision,
            projection,
        )
    }
    pub(crate) fn stop(command: Uuid, revision: u64, projection: Value) -> Result<Self> {
        if command.is_nil() || revision == 0 || revision > i64::MAX as u64 {
            return Err(invalid());
        }
        Self::new(
            "application.execution.stop.v1".into(),
            format!("application-stop:{command}"),
            revision,
            projection,
        )
    }
    fn new(key: String, command_id: String, revision: u64, projection: Value) -> Result<Self> {
        let projection_digest = bounded_digest(&projection, MAX_HEAD)?;
        let bytes = serde_json::to_vec(&projection).map_err(persistence)?;
        codeswitch_storage::screen_bytes(&bytes).map_err(persistence)?;
        Ok(Self {
            source: Source {
                key,
                command_id,
                revision,
                projection_digest,
            },
            projection,
        })
    }
}
/// Opaque transaction companion. Commit uses the actual held Store gate and
/// keeps the primary compact journal and writer update in one transaction.
/// The future journal must authenticate its source before constructing this value.
#[allow(dead_code)]
pub(crate) struct Companion {
    source: Source,
    updates: Vec<ProjectionUpdate>,
    events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
    fresh_scope: Option<PhysicalScope>,
    inventory: Option<codeswitch_storage::CommitInventory>,
    journal_events: std::collections::BTreeSet<usize>,
}
#[allow(dead_code)]
impl Companion {
    /// Stages additional authenticated journal companions before first commit.
    /// The immutable seal binds every update and guard, including extra data,
    /// so a changed retained request cannot be acknowledged as the old command.
    pub(crate) fn with_journal_data(
        mut self,
        updates: &[ProjectionUpdate],
        events: &[NewEvent],
        guards: &[ProjectionGuard],
    ) -> Result<Self> {
        if self.inventory.is_some() {
            return Err(invalid());
        }
        self.events.pop().ok_or_else(invalid)?;
        self.updates.extend_from_slice(updates);
        let first = self.events.len();
        self.journal_events.extend(first..first + events.len());
        self.events.extend_from_slice(events);
        self.guards.extend_from_slice(guards);
        self.seal()?;
        Ok(self)
    }
    fn seal(&mut self) -> Result<()> {
        // Preserve the exact original tuple/bytes for existing non-inventoried commands.
        let hash = if let Some(inventory) = &self.inventory {
            bounded_digest(
                &(
                    "inventoriedApplicationCompanionV1",
                    &self.source,
                    &self.updates,
                    &self.events,
                    &self.guards,
                    inventory,
                ),
                4 * 1024 * 1024,
            )?
        } else {
            bounded_digest(
                &(&self.source, &self.updates, &self.events, &self.guards),
                4 * 1024 * 1024,
            )?
        };
        self.events.push(NewEvent::new(
            EVENTS,
            "applicationWriterCompanionSealed",
            serde_json::json!({"digest":hash}),
        ));
        Ok(())
    }
    /// Explicit fresh attribution: shared resource records stay application-owned.
    /// The caller supplies an authenticated original-project attribution only
    /// for its primary, command, additional journal companions and journal events.
    pub(crate) fn inventory_for_journal(
        &self,
        journal: Option<&codeswitch_storage::InventoryAttribution>,
    ) -> codeswitch_storage::CommitInventory {
        use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryOwnership};
        let application = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let primary = journal.unwrap_or(&application).clone();
        CommitInventory {
            primary: primary.clone(),
            command: primary.clone(),
            companions: self
                .updates
                .iter()
                .map(|u| {
                    (
                        u.key.clone(),
                        if u.key == KEY {
                            application.clone()
                        } else {
                            primary.clone()
                        },
                    )
                })
                .collect(),
            events: (0..self.events.len())
                .map(|i| {
                    if self.journal_events.contains(&i) {
                        primary.clone()
                    } else {
                        application.clone()
                    }
                })
                .collect(),
        }
    }
    /// Finalize before first commit. No caller can alter inventory on an already
    /// retained companion and still acknowledge its original sealed command.
    pub(crate) fn with_inventory(
        mut self,
        inventory: codeswitch_storage::CommitInventory,
    ) -> Result<Self> {
        if self.inventory.is_some() {
            return Err(invalid());
        }
        self.events.pop().ok_or_else(invalid)?;
        self.inventory = Some(inventory);
        self.seal()?;
        Ok(self)
    }
    /// Authenticates the original staged primary and every immutable event.
    /// A saved acknowledgment never rechecks current Stop, core, scope or heads.
    pub(crate) fn acknowledged(
        &self,
        store: &Store,
        journal: &Journal,
    ) -> Result<Option<codeswitch_storage::CommitResult>> {
        if self.source != journal.source {
            return Err(invalid());
        }
        let Some(proof) = store
            .load_command_evidence(&self.source.key, &self.source.command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        if proof.projection != journal.projection
            || proof.result.revision != self.source.revision
            || bounded_digest(&proof.projection, MAX_HEAD)? != self.source.projection_digest
            || proof.events.len() != self.events.len()
            || proof.events.iter().zip(&self.events).any(|(a, b)| {
                a.project_id != b.project_id || a.kind != b.kind || a.payload != b.payload
            })
        {
            return Err(invalid());
        }
        let mut result = proof.result;
        result.duplicate = true;
        Ok(Some(result))
    }
    pub(crate) fn commit(
        &self,
        store: &Store,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        journal: &Journal,
    ) -> Result<codeswitch_storage::CommitResult> {
        if self.source != journal.source {
            return Err(invalid());
        }
        if let Some(receipt) = self.acknowledged(store, journal)? {
            return Ok(receipt);
        }
        let current = ExecutionAuthority::new(store).snapshot()?;
        if current.revision != self.updates[0].expected_revision {
            return Err(invalid());
        }
        if let Some(scope) = &self.fresh_scope {
            scope.verify()?;
        }
        let events = &self.events;
        let guards = &self.guards;
        if let Some(inventory) = &self.inventory {
            return store
                .commit_with_inventory_with_dispatch(
                    gate,
                    &journal.source.key,
                    journal.source.revision - 1,
                    &journal.source.command_id,
                    &journal.projection,
                    events,
                    &self.updates,
                    guards,
                    inventory,
                )
                .map_err(persistence);
        }
        store
            .commit_with_updates_with_dispatch(
                gate,
                &journal.source.key,
                journal.source.revision - 1,
                &journal.source.command_id,
                &journal.projection,
                events,
                &self.updates,
                guards,
            )
            .map_err(persistence)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fence {
    run_id: Uuid,
    immutable_digest: String,
    writer_generation: u64,
    source: Source,
}
#[allow(dead_code)]
pub(crate) fn reserve(
    store: &Store,
    session: &CoreSession,
    reservation: Reservation,
    journal: &Journal,
) -> Result<Companion> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    let r = reservation;
    if [
        r.id,
        r.dispatch_id,
        r.project_id,
        r.candidate_id,
        r.operation_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || !hex_digest(&r.manifest_digest)
        || !hex_digest(&r.immutable_digest)
        || next.application_runs.len() >= MAX_RUNS
        || next.scm_runs.contains_key(&r.id)
        || next.direct_chat_runs.contains_key(&r.id)
        || next.runs.contains_key(&r.id)
        || next.supervisor_runs.contains_key(&r.id)
        || next.check_runs.contains_key(&r.id)
        || next.application_runs.contains_key(&r.id)
        || journal.source.key != journal_key(r.id)
        || journal.source.revision != 1
    {
        return Err(invalid());
    }
    ensure_dispatch_unused(&next, r.dispatch_id)?;
    r.scope.verify()?;
    scm::check_git_alias(&next, &r.scope)?;
    for lease in next.unreleased_writer_leases() {
        lease.scope.verify()?;
        if r.scope.overlaps(&lease.scope) {
            return Err(invalid());
        }
    }
    let lifecycle = crate::workspace_lifecycle::writer_guard(store, &r.scope)?;
    next.last_writer_generation = next
        .last_writer_generation
        .checked_add(1)
        .ok_or_else(invalid)?;
    let run = ApplicationExecutionRun {
        id: r.id,
        dispatch_id: r.dispatch_id,
        project_id: r.project_id,
        candidate_id: r.candidate_id,
        operation_id: r.operation_id,
        manifest_digest: r.manifest_digest,
        immutable_digest: r.immutable_digest,
        lease: DurableWriterLease {
            generation: next.last_writer_generation,
            admitted_core_generation: session.generation(),
            scope: r.scope,
            state: LeaseState::Held,
        },
        claim_count: 0,
        observation_count: 0,
        pending_claim: None,
        last_observation: None,
        journal_unknown: false,
        unknown: false,
        stop_requested: false,
        source: journal.source.clone(),
    };
    let event = NewEvent::new(RESERVATIONS, "applicationWriterReserved", value(&run)?);
    next.application_runs.insert(run.id, run.clone());
    companion(
        next,
        session,
        journal,
        vec![progress_event(&run)?, event],
        vec![lifecycle],
        Some(run.lease.scope.clone()),
    )
}
/// Sequence is local to the one globally unique run dispatch identity.
#[allow(dead_code)]
pub(crate) fn claim(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    sequence: u64,
    claim_digest: &str,
    journal: &Journal,
) -> Result<Companion> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    let run = next.application_runs.get_mut(&id).ok_or_else(invalid)?;
    require_next_journal(run, journal)?;
    if run.lease.state != LeaseState::Held
        || run.lease.admitted_core_generation != session.generation()
        || run.unknown
        || run.stop_requested
        || run.claim_count != run.observation_count
        || sequence != run.claim_count
        || sequence >= MAX_STEPS
        || !hex_digest(claim_digest)
    {
        return Err(invalid());
    }
    run.lease.scope.verify()?;
    let lifecycle = crate::workspace_lifecycle::writer_guard(store, &run.lease.scope)?;
    run.claim_count += 1;
    run.pending_claim = Some(claim_digest.into());
    run.source = journal.source.clone();
    let event = progress_event(run)?;
    let scope = run.lease.scope.clone();
    companion(
        next,
        session,
        journal,
        vec![event],
        vec![lifecycle],
        Some(scope),
    )
}
/// Records a future original journal observation, not a proof of application
/// success. Uncertainty never releases the writer or enables another claim.
#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn observe(
    store: &Store,
    session: &CoreSession,
    id: Uuid,
    sequence: u64,
    claim_digest: &str,
    observation_digest: &str,
    uncertain: bool,
    journal: &Journal,
) -> Result<Companion> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    let run = next.application_runs.get_mut(&id).ok_or_else(invalid)?;
    require_next_journal(run, journal)?;
    if run.lease.admitted_core_generation != session.generation()
        || run.claim_count != run.observation_count + 1
        || sequence != run.observation_count
        || run.pending_claim.as_deref() != Some(claim_digest)
        || !hex_digest(observation_digest)
    {
        return Err(invalid());
    }
    run.observation_count += 1;
    run.pending_claim = None;
    run.last_observation = Some(observation_digest.into());
    run.journal_unknown |= uncertain;
    run.unknown |= uncertain;
    if run.unknown {
        run.lease.state = LeaseState::ReconciliationRequired;
    }
    run.source = journal.source.clone();
    let event = progress_event(run)?;
    companion(next, session, journal, vec![event], vec![], None)
}
/// Private bookkeeping half of future Stop-all. Original owner cancellation is
/// separate and must be delivered independently. No guessed reconciliation.
#[allow(dead_code)]
pub(crate) fn fence_all(
    store: &Store,
    session: &CoreSession,
    journal: &Journal,
) -> Result<Option<Companion>> {
    fence_selected(store, session, journal, None)
}
#[allow(dead_code)]
pub(crate) fn fence_one(
    store: &Store,
    session: &CoreSession,
    journal: &Journal,
    run: Uuid,
) -> Result<Option<Companion>> {
    fence_selected(store, session, journal, Some(run))
}
fn fence_selected(
    store: &Store,
    session: &CoreSession,
    journal: &Journal,
    selected: Option<Uuid>,
) -> Result<Option<Companion>> {
    let mut next = ExecutionAuthority::new(store).snapshot()?;
    validate_session(&next, session)?;
    if selected.is_some_and(|id| !next.application_runs.contains_key(&id)) {
        return Err(invalid());
    }
    if journal.source.key != "application.execution.stop.v1" {
        return Err(invalid());
    }
    let mut events = Vec::new();
    for run in next.application_runs.values_mut() {
        if run.stop_requested || selected.is_some_and(|id| id != run.id) {
            continue;
        }
        run.stop_requested = true;
        run.unknown = true;
        run.lease.state = LeaseState::ReconciliationRequired;
        events.push(NewEvent::new(
            FENCES,
            "applicationWriterFenced",
            value(&Fence {
                run_id: run.id,
                immutable_digest: run.immutable_digest.clone(),
                writer_generation: run.lease.generation,
                source: journal.source.clone(),
            })?,
        ));
    }
    if events.is_empty() {
        return Ok(None);
    }
    companion(next, session, journal, events, vec![], None).map(Some)
}
fn require_next_journal(run: &ApplicationExecutionRun, journal: &Journal) -> Result<()> {
    if journal.source.key != journal_key(run.id)
        || journal.source.revision != run.source.revision.checked_add(1).ok_or_else(invalid)?
    {
        return Err(invalid());
    }
    Ok(())
}
fn companion(
    mut next: ExecutionSnapshot,
    session: &CoreSession,
    journal: &Journal,
    mut events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
    fresh_scope: Option<PhysicalScope>,
) -> Result<Companion> {
    let expected = next.revision;
    next.revision = expected.checked_add(1).ok_or_else(invalid)?;
    let fact = serde_json::json!({"source":journal.source,"coreGeneration":session.generation()});
    events.push(NewEvent::new(
        EVENTS,
        "applicationExecutionAuthorityChanged",
        fact.clone(),
    ));
    let mut result = Companion {
        source: journal.source.clone(),
        updates: vec![ProjectionUpdate {
            key: KEY.into(),
            expected_revision: expected,
            value: serde_json::to_value(StoredExecution {
                snapshot: next,
                digest: digest(&fact)?,
            })
            .map_err(persistence)?,
        }],
        events,
        guards,
        fresh_scope,
        inventory: None,
        journal_events: std::collections::BTreeSet::new(),
    };
    result.seal()?;
    Ok(result)
}
fn progress_event(run: &ApplicationExecutionRun) -> Result<NewEvent> {
    Ok(NewEvent::new(
        domain(run.id),
        "applicationWriterProgress",
        value(run)?,
    ))
}
pub(super) fn dispatch_used(state: &ExecutionSnapshot, id: Uuid) -> bool {
    state.application_runs.values().any(|r| r.dispatch_id == id)
}
pub(super) fn fence_restart(state: &mut ExecutionSnapshot) {
    for run in state.application_runs.values_mut() {
        run.lease.state = LeaseState::ReconciliationRequired;
        run.unknown = true;
        run.stop_requested = true;
    }
}
fn source_proof(store: &Store, source: &Source) -> Result<CommandEvidence> {
    if source.revision == 0
        || !hex_digest(&source.projection_digest)
        || source.key.len() > 128
        || source.command_id.len() > 128
    {
        return Err(invalid());
    }
    let proof = store
        .load_command_evidence(&source.key, &source.command_id)
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    if proof.result.revision != source.revision
        || bounded_digest(&proof.projection, MAX_HEAD)? != source.projection_digest
    {
        return Err(invalid());
    }
    Ok(proof)
}
fn original_event(
    store: &Store,
    source: &Source,
    event: &codeswitch_storage::EventRecord,
) -> Result<()> {
    let proof = source_proof(store, source)?;
    if !proof.events.iter().any(|e| e == event) {
        return Err(invalid());
    }
    Ok(())
}
/// Called by the existing shared snapshot reader before any writer/lifecycle
/// grant. Immutable indices and exact latest journal receipts fence head rollback.
pub(crate) fn authenticate_reservations(store: &Store, state: &ExecutionSnapshot) -> Result<()> {
    let reservations = store
        .replay(RESERVATIONS, 0, MAX_RUNS + 1)
        .map_err(persistence)?;
    let fences = store.replay(FENCES, 0, MAX_RUNS + 1).map_err(persistence)?;
    if reservations.len() > MAX_RUNS
        || fences.len() > MAX_RUNS
        || reservations.len() != state.application_runs.len()
    {
        return Err(invalid());
    }
    let mut stopped = BTreeMap::new();
    for event in fences {
        let fence: Fence = serde_json::from_value(event.payload.clone()).map_err(persistence)?;
        if event.kind != "applicationWriterFenced"
            || fence.source.key != "application.execution.stop.v1"
            || stopped.insert(fence.run_id, fence.clone()).is_some()
        {
            return Err(invalid());
        }
        original_event(store, &fence.source, &event)?;
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut dispatches = std::collections::BTreeSet::new();
    for event in reservations {
        let original: ApplicationExecutionRun =
            serde_json::from_value(event.payload.clone()).map_err(persistence)?;
        let run = state
            .application_runs
            .get(&original.id)
            .ok_or_else(invalid)?;
        if event.kind != "applicationWriterReserved"
            || !seen.insert(original.id)
            || !dispatches.insert(run.dispatch_id)
            || original.source.key != journal_key(original.id)
            || original.source.revision != 1
            || original.claim_count != 0
            || original.observation_count != 0
            || original.pending_claim.is_some()
            || original.last_observation.is_some()
            || original.journal_unknown
            || original.unknown
            || original.stop_requested
            || original.lease.state != LeaseState::Held
            || original.lease.generation == 0
            || original.lease.generation > state.last_writer_generation
            || original.lease.admitted_core_generation == 0
            || original.lease.admitted_core_generation > state.core_generation
            || state.runs.contains_key(&run.id)
            || state.supervisor_runs.contains_key(&run.id)
            || state.check_runs.contains_key(&run.id)
            || checks::dispatch_used(state, run.dispatch_id)
            || state.runs.values().any(|r| {
                r.actions
                    .values()
                    .any(|a| a.dispatch_id == Some(run.dispatch_id))
            })
            || state.supervisor_runs.values().any(|r| {
                r.actions
                    .values()
                    .any(|a| a.dispatch_id == Some(run.dispatch_id))
            })
            || [
                original.id,
                original.dispatch_id,
                original.project_id,
                original.candidate_id,
                original.operation_id,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !hex_digest(&original.manifest_digest)
            || !hex_digest(&original.immutable_digest)
            || !same_immutable(&original, run)
        {
            return Err(invalid());
        }
        original_event(store, &original.source, &event)?;
        if run.source.key != journal_key(run.id)
            || run.source.command_id
                != format!("application-journal:{}:{:09}", run.id, run.source.revision)
            || store
                .latest_command_id(&run.source.key)
                .map_err(persistence)?
                .as_deref()
                != Some(run.source.command_id.as_str())
        {
            return Err(invalid());
        }
        let proof = source_proof(store, &run.source)?;
        let head = store
            .load_projection(&run.source.key)
            .map_err(persistence)?
            .ok_or_else(invalid)?;
        if head.revision != run.source.revision || head.value != proof.projection {
            return Err(invalid());
        }
        let matching = proof
            .events
            .iter()
            .filter(|e| e.project_id == domain(run.id) && e.kind == "applicationWriterProgress")
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            return Err(invalid());
        }
        let recorded: ApplicationExecutionRun =
            serde_json::from_value(matching[0].payload.clone()).map_err(persistence)?;
        if !same_immutable(run, &recorded)
            || run.source != recorded.source
            || run.claim_count != recorded.claim_count
            || run.observation_count != recorded.observation_count
            || run.pending_claim != recorded.pending_claim
            || run.last_observation != recorded.last_observation
            || run.journal_unknown != recorded.journal_unknown
            || run.claim_count > MAX_STEPS
            || run.observation_count > run.claim_count
            || run.claim_count - run.observation_count > 1
            || run.pending_claim.is_some() != (run.claim_count != run.observation_count)
            || run.pending_claim.as_ref().is_some_and(|v| !hex_digest(v))
            || run
                .last_observation
                .as_ref()
                .is_some_and(|v| !hex_digest(v))
            || run.last_observation.is_some() != (run.observation_count != 0)
            || run.source.revision != 1 + run.claim_count + run.observation_count
        {
            return Err(invalid());
        }
        let restart = run.lease.admitted_core_generation != state.core_generation;
        let fenced = if let Some(fence) = stopped.remove(&run.id) {
            if fence.immutable_digest != run.immutable_digest
                || fence.writer_generation != run.lease.generation
            {
                return Err(invalid());
            }
            true
        } else {
            false
        };
        let stop = restart || fenced;
        let unknown = run.journal_unknown || stop;
        if run.stop_requested != stop
            || run.unknown != unknown
            || run.lease.state
                != if unknown {
                    LeaseState::ReconciliationRequired
                } else {
                    LeaseState::Held
                }
        {
            return Err(invalid());
        }
    }
    if !stopped.is_empty() {
        return Err(invalid());
    }
    Ok(())
}
fn same_immutable(a: &ApplicationExecutionRun, b: &ApplicationExecutionRun) -> bool {
    a.id == b.id
        && a.dispatch_id == b.dispatch_id
        && a.project_id == b.project_id
        && a.candidate_id == b.candidate_id
        && a.operation_id == b.operation_id
        && a.manifest_digest == b.manifest_digest
        && a.immutable_digest == b.immutable_digest
        && a.lease.generation == b.lease.generation
        && a.lease.admitted_core_generation == b.lease.admitted_core_generation
        && a.lease.scope == b.lease.scope
}
fn journal_key(id: Uuid) -> String {
    format!("application.journal.v1.{id}")
}
fn domain(id: Uuid) -> String {
    format!("application:application-run:{id}")
}
fn value(v: &impl Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(persistence)
}
fn bounded_digest(value: &impl Serialize, maximum: usize) -> Result<String> {
    struct Count {
        size: usize,
        max: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.size = self
                .size
                .checked_add(b.len())
                .filter(|n| *n <= self.max)
                .ok_or_else(|| std::io::Error::other("application metadata bound"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(
        Count {
            size: 0,
            max: maximum,
        },
        value,
    )
    .map_err(persistence)?;
    digest(value)
}
fn invalid() -> Error {
    Error::Permission(
        "Application reservation history is unavailable or requires reconciliation".into(),
    )
}
#[cfg(test)]
#[path = "execution_application_tests.rs"]
mod tests;
