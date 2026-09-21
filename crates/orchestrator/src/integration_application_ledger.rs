//! Bounded per-step history; no record restores a filesystem token.
use super::*;
use codeswitch_storage::{CommandEvidence, InventoryAttribution, NewEvent, ProjectionUpdate};

const STEP_BYTES: usize = 64 * 1024;
const MAX_STEPS: u64 = 13_000_000;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Origin {
    pub request: ApplicationReviewRequest,
    pub ready_source: CheckSource,
    pub operation_id: Uuid,
    pub manifest_digest: String,
    pub scope: execution::PhysicalScope,
    pub production_authorized: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Head {
    pub revision: u64,
    pub run_id: Uuid,
    pub origin_digest: String,
    pub claims: u64,
    pub observations: u64,
    pub pending_claim: Option<String>,
    pub last_observation: Option<String>,
    pub chain_digest: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Step {
    pub run_id: Uuid,
    pub origin_digest: String,
    pub sequence: u64,
    pub claim_digest: String,
    pub observation_digest: Option<String>,
    pub data: serde_json::Value,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Outcome {
    pub run_id: Uuid,
    pub origin_digest: String,
    pub head_revision: u64,
    pub head_digest: String,
    pub kind: ApplicationRunOutcome,
}
pub(super) struct Saved {
    pub origin: Origin,
    pub head: Head,
    pub review: ReviewRecord,
    pub source: CheckSource,
    pub outcome: Option<Outcome>,
}
pub(super) struct Pending {
    pub journal: execution::application::Journal,
    pub companion: execution::application::Companion,
    pub head: Head,
}
pub(super) fn key(run: Uuid) -> String {
    format!("application.journal.v1.{run}")
}
fn origin_key(run: Uuid) -> String {
    format!("application.origin.v1.{run}")
}
fn step_key(run: Uuid, sequence: u64, observation: bool) -> String {
    format!(
        "application.step.v1.{run}.{sequence:08}.{}",
        if observation { "observation" } else { "claim" }
    )
}
fn outcome_key(run: Uuid) -> String {
    format!("application.outcome.v1.{run}")
}
fn command(run: Uuid, revision: u64) -> String {
    format!("application-journal:{run}:{revision:09}")
}
fn domain(run: Uuid) -> String {
    format!("application-journal:{run}")
}
fn bounded(v: &impl Serialize) -> Result<serde_json::Value> {
    if !bounded_metadata(v, STEP_BYTES)? {
        return Err(invalid());
    }
    let value = json(v)?;
    codeswitch_storage::screen_bytes(&serde_json::to_vec(&value).map_err(persist)?)
        .map_err(persist)?;
    Ok(value)
}
fn decode<T: serde::de::DeserializeOwned>(v: &serde_json::Value) -> Result<T> {
    if !bounded_metadata(v, STEP_BYTES)? {
        return Err(invalid());
    }
    serde_json::from_value(v.clone()).map_err(persist)
}
fn event<'a>(
    proof: &'a CommandEvidence,
    run: Uuid,
    kind: &str,
) -> Result<&'a codeswitch_storage::EventRecord> {
    let mut matches = proof
        .events
        .iter()
        .filter(|e| e.project_id == domain(run) && e.kind == kind);
    let result = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some() {
        return Err(invalid());
    }
    Ok(result)
}
fn proof(service: &CoordinatorService, run: Uuid, revision: u64) -> Result<CommandEvidence> {
    let p = service
        .store
        .load_command_evidence(&key(run), &command(run, revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if p.result.revision != revision || p.result.duplicate {
        return Err(invalid());
    }
    Ok(p)
}
fn validate_head(h: &Head) -> Result<()> {
    if h.run_id.is_nil()
        || !hash(&h.origin_digest)
        || !hash(&h.chain_digest)
        || h.claims > MAX_STEPS
        || h.observations > h.claims
        || h.claims - h.observations > 1
        || h.revision != 1 + h.claims + h.observations
        || h.pending_claim.is_some() != (h.claims != h.observations)
        || h.pending_claim.as_ref().is_some_and(|v| !hash(v))
        || h.last_observation.is_some() != (h.observations != 0)
        || h.last_observation.as_ref().is_some_and(|v| !hash(v))
    {
        return Err(invalid());
    }
    Ok(())
}
fn original_review(service: &CoordinatorService, o: &Origin) -> Result<ReviewRecord> {
    super::super::ledger::validate_request(&o.request)?;
    if o.operation_id.is_nil() || !hash(&o.manifest_digest) || o.production_authorized {
        return Err(invalid());
    }
    let saved = super::super::ledger::read(service, &o.request)?.ok_or_else(invalid)?;
    if saved.record.revision != 3
        || saved.source != o.ready_source
        || saved
            .record
            .plan
            .as_ref()
            .is_none_or(|p| p.manifest_digest != o.manifest_digest)
    {
        return Err(invalid());
    }
    Ok(saved.record)
}
pub(super) fn read(
    service: &CoordinatorService,
    r: &ApplicationReviewRequest,
) -> Result<Option<Saved>> {
    super::super::ledger::validate_request(r)?;
    let execution = ExecutionAuthority::new(&service.store).snapshot()?;
    let head = service
        .store
        .load_projection(&key(r.command_id))
        .map_err(persist)?;
    let origin = service
        .store
        .load_projection(&origin_key(r.command_id))
        .map_err(persist)?;
    let Some(h) = head else {
        if origin.is_some() || execution.application_runs.contains_key(&r.command_id) {
            return Err(invalid());
        }
        return Ok(None);
    };
    let head: Head = decode(&h.value)?;
    validate_head(&head)?;
    if h.revision != head.revision || head.run_id != r.command_id {
        return Err(invalid());
    }
    let first = proof(service, r.command_id, 1)?;
    let origin_projection = origin.ok_or_else(invalid)?;
    let origin: Origin = decode(&origin_projection.value)?;
    if origin_projection.revision != 1
        || origin.request != *r
        || event(&first, r.command_id, "applicationRunOrigin")?.payload != origin_projection.value
        || head.origin_digest != digest(&origin)?
    {
        return Err(invalid());
    }
    let current = proof(service, r.command_id, head.revision)?;
    if current.projection != h.value
        || service
            .store
            .latest_command_id(&key(r.command_id))
            .map_err(persist)?
            .as_deref()
            != Some(command(r.command_id, head.revision).as_str())
    {
        return Err(invalid());
    }
    let run = execution
        .application_runs
        .get(&r.command_id)
        .ok_or_else(invalid)?;
    if run.project_id != r.project_id
        || run.candidate_id != r.candidate_id
        || run.operation_id != origin.operation_id
        || run.manifest_digest != origin.manifest_digest
        || run.immutable_digest != head.origin_digest
        || run.lease.scope != origin.scope
        || run.claim_count != head.claims
        || run.observation_count != head.observations
    {
        return Err(invalid());
    }
    if head.claims > head.observations {
        let step = read_step(service, &origin, head.claims - 1, false)?;
        if head.pending_claim.as_deref() != Some(step.claim_digest.as_str()) {
            return Err(invalid());
        }
    }
    if head.observations > 0 {
        let step = read_step(service, &origin, head.observations - 1, true)?;
        if head.last_observation != step.observation_digest {
            return Err(invalid());
        }
    }
    let review = original_review(service, &origin)?;
    let outcome = read_outcome(service, &origin, &head)?;
    Ok(Some(Saved {
        origin,
        head,
        review,
        source: CheckSource {
            command_id: command(r.command_id, h.revision),
            revision: h.revision,
            event_id: current.events.first().ok_or_else(invalid)?.id.clone(),
            event_sequence: current.events.first().ok_or_else(invalid)?.sequence,
        },
        outcome,
    }))
}
pub(super) fn read_step(
    service: &CoordinatorService,
    o: &Origin,
    sequence: u64,
    observation: bool,
) -> Result<Step> {
    if sequence >= MAX_STEPS {
        return Err(invalid());
    }
    let run = o.request.command_id;
    let revision = 2 + sequence * 2 + u64::from(observation);
    let p = service
        .store
        .load_projection(&step_key(run, sequence, observation))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let step: Step = decode(&p.value)?;
    let evidence = proof(service, run, revision)?;
    if p.revision != 1
        || step.run_id != run
        || step.origin_digest != digest(o)?
        || step.sequence != sequence
        || !hash(&step.claim_digest)
        || step.observation_digest.is_some() != observation
        || step.observation_digest.as_ref().is_some_and(|v| !hash(v))
        || event(
            &evidence,
            run,
            if observation {
                "applicationObserved"
            } else {
                "applicationClaimed"
            },
        )?
        .payload
            != p.value
    {
        return Err(invalid());
    }
    let claim = if observation {
        step.data.get("claim").ok_or_else(invalid)?
    } else {
        &step.data
    };
    if digest(claim)? != step.claim_digest
        || claim.get("operationId") != Some(&json(&o.operation_id)?)
        || claim.get("manifestDigest").and_then(|v| v.as_str()) != Some(o.manifest_digest.as_str())
        || claim.get("sequence").and_then(|v| v.as_u64()) != Some(sequence)
    {
        return Err(invalid());
    }
    if observation {
        let original = read_step(service, o, sequence, false)?;
        if Some(digest(&step.data)?) != step.observation_digest
            || original.claim_digest != step.claim_digest
            || original.data != *claim
        {
            return Err(invalid());
        }
    }
    Ok(step)
}
/// Read-only audit of one captured journal head. Each callback yields at most
/// one bounded original claim/observation pair; it never constructs an effect
/// token or collects the whole journal. The consumer must visit every slot in
/// order, including slots after evidence it cannot use for classification.
pub(super) struct ClassificationJournal<'a> {
    service: &'a CoordinatorService,
    origin: &'a Origin,
    head: &'a Head,
    budget: &'a Budget,
    next: u64,
    chain_digest: String,
}
impl<'a> ClassificationJournal<'a> {
    pub(super) fn new(
        service: &'a CoordinatorService,
        origin: &'a Origin,
        head: &'a Head,
        budget: &'a Budget,
    ) -> Result<Self> {
        budget.check()?;
        validate_head(head)?;
        if head.run_id != origin.request.command_id || head.origin_digest != digest(origin)? {
            return Err(invalid());
        }
        Ok(Self {
            service,
            origin,
            head,
            budget,
            next: 0,
            chain_digest: digest(&("applicationChainV1", origin))?,
        })
    }
    pub(super) fn next(
        &mut self,
        sequence: u64,
    ) -> Result<(serde_json::Value, Option<serde_json::Value>)> {
        self.budget.check()?;
        if sequence != self.next || sequence >= self.head.claims {
            return Err(invalid());
        }
        let _gate = self.service.store.dispatch_guard().map_err(persist)?;
        self.budget.check()?;
        let claim = read_step(self.service, self.origin, sequence, false)?;
        self.budget.check()?;
        let mut chain = digest(&(&self.chain_digest, &claim.claim_digest))?;
        let observation = if sequence < self.head.observations {
            // Missing or malformed immutable evidence is an error, never an
            // absent observation. Only the captured pending claim has None.
            let observation = read_step(self.service, self.origin, sequence, true)?;
            self.budget.check()?;
            chain = digest(&(
                &chain,
                observation
                    .observation_digest
                    .as_ref()
                    .ok_or_else(invalid)?,
            ))?;
            Some(observation.data)
        } else {
            None
        };
        self.budget.check()?;
        self.chain_digest = chain;
        self.next += 1;
        Ok((claim.data, observation))
    }
    pub(super) fn finish(&self) -> Result<()> {
        self.budget.check()?;
        if self.next != self.head.claims || self.chain_digest != self.head.chain_digest {
            return Err(invalid());
        }
        Ok(())
    }
}
fn attribution(review: &ReviewRecord) -> Result<InventoryAttribution> {
    Ok(super::super::ledger::inventory(review)?.primary)
}
fn attach(
    c: execution::application::Companion,
    review: &ReviewRecord,
    updates: &[ProjectionUpdate],
    events: &[NewEvent],
    guards: &[ProjectionGuard],
) -> Result<execution::application::Companion> {
    let c = c.with_journal_data(updates, events, guards)?;
    let inventory = c.inventory_for_journal(Some(&attribution(review)?));
    c.with_inventory(inventory)
}
/// Current() includes the shared execution guard. Replace only an exactly
/// matching sampled revision by the same-gate execution companion CAS.
pub(super) fn domain_guards(
    service: &CoordinatorService,
    session: &CoreSession,
    review: &ReviewRecord,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = current(service, session, &review.candidate)?;
    let state = ExecutionAuthority::new(&service.store).snapshot()?;
    let position = guards
        .iter()
        .position(|g| g.key == execution::KEY)
        .ok_or_else(invalid)?;
    if guards[position].expected_revision != state.revision
        || guards.iter().filter(|g| g.key == execution::KEY).count() != 1
    {
        return Err(invalid());
    }
    guards.remove(position);
    crate::worker_repository_input::unique_guards(guards)
}
pub(super) fn reserve(
    service: &CoordinatorService,
    session: &CoreSession,
    origin: &Origin,
    review: &ReviewRecord,
) -> Result<Pending> {
    let guards = domain_guards(service, session, review)?;
    let head = Head {
        revision: 1,
        run_id: origin.request.command_id,
        origin_digest: digest(origin)?,
        claims: 0,
        observations: 0,
        pending_claim: None,
        last_observation: None,
        chain_digest: digest(&("applicationChainV1", origin))?,
    };
    let journal = execution::application::Journal::step(head.run_id, 1, bounded(&head)?)?;
    let companion = execution::application::reserve(
        &service.store,
        session,
        execution::application::Reservation {
            id: head.run_id,
            dispatch_id: head.run_id,
            project_id: origin.request.project_id,
            candidate_id: origin.request.candidate_id,
            operation_id: origin.operation_id,
            manifest_digest: origin.manifest_digest.clone(),
            immutable_digest: head.origin_digest.clone(),
            scope: origin.scope.clone(),
        },
        &journal,
    )?;
    let companion = attach(
        companion,
        review,
        &[ProjectionUpdate {
            key: origin_key(head.run_id),
            expected_revision: 0,
            value: bounded(origin)?,
        }],
        &[NewEvent::new(
            domain(head.run_id),
            "applicationRunOrigin",
            bounded(origin)?,
        )],
        &guards,
    )?;
    Ok(Pending {
        journal,
        companion,
        head,
    })
}
pub(super) fn claim(
    service: &CoordinatorService,
    session: &CoreSession,
    saved: &Saved,
    claim: &ApplicationClaim,
) -> Result<Pending> {
    let guards = domain_guards(service, session, &saved.review)?;
    let mut head = saved.head.clone();
    if saved.outcome.is_some() || claim.sequence != head.claims || head.claims != head.observations
    {
        return Err(invalid());
    }
    let data = bounded(claim)?;
    let hash = digest(&data)?;
    head.revision += 1;
    head.claims += 1;
    head.pending_claim = Some(hash.clone());
    head.chain_digest = digest(&(&head.chain_digest, &hash))?;
    let step = Step {
        run_id: head.run_id,
        origin_digest: head.origin_digest.clone(),
        sequence: claim.sequence,
        claim_digest: hash.clone(),
        observation_digest: None,
        data,
    };
    let journal =
        execution::application::Journal::step(head.run_id, head.revision, bounded(&head)?)?;
    let companion = execution::application::claim(
        &service.store,
        session,
        head.run_id,
        claim.sequence,
        &hash,
        &journal,
    )?;
    let companion = attach(
        companion,
        &saved.review,
        &[ProjectionUpdate {
            key: step_key(head.run_id, claim.sequence, false),
            expected_revision: 0,
            value: bounded(&step)?,
        }],
        &[NewEvent::new(
            domain(head.run_id),
            "applicationClaimed",
            bounded(&step)?,
        )],
        &guards,
    )?;
    Ok(Pending {
        journal,
        companion,
        head,
    })
}
pub(super) fn observe(
    service: &CoordinatorService,
    session: &CoreSession,
    saved: &Saved,
    observation: &ApplicationObservation,
) -> Result<Pending> {
    registered(service, session, saved.origin.request.project_id)?;
    let mut head = saved.head.clone();
    let claim_hash = digest(&bounded(&observation.claim)?)?;
    if observation.claim.sequence != head.observations
        || head.pending_claim.as_deref() != Some(claim_hash.as_str())
    {
        return Err(invalid());
    }
    let data = bounded(observation)?;
    let hash = digest(&data)?;
    head.revision += 1;
    head.observations += 1;
    head.pending_claim = None;
    head.last_observation = Some(hash.clone());
    head.chain_digest = digest(&(&head.chain_digest, &hash))?;
    let step = Step {
        run_id: head.run_id,
        origin_digest: head.origin_digest.clone(),
        sequence: observation.claim.sequence,
        claim_digest: claim_hash.clone(),
        observation_digest: Some(hash.clone()),
        data,
    };
    let journal =
        execution::application::Journal::step(head.run_id, head.revision, bounded(&head)?)?;
    let companion = execution::application::observe(
        &service.store,
        session,
        head.run_id,
        step.sequence,
        &claim_hash,
        &hash,
        !observation.completed,
        &journal,
    )?;
    let companion = attach(
        companion,
        &saved.review,
        &[ProjectionUpdate {
            key: step_key(head.run_id, step.sequence, true),
            expected_revision: 0,
            value: bounded(&step)?,
        }],
        &[NewEvent::new(
            domain(head.run_id),
            "applicationObserved",
            bounded(&step)?,
        )],
        &[],
    )?;
    Ok(Pending {
        journal,
        companion,
        head,
    })
}
pub(super) fn outcome(
    service: &CoordinatorService,
    session: &CoreSession,
    saved: &Saved,
    kind: ApplicationRunOutcome,
) -> Result<()> {
    let o = Outcome {
        run_id: saved.head.run_id,
        origin_digest: saved.head.origin_digest.clone(),
        head_revision: saved.head.revision,
        head_digest: digest(&saved.head)?,
        kind,
    };
    let value = bounded(&o)?;
    let key = outcome_key(o.run_id);
    let command = format!("application-outcome:{}", o.run_id);
    let gate = service.store.dispatch_guard().map_err(persist)?;
    if let Some(proof) = service
        .store
        .load_command_evidence(&key, &command)
        .map_err(persist)?
    {
        if proof.projection != value
            || proof.result.revision != 1
            || proof.result.duplicate
            || event(&proof, o.run_id, "applicationRunOutcome")?.payload != value
        {
            return Err(invalid());
        }
        return Ok(());
    }
    let guard = registered(service, session, saved.origin.request.project_id)?;
    let actual = read(service, &saved.origin.request)?.ok_or_else(invalid)?;
    if json(&actual.head)? != json(&saved.head)? {
        return Err(invalid());
    }
    let event = NewEvent::new(domain(o.run_id), "applicationRunOutcome", value.clone());
    let a = attribution(&saved.review)?;
    let inventory = codeswitch_storage::CommitInventory {
        primary: a.clone(),
        command: a.clone(),
        events: vec![a],
        companions: Default::default(),
    };
    service
        .store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key,
            0,
            &command,
            &value,
            &[event],
            &[],
            &[
                guard,
                ProjectionGuard {
                    key: self::key(o.run_id),
                    expected_revision: o.head_revision,
                },
            ],
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
fn read_outcome(service: &CoordinatorService, o: &Origin, head: &Head) -> Result<Option<Outcome>> {
    let key = outcome_key(head.run_id);
    let command = format!("application-outcome:{}", head.run_id);
    let projection = service.store.load_projection(&key).map_err(persist)?;
    let proof = service
        .store
        .load_command_evidence(&key, &command)
        .map_err(persist)?;
    let Some(projection) = projection else {
        if proof.is_some() {
            return Err(invalid());
        }
        return Ok(None);
    };
    let proof = proof.ok_or_else(invalid)?;
    let value: Outcome = decode(&projection.value)?;
    if projection.revision != 1
        || proof.result.revision != 1
        || projection.value != proof.projection
        || event(&proof, head.run_id, "applicationRunOutcome")?.payload != projection.value
        || value.run_id != head.run_id
        || value.origin_digest != digest(o)?
        || value.head_revision != head.revision
        || value.head_digest != digest(head)?
    {
        return Err(invalid());
    }
    Ok(Some(value))
}
