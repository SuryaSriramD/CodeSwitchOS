//! Actual third driver stage. Fixed physical ranges are only bounded traversal;
//! deferred relations and the growing own-control suffix still block closure.
use super::*;
use commit_engine::execution_receipts::census_range::surfaces::{
    self, Cursor as SurfaceCursor, Cut, Fact,
};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stage {
    original_command: String,
    original_digest: String,
    cut: Cut,
    cursor: SurfaceCursor,
    pages: u64,
    last_page: Option<String>,
    #[serde(default, skip_serializing_if = "zero")]
    adapter_rows: u64,
    #[serde(default, skip_serializing_if = "zero")]
    adapter_blockers: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adapter_format: Option<u32>,
}
fn zero(value: &u64) -> bool {
    *value == 0
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Role {
    CommandSurfaces,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Page {
    role: Role,
    epoch: Uuid,
    run: Uuid,
    original_digest: String,
    cut_digest: String,
    previous: Option<String>,
    before: SurfaceCursor,
    after: SurfaceCursor,
    fact: Fact,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    following: Vec<Following>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adapter: Option<adapters::Fact>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Following {
    after: SurfaceCursor,
    fact: Fact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adapter: Option<adapters::Fact>,
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.original_command)?;
        self.cut.validate_cursor(&self.cursor)?;
        if !hash(&self.original_digest)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || self.adapter_format.is_some_and(|v| v != 1)
            || self.adapter_blockers > self.adapter_rows
            || self.adapter_rows > self.cursor.count()
            || self
                .cursor
                .blockers()
                .checked_add(self.adapter_blockers)
                .is_none()
            || self.pages > self.cursor.count()
            || self.cursor.count() > self.pages.checked_mul(8).ok_or(Error::InvalidInput)?
            || (self.pages == 0) != self.last_page.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub fn complete(&self) -> bool {
        self.cursor.complete()
    }
    pub fn count(&self) -> u64 {
        self.cursor.count()
    }
    pub fn blockers(&self) -> u64 {
        self.cursor.blockers() + self.adapter_blockers
    }
    pub fn deferred(&self) -> u64 {
        self.cursor.deferred()
    }
}
impl Page {
    pub fn digest(&self) -> Result<String> {
        pages::digest(self)
    }
    pub fn key(&self) -> Result<String> {
        Ok(format!(
            "ordinary.archive.v1.census-page.{}.{}.{}",
            self.epoch,
            self.run,
            self.digest()?
        ))
    }
    pub fn validate(&self, m: &Manifest, s: &Stage) -> Result<()> {
        s.validate()?;
        if let Some(adapter) = &self.adapter {
            adapter.validate(&self.fact)?;
        }
        s.cut.validate_cursor(&self.before)?;
        self.fact
            .validate_transition(&s.cut, &self.before, &self.after)?;
        let mut final_after = &self.after;
        if self.following.len() >= 8 {
            return Err(Error::IntegrityFailed);
        }
        for item in &self.following {
            item.fact
                .validate_transition(&s.cut, final_after, &item.after)?;
            if let Some(adapter) = &item.adapter {
                adapter.validate(&item.fact)?;
            }
            final_after = &item.after;
        }
        if self.epoch != m.epoch
            || self.run != m.run
            || self.original_digest != s.original_digest
            || self.cut_digest != pages::digest(&s.cut)?
            || self.previous.as_ref().is_some_and(|v| !hash(v))
            || (self.before.count() == 0) != self.previous.is_none()
            || self.before.count().checked_add(1) != Some(self.after.count())
            || *final_after != s.cursor
            || s.last_page != Some(self.digest()?)
            || serde_json::to_vec(self)?.len() > 256 * 1024
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(super) fn begin(
    c: &Connection,
    key: &[u8; 32],
    run: &ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<Record> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    if old.surfaces.is_some()
        || !old
            .originals
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .complete()?
    {
        return Err(Error::IntegrityFailed);
    }
    let cut = if old.format == 2 {
        surfaces::capture_owned(c, key, &run.manifest.key(), &mut |n| b.add(n))?
    } else {
        surfaces::capture(c, key, &mut |n| b.add(n))?
    };
    let cursor = cut.initial();
    b.serialized(old)?;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.surfaces = Some(Stage {
        original_command: old.command(),
        original_digest: pages::digest(old)?,
        cut,
        cursor,
        pages: 0,
        last_page: None,
        adapter_rows: 0,
        adapter_blockers: 0,
        adapter_format: Some(1),
    });
    record.validate()?;
    Ok(record)
}
pub(super) fn next(
    c: &Connection,
    key: &[u8; 32],
    run: &ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<Option<Record>> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    let mut stage = old.surfaces.clone().ok_or(Error::IntegrityFailed)?;
    // Historical pages may lack typed adapters entirely. Preserving their
    // receipt bytes permits inspection, not completing or resuming this lane.
    if stage.adapter_format != Some(1) {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    if stage.complete() {
        return Ok(None);
    }
    let (mut after, fact) =
        surfaces::read_one(c, key, &stage.cut, &stage.cursor, &mut |n| b.add(n))?;
    let cut_digest = pages::digest(&stage.cut)?;
    let mut page = if let Some(fact) = fact {
        let original = fact.adapter_original(c, key, &stage.cut, &mut |n| b.add(n))?;
        let adapter = original
            .map(|original| adapters::observe(c, key, &run.manifest, &fact, original, b))
            .transpose()?;
        if let Some(adapter) = &adapter {
            stage.adapter_rows = stage
                .adapter_rows
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            if adapter.blocked() {
                stage.adapter_blockers = stage
                    .adapter_blockers
                    .checked_add(1)
                    .ok_or(Error::InvalidInput)?;
            }
        }
        Some(Page {
            role: Role::CommandSurfaces,
            epoch: run.manifest.epoch,
            run: run.manifest.run,
            original_digest: stage.original_digest.clone(),
            cut_digest,
            previous: stage.last_page.clone(),
            before: stage.cursor.clone(),
            after: after.clone(),
            fact,
            following: vec![],
            adapter,
        })
    } else {
        None
    };
    if let Some(page) = &mut page {
        // The retained cut and every original are rechecked for each row.
        // Coalesce only bounded facts; no exception to byte/time limits or
        // missing-proof handling is permitted after a partial in-memory batch.
        while page.following.len() < 7 && b.allow_batch_read() {
            let (next, fact) = surfaces::read_one(c, key, &stage.cut, &after, &mut |n| b.add(n))?;
            let Some(fact) = fact else {
                if !next.complete() {
                    return Err(Error::IntegrityFailed);
                }
                // A separate native terminal observation preserves the exact
                // final fact transition and original recovery identity.
                break;
            };
            let adapter = fact
                .adapter_original(c, key, &stage.cut, &mut |n| b.add(n))?
                .map(|original| adapters::observe(c, key, &run.manifest, &fact, original, b))
                .transpose()?;
            if let Some(adapter) = &adapter {
                stage.adapter_rows = stage
                    .adapter_rows
                    .checked_add(1)
                    .ok_or(Error::InvalidInput)?;
                stage.adapter_blockers = stage
                    .adapter_blockers
                    .checked_add(u64::from(adapter.blocked()))
                    .ok_or(Error::InvalidInput)?;
            }
            page.following.push(Following {
                after: next.clone(),
                fact,
                adapter,
            });
            after = next;
        }
    }
    if let Some(page) = &page {
        if b.serialized(page)? > 256 * 1024 {
            return Err(Error::InvalidInput);
        }
        stage.pages = stage.pages.checked_add(1).ok_or(Error::InvalidInput)?;
        stage.last_page = Some(page.digest()?);
    } else if !after.complete() {
        return Err(Error::IntegrityFailed);
    }
    stage.cursor = after;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.surfaces = Some(stage);
    record.surface_page = page;
    record.validate()?;
    Ok(Some(record))
}

pub(super) fn cold_supported(record: &Record) -> bool {
    record.format == 2
        && record.surfaces.as_ref().is_some_and(|s| {
            s.adapter_format == Some(1)
                && s.cut.owned_by(&record.manifest.key())
                && s.cut.suffix().is_some()
        })
}
pub(super) fn suffix(
    record: &Record,
) -> Option<&commit_engine::execution_receipts::census_range::suffix::Cut> {
    record.surfaces.as_ref()?.cut.suffix()
}
/// Recompute the saved exact batch size. Recovery never lets a wall-clock
/// batching decision change which previously published facts it authenticates.
pub(super) fn revalidate(
    c: &Connection,
    key: &[u8; 32],
    previous: &Record,
    selected: &Record,
    b: &mut proof::Budget,
) -> Result<()> {
    if !cold_supported(selected) {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let mut expected = previous.clone();
    expected.revision = selected.revision;
    expected.publication = selected.publication;
    expected.previous_command = Some(previous.command());
    expected.page = None;
    expected.original_page = None;
    expected.resume = None;
    let selected_stage = selected.surfaces.as_ref().ok_or(Error::IntegrityFailed)?;
    let Some(prior) = &previous.surfaces else {
        if !previous
            .originals
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .complete()?
            || !selected_stage.cut.follows(&previous.command())
            || selected_stage.original_command != previous.command()
            || selected_stage.original_digest != pages::digest(previous)?
            || selected_stage.cursor != selected_stage.cut.initial()
            || selected_stage.pages != 0
            || selected_stage.last_page.is_some()
            || selected_stage.adapter_rows != 0
            || selected_stage.adapter_blockers != 0
            || selected.surface_page.is_some()
        {
            return Err(Error::IntegrityFailed);
        }
        expected.surfaces = Some(selected_stage.clone());
        expected.surface_page = None;
        if expected != *selected {
            return Err(Error::IntegrityFailed);
        }
        return b.add(0);
    };
    if prior.complete() {
        return Err(Error::IntegrityFailed);
    }
    let mut stage = prior.clone();
    let total = selected
        .surface_page
        .as_ref()
        .map_or(0, |p| 1 + p.following.len());
    let mut after = stage.cursor.clone();
    let mut observed = None;
    if total == 0 {
        let (next, fact) = surfaces::read_one(c, key, &stage.cut, &after, &mut |n| b.add(n))?;
        if fact.is_some() || !next.complete() {
            return Err(Error::IntegrityFailed);
        }
        after = next;
    }
    for index in 0..total {
        let (next, fact) = surfaces::read_one(c, key, &stage.cut, &after, &mut |n| b.add(n))?;
        let fact = fact.ok_or(Error::IntegrityFailed)?;
        let adapter = fact
            .adapter_original(c, key, &stage.cut, &mut |n| b.add(n))?
            .map(|original| adapters::observe(c, key, &previous.manifest, &fact, original, b))
            .transpose()?;
        if let Some(adapter) = &adapter {
            stage.adapter_rows = stage
                .adapter_rows
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            stage.adapter_blockers = stage
                .adapter_blockers
                .checked_add(u64::from(adapter.blocked()))
                .ok_or(Error::InvalidInput)?;
        }
        if index == 0 {
            observed = Some(Page {
                role: Role::CommandSurfaces,
                epoch: previous.manifest.epoch,
                run: previous.manifest.run,
                original_digest: stage.original_digest.clone(),
                cut_digest: pages::digest(&stage.cut)?,
                previous: stage.last_page.clone(),
                before: stage.cursor.clone(),
                after: next.clone(),
                fact,
                following: vec![],
                adapter,
            });
        } else {
            observed
                .as_mut()
                .ok_or(Error::IntegrityFailed)?
                .following
                .push(Following {
                    after: next.clone(),
                    fact,
                    adapter,
                });
        }
        after = next;
    }
    if let Some(page) = &observed {
        stage.pages = stage.pages.checked_add(1).ok_or(Error::InvalidInput)?;
        stage.last_page = Some(page.digest()?);
    }
    stage.cursor = after;
    expected.surfaces = Some(stage);
    expected.surface_page = observed;
    if expected != *selected {
        return Err(Error::IntegrityFailed);
    }
    b.add(0)
}
