//! Cold source/original-chain recovery. Every saved page is read again through
//! its exact original recipe and regenerated from authenticated source bytes.
//! Versioned command surfaces also revalidate exact cut-owned rows and every
//! post-cut survivor. Later global ranges remain explicitly unavailable.
use super::*;
use commit_engine::execution_receipts::census_range::{self, resume, suffix};

pub(super) struct Cold {
    previous: Option<Record>,
    selected: Option<Record>,
    source: Option<source::CachedSource>,
    checkpoint: Option<resume::CoreCheckpoint>,
    suffix: Option<Suffix>,
}
struct Suffix {
    lower: suffix::Cut,
    upper: suffix::Cut,
    chain: census_range::RangeCut,
    cursor: suffix::Cursor,
}

fn supported(record: &Record) -> Result<()> {
    record.validate()?;
    if (record.surfaces.is_some() && !surfaces::cold_supported(record))
        || record.event_relations.is_some()
        || record.projection_resources.is_some()
        || record.search.is_some()
        || record.requests.is_some()
        || record.files.is_some()
    {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    Ok(())
}
pub(super) fn at_revision(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    revision: u64,
    b: &mut proof::Budget,
) -> Result<Record> {
    b.add(512)?;
    let mut q = c.prepare("SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?2 ORDER BY command_id LIMIT 2")?;
    let originals = q
        .query_map(params![name, revision], |r| text(r, 0, 256))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if originals.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let record = proof::record(c, key, name, &originals[0], b)?.record;
    if record.revision != revision {
        return Err(Error::IntegrityFailed);
    }
    supported(&record)?;
    Ok(record)
}
impl Store {
    /// Reopen the exact persisted census run as a read-only recovery owner.
    /// Supported source/Q/v2 command-surface runs continue only after every
    /// saved original and visited range is regenerated on this connection.
    /// Mutable recovery additionally proves each post-cut physical survivor.
    /// Later ranges remain unavailable; this grants no inference, body
    /// publication, cleanup or archive activation capability.
    pub fn reopen_archive_source_census(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        epoch: Uuid,
        original_run: Uuid,
    ) -> Result<ArchiveSourceCensusRun> {
        self.reopen_source_census_native(dispatch, project, epoch, original_run, None)
    }
    /// The coordinator supplies its actual current native Core. Storage accepts
    /// only its exact protected startup, immediately after this census original.
    /// This observation grants no generic execution or archive activation.
    pub fn reopen_archive_source_census_for_core(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        epoch: Uuid,
        original_run: Uuid,
        core_instance: Uuid,
        core_generation: u64,
    ) -> Result<ArchiveSourceCensusRun> {
        if core_instance.is_nil() || core_generation == 0 {
            return Err(Error::InvalidInput);
        }
        self.reopen_source_census_native(
            dispatch,
            project,
            epoch,
            original_run,
            Some((core_instance, core_generation)),
        )
    }
    fn reopen_source_census_native(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        epoch: Uuid,
        original_run: Uuid,
        core: Option<(Uuid, u64)>,
    ) -> Result<ArchiveSourceCensusRun> {
        self.dispatch_gate.validate(dispatch)?;
        if project.is_nil() || epoch.is_nil() || original_run.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut b = proof::Budget::new();
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let before = proof::stamp(&tx)?;
        let name = format!("ordinary.archive.v1.census-run.{epoch}.{original_run}");
        let head = proof::head(&tx, &self.key, &name, &mut b)?.ok_or(Error::IntegrityFailed)?;
        let latest = proof::record(&tx, &self.key, &name, &head.command_id, &mut b)?.record;
        supported(&latest)?;
        if latest.manifest.project != project
            || latest.manifest.epoch != epoch
            || latest.manifest.run != original_run
            || head.projection != serde_json::to_value(&latest)?
            || proof::boundary(&tx, &self.key, project, original_run, &mut b)? != latest.manifest
        {
            return Err(Error::IntegrityFailed);
        }
        let checkpoint = if latest.format == 2 {
            resume::current(&tx, &self.key, &name, &latest.command(), core, &mut |n| {
                b.add(n)
            })?
        } else {
            None
        };
        let suffix = surfaces::suffix(&latest)
            .map(|lower| -> Result<Suffix> {
                let chain = census_range::capture(&tx, &self.key, &mut |n| b.add(n))?;
                Ok(Suffix {
                    lower: lower.clone(),
                    upper: suffix::capture(&tx, chain.terminal_sequence(), &mut |n| b.add(n))?,
                    chain,
                    cursor: suffix::Cursor::new(),
                })
            })
            .transpose()?;
        b.add(0)?;
        tx.commit()?;
        if proof::stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        let manifest = latest.manifest.clone();
        let mut run = ArchiveSourceCensusRun {
            instance: self.archive_instance,
            stamp: before,
            progress: progress(&manifest, ArchiveSourceCensusPhase::Revalidating)?,
            manifest,
            record: None,
            pending: None,
            attempted: false,
            source: None,
            files: None,
            cold: Some(Cold {
                previous: None,
                selected: None,
                source: None,
                checkpoint,
                suffix,
            }),
        };
        run.accept(latest);
        run.progress.phase = ArchiveSourceCensusPhase::Revalidating;
        Ok(run)
    }
}

/// Each invocation authenticates one original, loads/verifies one bounded source
/// slice, or regenerates one source page. No recovery step creates a SQL record.
/// The connection stamp fences even same-connection writes between invocations.
pub(super) fn step(
    c: &mut Connection,
    key: &[u8; 32],
    run: &mut ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<ArchiveSourceCensusStep> {
    run.progress.phase = ArchiveSourceCensusPhase::Interrupted;
    let mut cold = run.cold.take().ok_or(Error::IntegrityFailed)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
    if proof::stamp(&tx)? != run.stamp {
        return Err(Error::IntegrityFailed);
    }
    let target = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    let head = proof::head(&tx, key, &run.manifest.key(), b)?.ok_or(Error::IntegrityFailed)?;
    if head.command_id != target.command()
        || head.projection != serde_json::to_value(target)?
        || proof::boundary(&tx, key, run.manifest.project, run.manifest.run, b)? != run.manifest
    {
        return Err(Error::IntegrityFailed);
    }
    let mut done = if cold.previous.as_ref() == Some(target) {
        true
    } else {
        advance(&tx, key, &run.manifest, target, &mut cold, b)?
    };
    if done {
        done = revalidate_suffix(&tx, key, target, &mut cold, b)?;
    }
    b.add(0)?;
    tx.commit()?;
    if proof::stamp(c)? != run.stamp {
        return Err(Error::IntegrityFailed);
    }
    if done {
        // Read-only recovery reached the exact retained head. The next normal
        // step can create a new census publication after its usual current
        // boundary check; it never replays an old page or request submission.
        let record = run.record.clone().ok_or(Error::IntegrityFailed)?;
        let pending = if let Some(checkpoint) = cold.checkpoint {
            let mut next = next_record(run, record.cursor.clone(), None)?;
            next.resume = Some(checkpoint);
            Some(Recipe::new(next)?)
        } else {
            None
        };
        // All fallible construction finishes while the owner is Interrupted.
        run.progress.phase = ArchiveSourceCensusPhase::Revalidating;
        run.accept(record);
        run.pending = pending;
    } else {
        run.cold = Some(cold);
        run.progress.phase = ArchiveSourceCensusPhase::Revalidating;
    }
    Ok(run.view(true))
}
fn advance(
    c: &Connection,
    key: &[u8; 32],
    manifest: &Manifest,
    target: &Record,
    cold: &mut Cold,
    b: &mut proof::Budget,
) -> Result<bool> {
    if cold.previous.is_none() {
        let first = at_revision(c, key, &manifest.key(), 1, b)?;
        if first.manifest != *manifest {
            return Err(Error::IntegrityFailed);
        }
        cold.previous = Some(first);
        return completed(cold, target);
    }
    let previous = cold.previous.as_ref().ok_or(Error::IntegrityFailed)?;
    if previous.revision >= target.revision {
        return Err(Error::IntegrityFailed);
    }
    if cold.selected.is_none() {
        let selected = at_revision(
            c,
            key,
            &manifest.key(),
            previous
                .revision
                .checked_add(1)
                .ok_or(Error::InvalidInput)?,
            b,
        )?;
        if selected.manifest != *manifest
            || selected.format != previous.format
            || selected.previous_command.as_ref() != Some(&previous.command())
        {
            return Err(Error::IntegrityFailed);
        }
        if selected.format == 2 {
            resume::transition(
                c,
                key,
                &manifest.key(),
                &previous.command(),
                &selected.command(),
                selected.resume.as_ref(),
                &mut |n| b.add(n),
            )?;
        }
        cold.selected = Some(selected);
        return Ok(false);
    }
    let selected = cold.selected.as_ref().ok_or(Error::IntegrityFailed)?;
    if selected.resume.is_some() {
        let mut expected = previous.clone();
        expected.revision = selected.revision;
        expected.publication = selected.publication;
        expected.previous_command = Some(previous.command());
        expected.page = None;
        expected.original_page = None;
        expected.surface_page = None;
        expected.event_page = None;
        expected.projection_page = None;
        expected.search_page = None;
        expected.request_page = None;
        expected.file_page = None;
        expected.resume = selected.resume.clone();
        if expected != *selected {
            return Err(Error::IntegrityFailed);
        }
        Recipe::new(selected.clone())?.authenticate(c, key, &mut |n| b.add(n))?;
        cold.previous = cold.selected.take();
        return completed(cold, target);
    }
    let mut cursor = previous.cursor.clone();
    if cursor.next(manifest).is_none() {
        if selected.surfaces.is_some() {
            surfaces::revalidate(c, key, previous, selected, b)?;
        } else {
            originals::revalidate(c, key, previous, selected, b)?;
        }
        Recipe::new(selected.clone())?.authenticate(c, key, &mut |n| b.add(n))?;
        cold.previous = cold.selected.take();
        return completed(cold, target);
    }
    let (namespace, revision) = cursor.next(manifest).ok_or(Error::IntegrityFailed)?;
    let receipt = proof::source(c, key, manifest, namespace, revision, b)?;
    if let Some(source) = &cold.source {
        if source.receipt != receipt {
            return Err(Error::IntegrityFailed);
        }
    } else {
        cold.source = Some(source::CachedSource::new(receipt));
    }
    let source = cold.source.as_mut().ok_or(Error::IntegrityFailed)?;
    if !source.ready() {
        source.load(c, b)?;
        return Ok(false);
    }
    let page = if cursor.verifying_source {
        if !source.verify_slice(c, b)? {
            return Ok(false);
        }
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
        if cursor.next(manifest).is_none()
            && (cursor.observed_sources != manifest.source_count
                || cursor.source_chain != manifest.source_chain)
        {
            return Err(Error::IntegrityFailed);
        }
        None
    } else {
        let page = source.page(manifest, &cursor, b)?;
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
        Some(page)
    };
    let mut expected = previous.clone();
    expected.revision = previous
        .revision
        .checked_add(1)
        .ok_or(Error::InvalidInput)?;
    expected.publication = selected.publication;
    expected.previous_command = Some(previous.command());
    expected.cursor = cursor;
    expected.page = page;
    expected.resume = None;
    if expected != *selected {
        return Err(Error::IntegrityFailed);
    }
    // Recheck the retained page recipe after all source slices, before it may
    // count toward recovery. Earlier cached source bytes never become a grant.
    Recipe::new(selected.clone())?.authenticate(c, key, &mut |n| b.add(n))?;
    if selected.cursor.ordinal == 0 {
        cold.source = None;
    }
    cold.previous = cold.selected.take();
    completed(cold, target)
}
fn completed(cold: &Cold, target: &Record) -> Result<bool> {
    let previous = cold.previous.as_ref().ok_or(Error::IntegrityFailed)?;
    if previous.revision == target.revision {
        if previous != target {
            return Err(Error::IntegrityFailed);
        }
        return Ok(true);
    }
    Ok(false)
}

fn revalidate_suffix(
    c: &Connection,
    key: &[u8; 32],
    target: &Record,
    cold: &mut Cold,
    b: &mut proof::Budget,
) -> Result<bool> {
    let Some(suffix) = cold.suffix.as_mut() else {
        return Ok(true);
    };
    let Some(origin) = suffix::next(
        c,
        key,
        &suffix.lower,
        &suffix.upper,
        &suffix.chain,
        &mut suffix.cursor,
        &mut |n| b.add(n),
    )?
    else {
        cold.suffix = None;
        return Ok(true);
    };
    let name = target.manifest.key();
    if origin.primary == name {
        let selected = proof::record(c, key, &name, &origin.command, b)?.record;
        if selected.format != 2
            || selected.manifest != target.manifest
            || selected.revision > target.revision
        {
            return Err(Error::IntegrityFailed);
        }
        b.add(0)?;
        return Ok(false);
    }
    if origin.primary != "execution.authority.v1" {
        return Err(Error::IntegrityFailed);
    }
    if !cold
        .checkpoint
        .as_ref()
        .is_some_and(|v| v.covers(&origin.command))
    {
        let (primary, command) =
            resume::checkpoint_after(c, key, &origin.command, &mut |n| b.add(n))?;
        if primary != name {
            return Err(Error::IntegrityFailed);
        }
        let selected = proof::record(c, key, &name, &command, b)?.record;
        if selected.format != 2
            || selected.manifest != target.manifest
            || selected.revision > target.revision
            || !selected
                .resume
                .as_ref()
                .is_some_and(|v| v.covers(&origin.command))
        {
            return Err(Error::IntegrityFailed);
        }
    }
    b.add(0)?;
    Ok(false)
}
