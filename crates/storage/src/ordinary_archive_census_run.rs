//! First consumable paged census lane. Source facts alone never authorize old
//! backfill, body publication, activation, cleanup or removal of a lifetime cap.
use super::*;
#[path = "ordinary_archive_census_pages.rs"]
mod pages;
#[path = "ordinary_archive_census_proof.rs"]
mod proof;
#[path = "ordinary_archive_census_source.rs"]
mod source;
use pages::{Cursor, Manifest, Recipe, Record};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveSourceCensusPhase {
    IntentPending,
    CollectingSources,
    SourceFactsCollected,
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
        if self.progress.phase != ArchiveSourceCensusPhase::Interrupted {
            self.progress.phase = if record.cursor.next(&self.manifest).is_none() {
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
        format: 1,
        manifest: run.manifest.clone(),
        publication: Uuid::new_v4(),
        revision: old.revision.checked_add(1).ok_or(Error::InvalidInput)?,
        previous_command: Some(old.command()),
        cursor,
        page,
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
            format: 1,
            manifest: manifest.clone(),
            publication: Uuid::new_v4(),
            revision: 1,
            previous_command: None,
            cursor: pages::initial(&manifest)?,
            page: None,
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
        })
    }
    /// Exact persisted originals are historical observations. This first lane
    /// deliberately has no cold write-resume API: the complete visited ranges
    /// and surviving global/Q/private controls must be revalidated first.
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
        b.add(0)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn step_archive_source_census(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
    ) -> Result<ArchiveSourceCensusStep> {
        self.step_source_census_observed(dispatch, run, |_| Ok(()))
    }
    fn step_source_census_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveSourceCensusRun,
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
