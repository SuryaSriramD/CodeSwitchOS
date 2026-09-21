//! Exact immutable phase receipts and pre-put resource attribution. No index
//! implies live ownership; every phase is authenticated against original events.
use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryResource, InventoryResourceKind,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub revision: u64,
    pub request: ApplicationReviewRequest,
    pub request_digest: String,
    pub owner: Uuid,
    pub requested_by: CheckProvenance,
    pub candidate: IntegrationCandidateRecord,
    pub candidate_source: CheckSource,
    pub capture_chunks: Vec<BlobRef>,
    pub original_root: InventoryResource,
    pub plan: Option<codec::Descriptor>,
}
pub(super) struct Saved {
    pub record: Record,
    pub source: CheckSource,
}
impl Saved {
    pub(super) fn receipt(&self, duplicate: bool) -> Result<ApplicationReviewReceipt> {
        let phase = match self.record.revision {
            1 => ApplicationReviewPhase::Intent,
            2 => ApplicationReviewPhase::Planned,
            3 => ApplicationReviewPhase::Ready,
            _ => return Err(invalid()),
        };
        let p = self.record.plan.as_ref();
        Ok(ApplicationReviewReceipt {
            request: self.record.request.clone(),
            revision: self.record.revision,
            phase,
            manifest_digest: p.map(|p| p.manifest_digest.clone()),
            change_count: p.map(|p| p.change_count),
            before_image_bytes: p.map(|p| p.before_image_bytes),
            before_xattr_bytes: p.map(|p| p.before_xattr_bytes),
            source: self.source.clone(),
            duplicate,
            application_available: false,
        })
    }
}
pub(super) fn key(r: &ApplicationReviewRequest) -> String {
    format!(
        "integration.application.review.v1.{}.{}",
        r.project_id, r.command_id
    )
}
fn command(r: &ApplicationReviewRequest, revision: u64) -> String {
    format!("application-review:{}:{revision}", r.command_id)
}
fn domain(r: &ApplicationReviewRequest) -> String {
    format!("application-review:{}", r.command_id)
}
pub(super) fn validate_request(r: &ApplicationReviewRequest) -> Result<()> {
    if [r.command_id, r.project_id, r.candidate_id]
        .iter()
        .any(Uuid::is_nil)
        || r.expected_revision != 1
        || !hash(&r.expected_merge_digest)
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate(r: &Record) -> Result<()> {
    if !bounded_metadata(r, RECORD_BYTES)? {
        return Err(invalid());
    }
    validate_request(&r.request)?;
    super::super::ledger::validate_record(&r.candidate)?;
    if !(1..=3).contains(&r.revision)
        || r.owner.is_nil()
        || r.request_digest != digest(&r.request)?
        || r.requested_by.actor != CheckProvenanceActor::User
        || r.requested_by.core_instance.is_nil()
        || r.requested_by.core_generation == 0
        || r.candidate.candidate_id != r.request.candidate_id
        || r.candidate.revision != r.request.expected_revision
        || r.candidate.request.selection.expected_project_id != r.request.project_id
        || r.candidate.merge_digest != r.request.expected_merge_digest
        || r.candidate.outcome != IntegrationCandidateOutcome::Clean
        || r.candidate.candidate.is_none()
        || r.capture_chunks.is_empty()
        || r.capture_chunks.len() > 35
        || r.capture_chunks
            .iter()
            .any(|b| !hash(&b.hash) || b.size == 0 || b.size > 8 * 1024 * 1024)
        || r.original_root.kind != InventoryResourceKind::OriginalRepository
        || !hash(&r.original_root.identity)
        || r.original_root.bytes.is_some()
        || (r.revision == 1) != r.plan.is_none()
    {
        return Err(invalid());
    }
    if let Some(plan) = &r.plan {
        codec::validate_descriptor(plan)?;
    }
    Ok(())
}
fn source_authentication(service: &CoordinatorService, r: &Record) -> Result<()> {
    let candidate = authenticated_preparation_source(
        &service.store,
        r.request.project_id,
        r.request.candidate_id,
    )?;
    if json(&candidate.record)? != json(&r.candidate)? || candidate.source != r.candidate_source {
        return Err(invalid());
    }
    let input = historical_inputs(service, &candidate.record)?;
    if input.capture.chunks != r.capture_chunks {
        return Err(invalid());
    }
    let path = input.capture.source_root.to_str().ok_or_else(invalid)?;
    let mut h = Sha256::new();
    h.update(b"CodeSwitchOS/original-repository-inventory/v1\0");
    h.update(path.as_bytes());
    if r.original_root.identity != format!("{:x}", h.finalize()) {
        return Err(invalid());
    }
    Ok(())
}
fn same_origin(a: &Record, b: &Record) -> Result<bool> {
    Ok(json(&(
        &a.request,
        &a.request_digest,
        a.owner,
        &a.requested_by,
        &a.candidate,
        &a.candidate_source,
        &a.capture_chunks,
        &a.original_root,
    ))? == json(&(
        &b.request,
        &b.request_digest,
        b.owner,
        &b.requested_by,
        &b.candidate,
        &b.candidate_source,
        &b.capture_chunks,
        &b.original_root,
    ))?)
}
pub(super) fn read(
    service: &CoordinatorService,
    r: &ApplicationReviewRequest,
) -> Result<Option<Saved>> {
    validate_request(r)?;
    let store = &service.store;
    let key = key(r);
    #[cfg(test)]
    let p = tests_projection(&key, store)?;
    #[cfg(not(test))]
    let p = store.load_projection(&key).map_err(persist)?;
    let latest = store.latest_command_id(&key).map_err(persist)?;
    let events = store.replay(&domain(r), 0, 4).map_err(persist)?;
    let Some(p) = p else {
        if latest.is_some() || !events.is_empty() {
            return Err(invalid());
        }
        return Ok(None);
    };
    if !bounded_metadata(&p.value, RECORD_BYTES)? {
        return Err(invalid());
    }
    let record: Record = serde_json::from_value(p.value.clone()).map_err(persist)?;
    validate(&record)?;
    if record.request != *r
        || p.revision != record.revision
        || latest.as_deref() != Some(command(r, record.revision).as_str())
        || events.len() != record.revision as usize
    {
        return Err(invalid());
    }
    let mut prior: Option<Record> = None;
    let mut last = None;
    for revision in 1..=record.revision {
        let id = command(r, revision);
        let evidence = store
            .load_command_evidence(&key, &id)
            .map_err(persist)?
            .ok_or_else(invalid)?;
        if !bounded_metadata(&evidence.projection, RECORD_BYTES)? {
            return Err(invalid());
        }
        let saved: Record = serde_json::from_value(evidence.projection.clone()).map_err(persist)?;
        validate(&saved)?;
        if saved.revision != revision
            || !same_origin(&saved, &record)?
            || evidence.result.revision != revision
            || evidence.result.duplicate
            || evidence.events.len() != 1
            || evidence.events[0] != events[(revision - 1) as usize]
            || evidence.events[0].project_id != domain(r)
            || evidence.events[0].kind != "applicationReviewProgress"
            || evidence.events[0].payload != evidence.projection
        {
            return Err(invalid());
        }
        if let Some(prior) = &prior {
            if revision == 3 && prior.plan != saved.plan {
                return Err(invalid());
            }
        }
        if revision == record.revision && evidence.projection != p.value {
            return Err(invalid());
        }
        last = Some(source(&id, &evidence)?);
        prior = Some(saved);
    }
    source_authentication(service, &record)?;
    Ok(Some(Saved {
        record,
        source: last.ok_or_else(invalid)?,
    }))
}
pub(super) fn inventory(r: &Record) -> Result<CommitInventory> {
    let mut resources = BTreeMap::new();
    let blobs = r
        .capture_chunks
        .iter()
        .chain(std::iter::once(&r.candidate.frozen_record))
        .chain(r.plan.iter().flat_map(|p| p.ordered_refs()));
    for b in blobs {
        let resource = InventoryResource::blob(b);
        if resources
            .insert(b.hash.clone(), resource.clone())
            .is_some_and(|old| old != resource)
        {
            return Err(invalid());
        }
    }
    let mut a = InventoryAttribution::project(r.request.project_id.to_string());
    a.resources.push(r.original_root.clone());
    a.resources.extend(resources.into_values());
    if a.resources.len() > 46 {
        return Err(invalid());
    }
    Ok(CommitInventory {
        primary: a.clone(),
        command: a.clone(),
        events: vec![a],
        companions: BTreeMap::new(),
    })
}
pub(super) fn ack(service: &CoordinatorService, r: &Record) -> Result<Option<Saved>> {
    let Some(saved) = read(service, &r.request)? else {
        return Ok(None);
    };
    if saved.record.revision < r.revision {
        return Ok(None);
    }
    let e = service
        .store
        .load_command_evidence(&key(&r.request), &command(&r.request, r.revision))
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if e.projection != json(r)? {
        return Err(invalid());
    }
    Ok(Some(Saved {
        record: r.clone(),
        source: source(&command(&r.request, r.revision), &e)?,
    }))
}
pub(super) fn commit(
    service: &CoordinatorService,
    session: &CoreSession,
    r: &Record,
    budget: &Budget,
) -> Result<Saved> {
    validate(r)?;
    let store = &service.store;
    let gate = store.dispatch_guard().map_err(persist)?;
    // Authenticate complete current history before acknowledging a prior phase.
    // An exact ACK performs no new write and is allowed after original Stop.
    if let Some(saved) = read(service, &r.request)? {
        if r.revision == 1 && saved.record.owner != r.owner {
            return Ok(saved);
        }
        if saved.record.revision >= r.revision {
            let e = store
                .load_command_evidence(&key(&r.request), &command(&r.request, r.revision))
                .map_err(persist)?
                .ok_or_else(invalid)?;
            if e.projection != json(r)? {
                return Err(invalid());
            }
            return Ok(Saved {
                record: r.clone(),
                source: source(&command(&r.request, r.revision), &e)?,
            });
        }
        if saved.record.revision + 1 != r.revision
            || !same_origin(&saved.record, r)?
            || (r.revision == 3 && saved.record.plan != r.plan)
        {
            return Err(invalid());
        }
    } else if r.revision != 1 {
        return Err(invalid());
    }
    budget.check()?;
    let registered_guard = registered(service, session, r.request.project_id)?;
    if r.requested_by.core_instance != session.instance()
        || r.requested_by.core_generation != session.generation()
    {
        return Err(invalid());
    }
    source_authentication(service, r)?;
    // Fresh observation admission requires exact current selected inputs. Later
    // staging is historical persistence, with immutable origin still required.
    let guards = if r.revision == 1 {
        // Current admission includes the freshly authenticated core guard.
        // Storage rejects duplicate keys, even with matching revisions.
        current(service, session, &r.candidate)?
    } else {
        vec![registered_guard]
    };
    let value = json(r)?;
    let events = [NewEvent::new(
        domain(&r.request),
        "applicationReviewProgress",
        value.clone(),
    )];
    let ownership = inventory(r)?;
    budget.check()?;
    #[cfg(test)]
    if hooks::FAIL_BEFORE_COMMIT.get() == r.revision {
        hooks::FAIL_BEFORE_COMMIT.set(0);
        return Err(persist("synthetic before review commit"));
    }
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key(&r.request),
            r.revision - 1,
            &command(&r.request, r.revision),
            &value,
            &events,
            &[],
            &guards,
            &ownership,
        )
        .map_err(persist)?;
    #[cfg(test)]
    if hooks::LOSE_ACK.get() == r.revision {
        hooks::LOSE_ACK.set(0);
        return Err(persist("synthetic lost review ACK"));
    }
    read(service, &r.request)?.ok_or_else(invalid)
}
#[cfg(test)]
thread_local! {pub(super) static PROJECTION:std::cell::RefCell<Option<(String,Option<codeswitch_storage::Projection>)>>=const{std::cell::RefCell::new(None)};}
#[cfg(test)]
fn tests_projection(key: &str, store: &Store) -> Result<Option<codeswitch_storage::Projection>> {
    if let Some(p) =
        PROJECTION.with_borrow(|v| v.as_ref().filter(|(k, _)| k == key).map(|(_, p)| p.clone()))
    {
        return Ok(p);
    }
    store.load_projection(key).map_err(persist)
}
