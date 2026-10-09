//! Explicit, bounded historical-text import and trusted provider-capture input.
//! This service performs no provider launch, resume, source filesystem read,
//! native execution or automatic context inclusion.
use crate::{
    execution::{self, CoreSession, ExecutionAuthority},
    service::{CoordinatorService, PROJECTION_KEY},
    Error, Result,
};
use codeswitch_storage::{
    BlobRef, BlobStore, CommitInventory, InventoryResource, NewEvent, ProjectionGuard, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
#[path = "project_history_types.rs"]
mod types;
pub use types::*;
#[path = "project_history_codec.rs"]
mod codec;
use codec::*;
#[path = "project_history_context.rs"]
mod context;
pub use context::RetrievedProjectHistory;
#[path = "project_history_blob_intent.rs"]
mod blob_intent;
#[path = "project_history_discovery.rs"]
mod discovery;

/// Original screened bytes from an explicit file preview. Data only; this is
/// neither a provider observation nor an execution/resource capability.
pub struct PreparedHistoryPreview {
    view: HistoryPreview,
    documents: Vec<Document>,
    core_instance: Uuid,
    core_generation: u64,
}
impl PreparedHistoryPreview {
    pub fn view(&self) -> HistoryPreview {
        self.view.clone()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    id: Uuid,
    file_name: String,
    blob: BlobRef,
    sections: Vec<Section>,
    origin: HistoryOrigin,
    container: HistoryContainer,
    prior_container: Option<HistoryContainer>,
    command_id: Uuid,
    revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Head {
    revision: u64,
    selection_revision: u64,
    project_id: Uuid,
    records: BTreeMap<Uuid, Record>,
    selection: Vec<HistoryPin>,
    mutation: HistoryMutationRequest,
    request_digest: String,
    result_ids: Vec<Uuid>,
    container: Option<HistoryContainer>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchEvent {
    conversation_id: Uuid,
    raw_hash: String,
    section_index: usize,
    section_hash: String,
    text: String,
}
struct Saved {
    head: Head,
    source: HistorySource,
    imported_at: String,
    events: Vec<codeswitch_storage::EventRecord>,
}

fn history_inventory(head: &Head, events: &[NewEvent]) -> Result<CommitInventory> {
    let mut inventory = CommitInventory::project(&head.project_id.to_string(), events.len());
    let resources = head
        .records
        .values()
        .map(|r| (r.blob.hash.clone(), InventoryResource::blob(&r.blob)))
        .collect::<BTreeMap<_, _>>();
    inventory.primary.resources = resources.values().cloned().collect();
    inventory.command.resources = inventory.primary.resources.clone();
    for (event, a) in events.iter().zip(&mut inventory.events) {
        if event.kind == "projectHistoryChanged" {
            a.resources = inventory.primary.resources.clone();
        } else {
            let hash = event
                .payload
                .get("rawHash")
                .and_then(|v| v.as_str())
                .ok_or_else(invalid)?;
            a.resources
                .push(resources.get(hash).cloned().ok_or_else(invalid)?);
        }
    }
    Ok(inventory)
}

impl HistoryMutationRequest {
    fn id(&self) -> Uuid {
        match self {
            Self::Import(r) => r.command_id,
            Self::SelectContext(r) => r.command_id,
        }
    }
    fn scope(&self) -> HistoryScope {
        match self {
            Self::Import(r) => HistoryScope {
                expected_project_id: r.expected_project_id,
                expected_project_revision: r.expected_project_revision,
            },
            Self::SelectContext(r) => HistoryScope {
                expected_project_id: r.expected_project_id,
                expected_project_revision: r.expected_project_revision,
            },
        }
    }
    fn expected(&self) -> u64 {
        match self {
            Self::Import(r) => r.expected_history_revision,
            Self::SelectContext(r) => r.expected_history_revision,
        }
    }
    fn operation(&self) -> HistoryOperation {
        match self {
            Self::Import(_) => HistoryOperation::Import,
            Self::SelectContext(_) => HistoryOperation::SelectContext,
        }
    }
}
impl CoordinatorService {
    pub fn preview_project_history(
        &self,
        session: &CoreSession,
        request: &HistoryPreviewRequest,
    ) -> Result<PreparedHistoryPreview> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let documents = decode(request)?;
        prepared_preview(session, request, documents)
    }
    /// A missing original preview can acknowledge an exact committed receipt,
    /// but cannot create a new import. Retries never reread an external source.
    pub fn import_project_history(
        &self,
        session: &CoreSession,
        request: &HistoryImportRequest,
        preview: Option<&PreparedHistoryPreview>,
        blobs: &BlobStore,
    ) -> Result<HistoryReceipt> {
        let mutation = HistoryMutationRequest::Import(request.clone());
        validate_mutation(&mutation)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let guards = selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let prior = read_head(&self.store, request.expected_project_id)?;
        if let Some(receipt) = duplicate(&self.store, prior.as_ref(), &mutation)? {
            return Ok(receipt);
        }
        check_revision(prior.as_ref(), request.expected_history_revision)?;
        let preview=preview.ok_or_else(||Error::InvalidState("Preview is unavailable. Check the saved outcome or explicitly preview the original file again".into()))?;
        if preview.core_instance != session.instance()
            || preview.core_generation != session.generation()
            || preview.view.project_id != request.expected_project_id
            || preview.view.project_revision != request.expected_project_revision
            || preview.view.preview_id != request.preview_id
            || preview.view.preview_digest != request.preview_digest
        {
            return Err(invalid());
        }
        let mut head = next_head(prior, mutation)?;
        head.container = Some(preview.view.container.clone());
        let mut new_docs = Vec::new();
        for id in &request.document_ids {
            let doc = preview
                .documents
                .iter()
                .find(|d| d.id == *id)
                .ok_or_else(invalid)?;
            let raw_hash = sha(doc.text.as_bytes());
            if let Some(record) = head.records.values().find(|r| r.blob.hash == raw_hash) {
                if !head.result_ids.contains(&record.id) {
                    head.result_ids.push(record.id);
                }
                continue;
            }
            if head.records.len() >= DOCS {
                return Err(limit());
            }
            let record = Record {
                id: *id,
                file_name: doc.file_name.clone(),
                blob: BlobRef {
                    hash: raw_hash,
                    size: doc.text.len() as u64,
                },
                sections: sections(&doc.text),
                origin: doc.origin.clone(),
                container: preview.view.container.clone(),
                prior_container: doc.prior_container.clone(),
                command_id: request.command_id,
                revision: head.revision,
            };
            head.result_ids.push(*id);
            head.records.insert(*id, record);
            new_docs.push(doc);
        }
        // Preserve exact expected references before physical publication. A
        // failed final history save cannot make these bytes look unreferenced.
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, head.project_id)?;
        let mut guards = guards;
        guards.push(lifecycle.projection_guard.clone());
        blob_intent::retain(self, session, &gate, &head, preview, &lifecycle, &guards)?;
        // Validate every selected document/cap before publishing any blob.
        for doc in &new_docs {
            let expected = &head.records[&doc.id].blob;
            if blobs.put(doc.text.as_bytes()).map_err(persist)? != *expected {
                return Err(invalid());
            }
        }
        let mut events = vec![NewEvent::new(
            domain(head.project_id),
            "projectHistoryChanged",
            json(&head)?,
        )];
        for doc in new_docs {
            for (i, s) in head.records[&doc.id].sections.iter().enumerate() {
                events.push(NewEvent::new(
                    head.project_id.to_string(),
                    "projectHistoryText",
                    json(&SearchEvent {
                        conversation_id: doc.id,
                        raw_hash: head.records[&doc.id].blob.hash.clone(),
                        section_index: i,
                        section_hash: s.hash.clone(),
                        text: doc.text[s.start..s.end].into(),
                    })?,
                ));
            }
        }
        let inventory = history_inventory(&head, &events)?;
        before_commit()?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(head.project_id),
                request.expected_history_revision,
                &command_key(head.project_id, request.command_id),
                &json(&head)?,
                &events,
                &[],
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        after_commit()?;
        Ok(receipt(
            &read_receipt(&self.store, head.project_id, request.command_id)?.ok_or_else(invalid)?,
            false,
        ))
    }
    pub fn select_project_history_context(
        &self,
        session: &CoreSession,
        request: &HistorySelectionRequest,
    ) -> Result<HistoryReceipt> {
        let mutation = HistoryMutationRequest::SelectContext(request.clone());
        validate_mutation(&mutation)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let guards = selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let prior = read_head(&self.store, request.expected_project_id)?;
        if let Some(receipt) = duplicate(&self.store, prior.as_ref(), &mutation)? {
            return Ok(receipt);
        }
        // Exact immutable receipt recovery above remains available. Fresh
        // selection must bind the current deletion fence to its publication.
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.store,
            request.expected_project_id,
        )?;
        let mut guards = guards;
        guards.push(lifecycle.projection_guard);
        check_revision(prior.as_ref(), request.expected_history_revision)?;
        if prior.as_ref().map_or(0, |s| s.head.selection_revision)
            != request.expected_selection_revision
        {
            return Err(invalid());
        }
        let mut head = next_head(prior, mutation)?;
        validate_pins(&head.records, &request.pins)?;
        head.selection = request.pins.clone();
        head.selection_revision = request
            .expected_selection_revision
            .checked_add(1)
            .ok_or_else(limit)?;
        head.result_ids = request
            .pins
            .iter()
            .map(|p| p.conversation_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let events = [NewEvent::new(
            domain(head.project_id),
            "projectHistoryChanged",
            json(&head)?,
        )];
        let inventory = history_inventory(&head, &events)?;
        before_commit()?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(head.project_id),
                request.expected_history_revision,
                &command_key(head.project_id, request.command_id),
                &json(&head)?,
                &events,
                &[],
                &guards,
                &inventory,
            )
            .map_err(persist)?;
        after_commit()?;
        Ok(receipt(
            &read_receipt(&self.store, head.project_id, request.command_id)?.ok_or_else(invalid)?,
            false,
        ))
    }
    pub fn get_project_history_receipt(
        &self,
        session: &CoreSession,
        request: &HistoryReceiptRequest,
    ) -> Result<Option<HistoryReceipt>> {
        validate_mutation(&request.mutation)?;
        if request.project_id != request.mutation.scope().expected_project_id {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        registered(self, session, request.project_id)?;
        let current = read_head(&self.store, request.project_id)?;
        duplicate(&self.store, current.as_ref(), &request.mutation)
    }
    pub fn get_project_history(
        &self,
        session: &CoreSession,
        request: &HistoryListRequest,
    ) -> Result<HistoryPage> {
        page(request.limit)?;
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let saved = read_head(&self.store, request.expected_project_id)?;
        let revision = saved.as_ref().map_or(0, |s| s.head.revision);
        if request
            .expected_history_revision
            .is_some_and(|r| r != revision)
            || (request.after != 0 && request.expected_history_revision.is_none())
        {
            return Err(invalid());
        }
        let total = saved.as_ref().map_or(0, |s| s.head.records.len());
        if request.after > total {
            return Err(invalid());
        }
        let mut items = vec![];
        if let Some(saved) = &saved {
            for r in saved
                .head
                .records
                .values()
                .skip(request.after)
                .take(request.limit)
            {
                items.push(conversation(&self.store, &saved.head, r)?);
            }
        }
        let next = request.after + items.len();
        Ok(HistoryPage {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            history_revision: revision,
            selection_revision: saved.as_ref().map_or(0, |s| s.head.selection_revision),
            items,
            selection: saved
                .as_ref()
                .map_or_else(Vec::new, |s| s.head.selection.clone()),
            total,
            next_after: (next < total).then_some(next),
            limits: limits(),
            execution_available: false,
        })
    }
    pub fn read_project_history(
        &self,
        session: &CoreSession,
        request: &HistoryReadRequest,
        blobs: &BlobStore,
    ) -> Result<HistoryReadView> {
        page(request.limit)?;
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let saved = read_head(&self.store, request.expected_project_id)?.ok_or_else(invalid)?;
        let r = saved
            .head
            .records
            .get(&request.conversation_id)
            .ok_or_else(invalid)?;
        if r.blob.hash != request.raw_hash || request.after > r.sections.len() {
            return Err(invalid());
        }
        let original = record_receipt(&self.store, &saved.head, r)?;
        let conversation = conversation_from(r, &original);
        let raw = raw(blobs, r)?;
        let sections = r
            .sections
            .iter()
            .enumerate()
            .skip(request.after)
            .take(request.limit)
            .map(|(i, s)| section(r, i, s, &raw, &original))
            .collect::<Result<Vec<_>>>()?;
        let next = (request.after + request.limit).min(r.sections.len());
        Ok(HistoryReadView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            history_revision: saved.head.revision,
            conversation,
            sections,
            next_after: (next < r.sections.len()).then_some(next),
            execution_available: false,
        })
    }
    pub fn search_project_history(
        &self,
        session: &CoreSession,
        request: &HistorySearchRequest,
    ) -> Result<HistorySearchView> {
        page(request.limit)?;
        if request.query.len() > 1000 {
            return Err(limit());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let saved = read_head(&self.store, request.expected_project_id)?;
        let events = self
            .store
            .search_kind(
                &request.expected_project_id.to_string(),
                "projectHistoryText",
                &request.query,
                request.limit + 1,
            )
            .map_err(persist)?;
        let has_more = events.len() > request.limit;
        let mut hits = vec![];
        for event in events.into_iter().take(request.limit) {
            let e: SearchEvent =
                serde_json::from_value(event.payload.clone()).map_err(|_| invalid())?;
            let head = &saved.as_ref().ok_or_else(invalid)?.head;
            let r = head.records.get(&e.conversation_id).ok_or_else(invalid)?;
            let original = record_receipt(&self.store, head, r)?;
            let expected = original
                .events
                .iter()
                .find(|old| old.id == event.id)
                .ok_or_else(invalid)?;
            if json(expected)? != json(&event)? {
                return Err(invalid());
            }
            let s = r.sections.get(e.section_index).ok_or_else(invalid)?;
            if e.raw_hash != r.blob.hash
                || e.section_hash != s.hash
                || sha(e.text.as_bytes()) != s.hash
                || e.text.len() != s.end - s.start
            {
                return Err(invalid());
            }
            hits.push(HistorySearchHit {
                conversation: conversation_from(r, &original),
                pin: pin(r, e.section_index, s),
                excerpt: excerpt(&e.text),
            });
        }
        Ok(HistorySearchView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            history_revision: saved.as_ref().map_or(0, |s| s.head.revision),
            hits,
            has_more,
            execution_available: false,
        })
    }
    pub fn export_project_history(
        &self,
        session: &CoreSession,
        request: &HistoryExportRequest,
        blobs: &BlobStore,
    ) -> Result<HistoryExportView> {
        if request.records.is_empty()
            || request.records.len() > DOCS
            || request
                .records
                .iter()
                .map(|p| p.conversation_id)
                .collect::<BTreeSet<_>>()
                .len()
                != request.records.len()
        {
            return Err(invalid());
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        active_selected(
            self,
            session,
            request.expected_project_id,
            request.expected_project_revision,
        )?;
        let saved = read_head(&self.store, request.expected_project_id)?.ok_or_else(invalid)?;
        let mut documents = vec![];
        let mut raw_bytes = 0usize;
        for p in &request.records {
            let r = saved
                .head
                .records
                .get(&p.conversation_id)
                .ok_or_else(invalid)?;
            record_receipt(&self.store, &saved.head, r)?;
            if r.blob.hash != p.raw_hash {
                return Err(invalid());
            }
            raw_bytes = raw_bytes
                .checked_add(r.blob.size as usize)
                .ok_or_else(limit)?;
            if raw_bytes > RAW {
                return Err(limit());
            }
            documents.push(PortableDocument {
                file_name: r.file_name.clone(),
                raw_hash: r.blob.hash.clone(),
                text: raw(blobs, r)?,
                origin: r.origin.clone(),
                container: r.container.clone(),
            });
        }
        let document_count = documents.len();
        let content = serde_json::to_string(&Portable {
            format: FORMAT.into(),
            documents,
        })
        .map_err(persist)?;
        if content.len() > INPUT {
            return Err(limit());
        }
        codeswitch_storage::screen_bytes(content.as_bytes()).map_err(|_| invalid())?;
        Ok(HistoryExportView {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            history_revision: saved.head.revision,
            file_name: "selected-history.codeswitchos.json".into(),
            format: FORMAT.into(),
            content_hash: sha(content.as_bytes()),
            content,
            document_count,
            raw_bytes,
            execution_available: false,
        })
    }
}
fn prepared_preview(
    session: &CoreSession,
    request: &HistoryPreviewRequest,
    documents: Vec<Document>,
) -> Result<PreparedHistoryPreview> {
    let list = documents
        .iter()
        .map(|d| HistoryPreviewDocument {
            document_id: d.id,
            file_name: d.file_name.clone(),
            raw_hash: sha(d.text.as_bytes()),
            raw_bytes: d.text.len(),
            section_count: sections(&d.text).len(),
            excerpt: excerpt(&d.text),
            origin: d.origin.clone(),
            prior_container: d.prior_container.clone(),
        })
        .collect::<Vec<_>>();
    let preview_id = Uuid::new_v4();
    let preview_digest = digest(&(
        session.instance(),
        session.generation(),
        request.expected_project_id,
        request.expected_project_revision,
        preview_id,
        request.format,
        &request.file_name,
        sha(request.content.as_bytes()),
        &list,
    ))?;
    Ok(PreparedHistoryPreview {
        view: HistoryPreview {
            project_id: request.expected_project_id,
            project_revision: request.expected_project_revision,
            preview_id,
            preview_digest,
            container: HistoryContainer {
                source_format: request.format,
                file_name: request.file_name.clone(),
                source_hash: sha(request.content.as_bytes()),
            },
            documents: list,
            total_bytes: documents.iter().map(|d| d.text.len()).sum(),
            limits: limits(),
            import_label: HistoryImportLabel::ImportedReadOnly,
            persistence_available: true,
            execution_available: false,
        },
        documents,
        core_instance: session.instance(),
        core_generation: session.generation(),
    })
}

fn key(project: Uuid) -> String {
    format!("project.history.v1.{project}")
}
fn domain(project: Uuid) -> String {
    format!("project-history:{project}")
}
fn prefix(project: Uuid) -> String {
    format!("project-history:{project}:")
}
fn command_key(project: Uuid, id: Uuid) -> String {
    format!("{}{id}", prefix(project))
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn digest(v: &impl Serialize) -> Result<String> {
    Ok(sha(&serde_json::to_vec(v).map_err(persist)?))
}
fn json(v: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(persist)
}
fn invalid() -> Error {
    Error::InvalidInput(
        "History identity, scope, content or saved evidence is invalid; refresh before retrying"
            .into(),
    )
}
fn limit() -> Error {
    Error::InvalidInput(
        "The bounded project history limit was reached; no records were discarded".into(),
    )
}
fn persist(e: impl std::fmt::Display) -> Error {
    Error::Persistence(e.to_string())
}
fn page(n: usize) -> Result<()> {
    if n == 0 || n > PAGE {
        Err(limit())
    } else {
        Ok(())
    }
}
fn registered(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
) -> Result<Vec<ProjectionGuard>> {
    let core = ExecutionAuthority::new(&service.store).snapshot()?;
    if project.is_nil()
        || core.core_instance != Some(session.instance())
        || core.core_generation != session.generation()
    {
        return Err(invalid());
    }
    if !service
        .project_catalog(session)?
        .projects
        .iter()
        .any(|p| p.id == project.to_string())
    {
        return Err(invalid());
    }
    Ok(vec![ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: core.revision,
    }])
}
fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    revision: u64,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = registered(service, session, project)?;
    let c = service.project_catalog(session)?;
    if c.selected_project_id != Some(project) || c.project_revision != revision {
        return Err(invalid());
    }
    guards.push(ProjectionGuard {
        key: PROJECTION_KEY.into(),
        expected_revision: revision,
    });
    Ok(guards)
}
/// Fresh content access only. Call while retaining the Store dispatch guard;
/// any later publisher must retain these exact guards. Receipt recovery uses
/// selected/registered directly and cannot reopen content access by itself.
fn active_selected(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    revision: u64,
) -> Result<Vec<ProjectionGuard>> {
    let mut guards = selected(service, session, project, revision)?;
    guards.push(
        crate::project_lifecycle::active_project_fence(&service.store, project)?.projection_guard,
    );
    Ok(guards)
}

fn validate_mutation(m: &HistoryMutationRequest) -> Result<()> {
    let scope = m.scope();
    if m.id().is_nil()
        || scope.expected_project_id.is_nil()
        || scope.expected_project_revision == 0
        || scope.expected_project_revision > i64::MAX as u64
        || m.expected() >= MAX_REVISION
    {
        return Err(invalid());
    }
    match m {
        HistoryMutationRequest::Import(r) => {
            if r.preview_id.is_nil()
                || !hash(&r.preview_digest)
                || r.document_ids.is_empty()
                || r.document_ids.len() > DOCS
                || r.document_ids.iter().any(Uuid::is_nil)
                || r.document_ids.iter().collect::<BTreeSet<_>>().len() != r.document_ids.len()
            {
                return Err(invalid());
            }
        }
        HistoryMutationRequest::SelectContext(r) => {
            if r.expected_selection_revision > m.expected() || r.pins.len() > PAGE {
                return Err(invalid());
            }
            for p in &r.pins {
                if p.conversation_id.is_nil()
                    || !hash(&p.raw_hash)
                    || !hash(&p.section_hash)
                    || p.section_index > RAW / SECTION
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}
fn validate_pins(records: &BTreeMap<Uuid, Record>, pins: &[HistoryPin]) -> Result<()> {
    if pins.len() > PAGE {
        return Err(limit());
    }
    let mut seen = BTreeSet::new();
    let mut bytes = 0usize;
    for p in pins {
        let r = records.get(&p.conversation_id).ok_or_else(invalid)?;
        let s = r.sections.get(p.section_index).ok_or_else(invalid)?;
        if !seen.insert((p.conversation_id, p.section_index))
            || p.raw_hash != r.blob.hash
            || p.section_hash != s.hash
        {
            return Err(invalid());
        }
        bytes = bytes.checked_add(s.end - s.start).ok_or_else(limit)?;
    }
    if bytes > PAGE * SECTION {
        return Err(limit());
    }
    Ok(())
}
fn validate_head(h: &Head) -> Result<()> {
    validate_mutation(&h.mutation)?;
    if h.project_id != h.mutation.scope().expected_project_id
        || h.revision != h.mutation.expected().checked_add(1).ok_or_else(invalid)?
        || h.revision == 0
        || h.revision > MAX_REVISION
        || h.selection_revision > h.revision
        || h.records.len() > DOCS
        || h.request_digest != digest(&h.mutation)?
        || h.result_ids.len() > DOCS
        || h.result_ids.iter().collect::<BTreeSet<_>>().len() != h.result_ids.len()
        || h.result_ids.iter().any(|id| !h.records.contains_key(id))
    {
        return Err(invalid());
    }
    let mut hashes = BTreeSet::new();
    for (id, r) in &h.records {
        name(&r.file_name)?;
        origin(&r.origin)?;
        discovery::validate_text_binding(&r.origin, &r.blob.hash)?;
        container(&r.container)?;
        if let Some(c) = &r.prior_container {
            container(c)?;
        }
        if id.is_nil()
            || r.id != *id
            || r.command_id.is_nil()
            || r.revision == 0
            || r.revision > h.revision
            || !hash(&r.blob.hash)
            || !hashes.insert(&r.blob.hash)
            || r.blob.size == 0
            || r.blob.size > RAW as u64
            || r.sections.is_empty()
            || r.sections.len() > RAW / SECTION + 1
        {
            return Err(invalid());
        }
        let mut previous = 0;
        for s in &r.sections {
            if s.start != previous
                || s.end <= s.start
                || s.end - s.start > SECTION
                || s.end > r.blob.size as usize
                || !hash(&s.hash)
            {
                return Err(invalid());
            }
            previous = s.end;
        }
        if previous != r.blob.size as usize {
            return Err(invalid());
        }
    }
    match (&h.mutation, &h.container) {
        (HistoryMutationRequest::Import(_), Some(c)) => container(c)?,
        (HistoryMutationRequest::SelectContext(_), None) => {}
        _ => return Err(invalid()),
    }
    validate_pins(&h.records, &h.selection)?;
    if let HistoryMutationRequest::SelectContext(r) = &h.mutation {
        if h.selection != r.pins
            || h.selection_revision
                != r.expected_selection_revision
                    .checked_add(1)
                    .ok_or_else(invalid)?
        {
            return Err(invalid());
        }
    }
    Ok(())
}
fn check_revision(prior: Option<&Saved>, expected: u64) -> Result<()> {
    let actual = prior.map_or(0, |s| s.head.revision);
    if actual != expected {
        return Err(Error::StaleRevision { expected, actual });
    }
    if actual >= MAX_REVISION {
        return Err(limit());
    }
    Ok(())
}
fn next_head(prior: Option<Saved>, mutation: HistoryMutationRequest) -> Result<Head> {
    let project_id = mutation.scope().expected_project_id;
    let (records, selection, selection_revision) = prior.map_or_else(
        || (BTreeMap::new(), vec![], 0),
        |s| (s.head.records, s.head.selection, s.head.selection_revision),
    );
    Ok(Head {
        revision: mutation.expected().checked_add(1).ok_or_else(limit)?,
        selection_revision,
        project_id,
        records,
        selection,
        request_digest: digest(&mutation)?,
        mutation,
        result_ids: vec![],
        container: None,
    })
}

fn read_head(store: &Store, project: Uuid) -> Result<Option<Saved>> {
    let projection = store.load_projection(&key(project)).map_err(persist)?;
    #[cfg(test)]
    let projection = tests::projection_read(store, project, projection)?;
    let latest = store.latest_command_id(&key(project)).map_err(persist)?;
    let Some(projection) = projection else {
        if latest.is_some()
            || !store
                .command_ids_with_prefix(&prefix(project), 1)
                .map_err(persist)?
                .is_empty()
            || !store
                .replay(&domain(project), 0, 1)
                .map_err(persist)?
                .is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    };
    let h: Head = serde_json::from_value(projection.value.clone()).map_err(|_| invalid())?;
    validate_head(&h)?;
    if h.project_id != project
        || projection.revision != h.revision
        || latest.as_deref() != Some(command_key(project, h.mutation.id()).as_str())
    {
        return Err(invalid());
    }
    let saved = read_receipt(store, project, h.mutation.id())?.ok_or_else(invalid)?;
    if json(&saved.head)? != projection.value
        || !store
            .replay(&domain(project), saved.source.event_sequence, 1)
            .map_err(persist)?
            .is_empty()
    {
        return Err(invalid());
    }
    Ok(Some(saved))
}

fn read_receipt(store: &Store, project: Uuid, id: Uuid) -> Result<Option<Saved>> {
    if id.is_nil() {
        return Err(invalid());
    }
    let command_id = command_key(project, id);
    let Some(e) = store
        .load_command_evidence(&key(project), &command_id)
        .map_err(persist)?
    else {
        return Ok(None);
    };
    let h: Head = serde_json::from_value(e.projection.clone()).map_err(|_| invalid())?;
    validate_head(&h)?;
    let first = e.events.first().ok_or_else(invalid)?;
    if h.project_id != project
        || h.mutation.id() != id
        || e.result.revision != h.revision
        || e.result.duplicate
        || first.project_id != domain(project)
        || first.kind != "projectHistoryChanged"
        || first.payload != e.projection
    {
        return Err(invalid());
    }
    let new = h
        .records
        .values()
        .filter(|r| r.command_id == id)
        .collect::<Vec<_>>();
    let expected_count = 1 + new.iter().map(|r| r.sections.len()).sum::<usize>();
    if e.events.len() != expected_count
        || e.events.len() > 193
        || new
            .iter()
            .any(|r| r.revision != h.revision || Some(&r.container) != h.container.as_ref())
    {
        return Err(invalid());
    }
    if matches!(h.mutation, HistoryMutationRequest::SelectContext(_)) && !new.is_empty() {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    let mut total = 0usize;
    for event in e.events.iter().skip(1) {
        let text: SearchEvent =
            serde_json::from_value(event.payload.clone()).map_err(|_| invalid())?;
        let r = h.records.get(&text.conversation_id).ok_or_else(invalid)?;
        let s = r.sections.get(text.section_index).ok_or_else(invalid)?;
        if r.command_id != id
            || event.project_id != project.to_string()
            || event.kind != "projectHistoryText"
            || !seen.insert((r.id, text.section_index))
            || text.raw_hash != r.blob.hash
            || text.section_hash != s.hash
            || sha(text.text.as_bytes()) != s.hash
            || text.text.len() != s.end - s.start
        {
            return Err(invalid());
        }
        codec::text(&text.text)?;
        total = total.checked_add(text.text.len()).ok_or_else(limit)?;
    }
    if total > RAW {
        return Err(invalid());
    }
    let source = HistorySource {
        command_id,
        event_id: first.id.clone(),
        event_sequence: first.sequence,
        revision: h.revision,
    };
    let imported_at = first.recorded_at.clone();
    Ok(Some(Saved {
        head: h,
        source,
        imported_at,
        events: e.events,
    }))
}
fn duplicate(
    store: &Store,
    current: Option<&Saved>,
    mutation: &HistoryMutationRequest,
) -> Result<Option<HistoryReceipt>> {
    let Some(head) = current.map(|s| &s.head) else {
        return Ok(None);
    };
    let Some(saved) = read_receipt(store, head.project_id, mutation.id())? else {
        return Ok(None);
    };
    if saved.head.mutation != *mutation
        || saved.head.request_digest != digest(mutation)?
        || saved.head.revision > head.revision
    {
        return Err(invalid());
    }
    Ok(Some(receipt(&saved, true)))
}

fn receipt(s: &Saved, duplicate: bool) -> HistoryReceipt {
    HistoryReceipt {
        project_id: s.head.project_id,
        command_id: s.head.mutation.id(),
        request_digest: s.head.request_digest.clone(),
        history_revision: s.head.revision,
        selection_revision: s.head.selection_revision,
        operation: s.head.mutation.operation(),
        conversation_ids: s.head.result_ids.clone(),
        source: s.source.clone(),
        container: s.head.container.clone(),
        duplicate,
        execution_available: false,
    }
}
fn record_receipt(store: &Store, head: &Head, r: &Record) -> Result<Saved> {
    let saved = read_receipt(store, head.project_id, r.command_id)?.ok_or_else(invalid)?;
    if saved.head.revision != r.revision
        || saved.head.records.get(&r.id) != Some(r)
        || !matches!(saved.head.mutation, HistoryMutationRequest::Import(_))
        || !saved.head.result_ids.contains(&r.id)
    {
        return Err(invalid());
    }
    Ok(saved)
}
fn conversation(store: &Store, head: &Head, r: &Record) -> Result<HistoryConversation> {
    Ok(conversation_from(r, &record_receipt(store, head, r)?))
}
fn conversation_from(r: &Record, s: &Saved) -> HistoryConversation {
    HistoryConversation {
        conversation_id: r.id,
        file_name: r.file_name.clone(),
        raw_hash: r.blob.hash.clone(),
        raw_bytes: r.blob.size as usize,
        section_count: r.sections.len(),
        origin: r.origin.clone(),
        container: r.container.clone(),
        prior_container: r.prior_container.clone(),
        imported_at: s.imported_at.clone(),
        source: s.source.clone(),
        import_label: HistoryImportLabel::ImportedReadOnly,
    }
}
fn raw(blobs: &BlobStore, r: &Record) -> Result<String> {
    let bytes = blobs.get(&r.blob).map_err(persist)?;
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    codec::text(&text)?;
    if sections(&text) != r.sections {
        return Err(invalid());
    }
    Ok(text)
}
fn pin(r: &Record, i: usize, s: &Section) -> HistoryPin {
    HistoryPin {
        conversation_id: r.id,
        raw_hash: r.blob.hash.clone(),
        section_index: i,
        section_hash: s.hash.clone(),
    }
}
fn section_event<'a>(
    saved: &'a Saved,
    r: &Record,
    i: usize,
) -> Result<&'a codeswitch_storage::EventRecord> {
    saved
        .events
        .iter()
        .skip(1)
        .find(|e| {
            e.payload["conversationId"] == r.id.to_string()
                && e.payload["sectionIndex"].as_u64() == Some(i as u64)
        })
        .ok_or_else(invalid)
}
fn section(r: &Record, i: usize, s: &Section, raw: &str, saved: &Saved) -> Result<HistorySection> {
    Ok(HistorySection {
        pin: pin(r, i, s),
        event_id: section_event(saved, r, i)?.id.clone(),
        byte_start: s.start,
        byte_end: s.end,
        text: raw[s.start..s.end].to_owned(),
    })
}
fn before_commit() -> Result<()> {
    #[cfg(test)]
    tests::before_commit()?;
    Ok(())
}
fn after_commit() -> Result<()> {
    #[cfg(test)]
    tests::after_commit()?;
    Ok(())
}
#[cfg(test)]
#[path = "project_history_tests.rs"]
mod tests;

#[path = "project_history_learning.rs"]
pub(crate) mod learning;
