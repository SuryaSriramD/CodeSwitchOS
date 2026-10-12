//! First consumable paged census lane. Source facts alone never authorize old
//! backfill, body publication, activation, cleanup or removal of a lifetime cap.
use super::*;
#[path = "ordinary_archive_census_adapters.rs"]
mod adapters;
#[path = "ordinary_archive_census_event_relations.rs"]
mod event_relations;
#[path = "ordinary_archive_census_files.rs"]
mod files;
#[path = "ordinary_archive_census_originals.rs"]
mod originals;
#[path = "ordinary_archive_census_pages.rs"]
mod pages;
#[path = "ordinary_archive_census_physical.rs"]
mod physical;
#[path = "ordinary_archive_census_projection_resources.rs"]
mod projection_resources;
#[path = "ordinary_archive_census_proof.rs"]
mod proof;
#[path = "ordinary_archive_census_recovery.rs"]
mod recovery;
#[path = "ordinary_archive_census_requests.rs"]
mod requests;
#[path = "ordinary_archive_census_search.rs"]
mod search;
#[path = "ordinary_archive_census_source.rs"]
mod source;
#[path = "ordinary_archive_census_surfaces.rs"]
mod surfaces;
use pages::{Cursor, Manifest, Recipe, Record};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveSourceCensusPhase {
    IntentPending,
    CollectingSources,
    SourceFactsCollected,
    CollectingOriginals,
    OriginalChainCollected,
    CollectingCommandSurfaces,
    CommandSurfacesCollected,
    CollectingEventRelations,
    EventRelationsCollected,
    CollectingProjectionResources,
    ProjectionResourcesCollected,
    CollectingSearchRelations,
    SearchRelationsCollected,
    CollectingRequestRelations,
    RequestRelationsCollected,
    CollectingPhysicalEntries,
    PhysicalEntriesCollected,
    Revalidating,
    Interrupted,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveSourceCensusProgress {
    pub project_id: Uuid,
    pub epoch: Uuid,
    pub run_id: Uuid,
    pub manifest_digest: String,
    pub revision: u64,
    pub pages: u64,
    pub facts: u64,
    pub sources: u64,
    pub originals: u64,
    pub original_pages: u64,
    pub command_surface_rows: u64,
    pub command_surface_blockers: u64,
    pub deferred_inventory_rows: u64,
    pub event_relation_rows: u64,
    pub event_relation_blockers: u64,
    pub deferred_event_inventory_rows: u64,
    pub search_relation_rows: u64,
    pub search_relation_blockers: u64,
    pub request_relation_nodes: u64,
    pub request_relation_leaves: u64,
    pub request_relation_blockers: u64,
    pub projection_resource_rows: u64,
    pub projection_resource_blockers: u64,
    pub deferred_projection_rows: u64,
    pub physical_reference_format: Option<u32>,
    pub physical_references: u64,
    pub physical_authenticated_blobs: u64,
    pub physical_reference_blockers: u64,
    pub physical_entries: u64,
    pub authenticated_physical_entries: u64,
    pub unattributed_physical_entries: u64,
    pub physical_owner_facts: u64,
    pub phase: ArchiveSourceCensusPhase,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveSourceCensusStep {
    pub progress: ArchiveSourceCensusProgress,
    pub recovered: bool,
}
/// Actual original operation. No Clone/Deserialize, portable cursor or promise
/// that a newly opened connection represents the old connection's snapshot.
pub struct ArchiveSourceCensusRun {
    instance: Uuid,
    stamp: (u64, u64),
    manifest: Manifest,
    record: Option<Record>,
    pending: Option<Recipe>,
    attempted: bool,
    source: Option<source::CachedSource>,
    cold: Option<recovery::Cold>,
    files: Option<crate::blobs::inventory::Inventory>,
    progress: ArchiveSourceCensusProgress,
}
impl ArchiveSourceCensusRun {
    pub fn progress(&self) -> &ArchiveSourceCensusProgress {
        &self.progress
    }
    fn view(&self, recovered: bool) -> ArchiveSourceCensusStep {
        ArchiveSourceCensusStep {
            progress: self.progress.clone(),
            recovered,
        }
    }
    fn accept(&mut self, record: Record) {
        self.progress.revision = record.revision;
        self.progress.pages = record.cursor.page_count;
        self.progress.facts = record.cursor.item_count;
        self.progress.sources = record.cursor.observed_sources;
        self.progress.originals = record.originals.as_ref().map_or(0, originals::Stage::count);
        self.progress.original_pages = record
            .originals
            .as_ref()
            .map_or(0, originals::Stage::page_count);
        self.progress.command_surface_rows =
            record.surfaces.as_ref().map_or(0, surfaces::Stage::count);
        self.progress.command_surface_blockers = record
            .surfaces
            .as_ref()
            .map_or(0, surfaces::Stage::blockers);
        self.progress.deferred_inventory_rows = record
            .surfaces
            .as_ref()
            .map_or(0, surfaces::Stage::deferred);
        self.progress.event_relation_rows = record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::count);
        self.progress.event_relation_blockers = record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::blockers);
        self.progress.deferred_event_inventory_rows = record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::deferred);
        self.progress.search_relation_rows = record.search.as_ref().map_or(0, search::Stage::count);
        self.progress.search_relation_blockers =
            record.search.as_ref().map_or(0, search::Stage::blockers);
        self.progress.projection_resource_rows = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::count);
        self.progress.projection_resource_blockers = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::blockers);
        self.progress.deferred_projection_rows = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::deferred);
        self.progress.physical_reference_format = record
            .projection_resources
            .as_ref()
            .and_then(projection_resources::Stage::physical_format);
        self.progress.physical_references = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_references);
        self.progress.physical_authenticated_blobs = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_authenticated);
        self.progress.physical_reference_blockers = record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_blockers);
        self.progress.request_relation_nodes =
            record.requests.as_ref().map_or(0, requests::Stage::count);
        self.progress.request_relation_leaves =
            record.requests.as_ref().map_or(0, requests::Stage::leaves);
        self.progress.request_relation_blockers = record
            .requests
            .as_ref()
            .map_or(0, requests::Stage::blockers);
        self.progress.physical_entries = record.files.as_ref().map_or(0, files::Stage::entries);
        self.progress.authenticated_physical_entries =
            record.files.as_ref().map_or(0, files::Stage::authenticated);
        self.progress.unattributed_physical_entries =
            record.files.as_ref().map_or(0, files::Stage::unattributed);
        self.progress.physical_owner_facts =
            record.files.as_ref().map_or(0, files::Stage::owner_facts);
        if self.progress.phase != ArchiveSourceCensusPhase::Interrupted {
            self.progress.phase = if let Some(stage) = &record.files {
                if stage.complete() {
                    ArchiveSourceCensusPhase::PhysicalEntriesCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingPhysicalEntries
                }
            } else if let Some(stage) = &record.requests {
                if stage.complete() {
                    ArchiveSourceCensusPhase::RequestRelationsCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingRequestRelations
                }
            } else if let Some(stage) = &record.search {
                if stage.complete() {
                    ArchiveSourceCensusPhase::SearchRelationsCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingSearchRelations
                }
            } else if let Some(stage) = &record.projection_resources {
                if stage.complete() {
                    ArchiveSourceCensusPhase::ProjectionResourcesCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingProjectionResources
                }
            } else if let Some(stage) = &record.event_relations {
                if stage.complete() {
                    ArchiveSourceCensusPhase::EventRelationsCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingEventRelations
                }
            } else if let Some(stage) = &record.surfaces {
                if stage.complete() {
                    ArchiveSourceCensusPhase::CommandSurfacesCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingCommandSurfaces
                }
            } else if let Some(stage) = &record.originals {
                if stage.count() == stage.terminal_sequence() {
                    ArchiveSourceCensusPhase::OriginalChainCollected
                } else {
                    ArchiveSourceCensusPhase::CollectingOriginals
                }
            } else if record.cursor.next(&self.manifest).is_none() {
                ArchiveSourceCensusPhase::SourceFactsCollected
            } else {
                ArchiveSourceCensusPhase::CollectingSources
            };
        }
        if record.cursor.ordinal == 0 {
            self.source = None;
        }
        self.record = Some(record);
        self.pending = None;
        self.attempted = false;
    }
}
fn progress(m: &Manifest, phase: ArchiveSourceCensusPhase) -> Result<ArchiveSourceCensusProgress> {
    Ok(ArchiveSourceCensusProgress {
        project_id: m.project,
        epoch: m.epoch,
        run_id: m.run,
        manifest_digest: m.freeze.manifest.digest()?,
        revision: 0,
        pages: 0,
        facts: 0,
        sources: 0,
        originals: 0,
        original_pages: 0,
        command_surface_rows: 0,
        command_surface_blockers: 0,
        deferred_inventory_rows: 0,
        event_relation_rows: 0,
        event_relation_blockers: 0,
        deferred_event_inventory_rows: 0,
        projection_resource_rows: 0,
        projection_resource_blockers: 0,
        deferred_projection_rows: 0,
        physical_reference_format: None,
        physical_references: 0,
        physical_authenticated_blobs: 0,
        physical_reference_blockers: 0,
        physical_entries: 0,
        authenticated_physical_entries: 0,
        unattributed_physical_entries: 0,
        physical_owner_facts: 0,
        search_relation_rows: 0,
        search_relation_blockers: 0,
        request_relation_nodes: 0,
        request_relation_leaves: 0,
        request_relation_blockers: 0,
        phase,
    })
}
fn next_record(
    run: &ArchiveSourceCensusRun,
    cursor: Cursor,
    page: Option<pages::Page>,
) -> Result<Record> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    Ok(Record {
        format: old.format,
        manifest: run.manifest.clone(),
        publication: Uuid::new_v4(),
        revision: old.revision.checked_add(1).ok_or(Error::InvalidInput)?,
        previous_command: Some(old.command()),
        cursor,
        page,
        originals: run.record.as_ref().and_then(|v| v.originals.clone()),
        original_page: None,
        surfaces: run.record.as_ref().and_then(|v| v.surfaces.clone()),
        surface_page: None,
        event_relations: run.record.as_ref().and_then(|v| v.event_relations.clone()),
        event_page: None,
        projection_resources: run
            .record
            .as_ref()
            .and_then(|v| v.projection_resources.clone()),
        projection_page: None,
        search: run.record.as_ref().and_then(|v| v.search.clone()),
        search_page: None,
        requests: run.record.as_ref().and_then(|v| v.requests.clone()),
        request_page: None,
        resume: None,
        files: old.files.clone(),
        file_page: None,
    })
}
fn first_command(c: &Connection, name: &str, b: &mut proof::Budget) -> Result<String> {
    b.add(512)?;
    let mut q=c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=1 ORDER BY command_id LIMIT 2")?;
    let values = q
        .query_map([name], |r| text(r, 0, 256))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if values.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    Ok(values[0].clone())
}
impl Store {
    /// A new native owner selects an existing frozen source universe. This
    /// method writes nothing; the first step publishes the retained run intent.
    pub fn open_archive_source_census(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
    ) -> Result<ArchiveSourceCensusRun> {
        self.dispatch_gate.validate(dispatch)?;
        if project.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut b = proof::Budget::new();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let before = proof::stamp(&tx)?;
        let manifest = proof::boundary(&tx, &self.key, project, Uuid::new_v4(), &mut b)?;
        let record = Record {
            format: 2,
            manifest: manifest.clone(),
            publication: Uuid::new_v4(),
            revision: 1,
            previous_command: None,
            cursor: pages::initial(&manifest)?,
            page: None,
            originals: None,
            original_page: None,
            surfaces: None,
            surface_page: None,
            event_relations: None,
            event_page: None,
            projection_resources: None,
            projection_page: None,
            search: None,
            search_page: None,
            requests: None,
            request_page: None,
            resume: None,
            files: None,
            file_page: None,
        };
        let pending = Recipe::new(record)?;
        b.add(0)?;
        tx.commit()?;
        if proof::stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(ArchiveSourceCensusRun {
            instance: self.archive_instance,
            stamp: before,
            progress: progress(&manifest, ArchiveSourceCensusPhase::IntentPending)?,
            manifest,
            record: None,
            pending: Some(pending),
            attempted: false,
            source: None,
            cold: None,
            files: None,
        })
    }
    /// Exact persisted originals are historical observations. Inspection alone
    /// never resumes work; the separate retained recovery owner revalidates all
    /// supported visited source pages before census-only continuation.
    pub fn inspect_archive_source_census(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        epoch: Uuid,
        run: Uuid,
    ) -> Result<ArchiveSourceCensusProgress> {
        self.dispatch_gate.validate(dispatch)?;
        if project.is_nil() || epoch.is_nil() || run.is_nil() {
            return Err(Error::InvalidInput);
        }
        let name = format!("ordinary.archive.v1.census-run.{epoch}.{run}");
        let mut b = proof::Budget::new();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let first = first_command(&tx, &name, &mut b)?;
        let original = proof::record(&tx, &self.key, &name, &first, &mut b)?;
        let latest = proof::head(&tx, &self.key, &name, &mut b)?.ok_or(Error::IntegrityFailed)?;
        let current = proof::record(&tx, &self.key, &name, &latest.command_id, &mut b)?;
        let m = &original.record.manifest;
        if m.project != project || m.epoch != epoch || m.run != run || current.record.manifest != *m
        {
            return Err(Error::IntegrityFailed);
        }
        let mut result = progress(m, ArchiveSourceCensusPhase::Revalidating)?;
        result.revision = current.record.revision;
        result.pages = current.record.cursor.page_count;
        result.facts = current.record.cursor.item_count;
        result.sources = current.record.cursor.observed_sources;
        result.originals = current
            .record
            .originals
            .as_ref()
            .map_or(0, originals::Stage::count);
        result.original_pages = current
            .record
            .originals
            .as_ref()
            .map_or(0, originals::Stage::page_count);
        result.command_surface_rows = current
            .record
            .surfaces
            .as_ref()
            .map_or(0, surfaces::Stage::count);
        result.command_surface_blockers = current
            .record
            .surfaces
            .as_ref()
            .map_or(0, surfaces::Stage::blockers);
        result.deferred_inventory_rows = current
            .record
            .surfaces
            .as_ref()
            .map_or(0, surfaces::Stage::deferred);
        result.event_relation_rows = current
            .record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::count);
        result.event_relation_blockers = current
            .record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::blockers);
        result.deferred_event_inventory_rows = current
            .record
            .event_relations
            .as_ref()
            .map_or(0, event_relations::Stage::deferred);
        result.projection_resource_rows = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::count);
        result.projection_resource_blockers = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::blockers);
        result.deferred_projection_rows = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::deferred);
        result.search_relation_rows = current
            .record
            .search
            .as_ref()
            .map_or(0, search::Stage::count);
        result.search_relation_blockers = current
            .record
            .search
            .as_ref()
            .map_or(0, search::Stage::blockers);
        result.physical_reference_format = current
            .record
            .projection_resources
            .as_ref()
            .and_then(projection_resources::Stage::physical_format);
        result.physical_references = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_references);
        result.physical_authenticated_blobs = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_authenticated);
        result.physical_reference_blockers = current
            .record
            .projection_resources
            .as_ref()
            .map_or(0, projection_resources::Stage::physical_blockers);
        result.physical_entries = current
            .record
            .files
            .as_ref()
            .map_or(0, files::Stage::entries);
        result.authenticated_physical_entries = current
            .record
            .files
            .as_ref()
            .map_or(0, files::Stage::authenticated);
        result.unattributed_physical_entries = current
            .record
            .files
            .as_ref()
            .map_or(0, files::Stage::unattributed);
        result.physical_owner_facts = current
            .record
            .files
            .as_ref()
            .map_or(0, files::Stage::owner_facts);
        result.request_relation_nodes = current
            .record
            .requests
            .as_ref()
            .map_or(0, requests::Stage::count);
        result.request_relation_leaves = current
            .record
            .requests
            .as_ref()
            .map_or(0, requests::Stage::leaves);
        result.request_relation_blockers = current
            .record
            .requests
            .as_ref()
            .map_or(0, requests::Stage::blockers);
        b.add(0)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn step_archive_source_census(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
    ) -> Result<ArchiveSourceCensusStep> {
        self.step_source_census_with_blobs_observed(dispatch, run, None, |_| Ok(()))
    }
    /// Continue the original census with the coordinator's retained blob store.
    /// Includes bounded referenced reads and retained physical-directory
    /// observations. Unattributed entries stay protected; no cleanup authority.
    pub fn step_archive_source_census_with_blobs(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
        blobs: &BlobStore,
    ) -> Result<ArchiveSourceCensusStep> {
        self.step_source_census_with_blobs_observed(dispatch, run, Some(blobs), |_| Ok(()))
    }
    #[cfg(test)]
    fn step_source_census_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveSourceCensusStep> {
        self.step_source_census_with_blobs_observed(dispatch, run, None, observer)
    }
    fn step_source_census_with_blobs_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
        blobs: Option<&BlobStore>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveSourceCensusStep> {
        self.dispatch_gate.validate(dispatch)?;
        if run.instance != self.archive_instance {
            return Err(Error::InvalidInput);
        }
        let mut b = proof::Budget::new();
        let mut c = self.lock()?;
        // An attempted original's receipt comes first, even after source loss.
        // Missing original never results in apply/new publication UUID.
        if run.attempted {
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let before = proof::stamp(&tx)?;
            if before != run.stamp {
                run.progress.phase = ArchiveSourceCensusPhase::Interrupted;
            }
            let pending = run.pending.as_ref().ok_or(Error::IntegrityFailed)?;
            pending.authenticate(&tx, &self.key, &mut |n| b.add(n))?;
            let record = pending.record.clone();
            b.add(0)?;
            tx.commit()?;
            if proof::stamp(&c)? != before {
                run.progress.phase = ArchiveSourceCensusPhase::Interrupted;
            }
            run.accept(record);
            return Ok(run.view(true));
        }
        if run.cold.is_some() && run.progress.phase == ArchiveSourceCensusPhase::Revalidating {
            return recovery::step(&mut c, &self.key, run, &mut b);
        }
        if matches!(
            run.progress.phase,
            ArchiveSourceCensusPhase::Interrupted | ArchiveSourceCensusPhase::Revalidating
        ) {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if proof::stamp(&tx)? != run.stamp {
            run.progress.phase = ArchiveSourceCensusPhase::Interrupted;
            return Err(Error::IntegrityFailed);
        }
        let prior = run.progress.phase;
        run.progress.phase = ArchiveSourceCensusPhase::Interrupted;
        // Mark uncertainty before all fallible reads/callbacks. No error or
        // unwind restores source custody/continuability from a status value.
        observer(observation::CommitBoundary::TransactionOpened)?;
        if proof::boundary(
            &tx,
            &self.key,
            run.manifest.project,
            run.manifest.run,
            &mut b,
        )? != run.manifest
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(old) = &run.record {
            let current = proof::head(&tx, &self.key, &run.manifest.key(), &mut b)?
                .ok_or(Error::IntegrityFailed)?;
            if current.command_id != old.command()
                || current.projection != serde_json::to_value(old)?
            {
                return Err(Error::IntegrityFailed);
            }
            proof::record(&tx, &self.key, &run.manifest.key(), &old.command(), &mut b)?;
            // A live owner already binds this exact connection's data_version
            // and total_changes. Cold recovery proves the complete native Q
            // interval before restoring that fence; no second global-head
            // decode is needed on each ordinary same-connection page step.
        }
        if run.pending.is_none() {
            let mut cursor = run
                .record
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .cursor
                .clone();
            if let Some((namespace, revision)) = cursor.next(&run.manifest) {
                let receipt =
                    proof::source(&tx, &self.key, &run.manifest, namespace, revision, &mut b)?;
                if let Some(source) = &run.source {
                    if source.receipt != receipt {
                        return Err(Error::IntegrityFailed);
                    }
                } else {
                    run.source = Some(source::CachedSource::new(receipt));
                }
                let source = run.source.as_mut().ok_or(Error::IntegrityFailed)?;
                if !source.ready() {
                    source.load(&tx, &mut b)?;
                } else if cursor.verifying_source {
                    if source.verify_slice(&tx, &mut b)? {
                        cursor.observed_sources = cursor
                            .observed_sources
                            .checked_add(1)
                            .ok_or(Error::InvalidInput)?;
                        cursor.source_chain = pages::digest(&(
                            "ordinary-archive-source-observation-v1",
                            &cursor.source_chain,
                            &source.receipt,
                        ))?;
                        match namespace {
                            SourceNamespace::Journal => cursor.journal_after = revision,
                            SourceNamespace::OutboxStages => cursor.outbox_after = revision,
                        }
                        cursor.ordinal = 0;
                        cursor.verifying_source = false;
                        if cursor.next(&run.manifest).is_none()
                            && (cursor.observed_sources != run.manifest.source_count
                                || cursor.source_chain != run.manifest.source_chain)
                        {
                            return Err(Error::IntegrityFailed);
                        }
                        run.pending = Some(Recipe::new(next_record(run, cursor, None)?)?);
                    }
                } else {
                    let page = source.page(&run.manifest, &cursor, &mut b)?;
                    cursor.ordinal = page.first + page.facts.len() as u64;
                    cursor.verifying_source = cursor.ordinal == page.total_items;
                    cursor.page_count = cursor
                        .page_count
                        .checked_add(1)
                        .ok_or(Error::InvalidInput)?;
                    cursor.item_count = cursor
                        .item_count
                        .checked_add(page.facts.len() as u64)
                        .ok_or(Error::InvalidInput)?;
                    cursor.last_page = Some(page.digest()?);
                    run.pending = Some(Recipe::new(next_record(run, cursor, Some(page))?)?);
                }
            } else if run.record.as_ref().is_some_and(|v| v.originals.is_none()) {
                run.pending = Some(Recipe::new(originals::begin(&tx, &self.key, run, &mut b)?)?);
            } else if let Some(record) = originals::next(&tx, &self.key, run, &mut b)? {
                run.pending = Some(Recipe::new(record)?);
            } else if run.record.as_ref().is_some_and(|v| v.surfaces.is_none()) {
                run.pending = Some(Recipe::new(surfaces::begin(&tx, &self.key, run, &mut b)?)?);
            } else if let Some(record) = surfaces::next(&tx, &self.key, run, &mut b)? {
                run.pending = Some(Recipe::new(record)?);
            } else if run
                .record
                .as_ref()
                .is_some_and(|v| v.event_relations.is_none())
            {
                run.pending = Some(Recipe::new(event_relations::begin(
                    &tx, &self.key, run, &mut b,
                )?)?);
            } else if let Some(record) = event_relations::next(&tx, &self.key, run, &mut b)? {
                run.pending = Some(Recipe::new(record)?);
            } else if run
                .record
                .as_ref()
                .is_some_and(|v| v.projection_resources.is_none())
            {
                run.pending = Some(Recipe::new(projection_resources::begin(
                    &tx, &self.key, run, &mut b,
                )?)?);
            } else if let Some(record) =
                projection_resources::next(blobs, &tx, &self.key, run, &mut b)?
            {
                run.pending = Some(Recipe::new(record)?);
            } else if run.record.as_ref().is_some_and(|v| v.search.is_none()) {
                run.pending = Some(Recipe::new(search::begin(&tx, &self.key, run, &mut b)?)?);
            } else if let Some(record) = search::next(&tx, &self.key, run, &mut b)? {
                run.pending = Some(Recipe::new(record)?);
            } else if run.record.as_ref().is_some_and(|v| v.requests.is_none()) {
                run.pending = Some(Recipe::new(requests::begin(&tx, &self.key, run, &mut b)?)?);
            } else if let Some(record) = requests::next(&tx, &self.key, run, &mut b)? {
                run.pending = Some(Recipe::new(record)?);
            } else if run.record.as_ref().is_some_and(|r| r.files.is_some()) {
                if let Some(record) = files::next(&tx, &self.key, run, &mut b)? {
                    run.pending = Some(Recipe::new(record)?);
                }
            } else if let Some(blobs) = blobs {
                run.pending = Some(Recipe::new(files::begin(blobs, &self.key, run, &mut b)?)?);
            }
        }
        if run.pending.is_none() {
            b.add(0)?;
            tx.commit()?;
            if proof::stamp(&c)? != run.stamp {
                return Err(Error::IntegrityFailed);
            }
            run.progress.phase = prior;
            return Ok(run.view(false));
        }
        // The original intent/page recipe is already retained before apply and
        // full commit/PQ/private-footprint preflight occurs in PreparedCommit.
        run.attempted = true;
        let pending = run.pending.as_ref().ok_or(Error::IntegrityFailed)?;
        let result = pending.prepared()?.apply(&tx, &self.key, &mut observer)?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        b.add(0)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let after = proof::stamp(&c)?;
        if after.0 != run.stamp.0 {
            return Err(Error::IntegrityFailed);
        }
        run.stamp = after;
        run.progress.phase = prior;
        observer(observation::CommitBoundary::Committed)?;
        let record = run
            .pending
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .record
            .clone();
        run.accept(record);
        Ok(run.view(false))
    }
}
#[cfg(test)]
#[path = "ordinary_archive_census_run_tests.rs"]
mod tests;
