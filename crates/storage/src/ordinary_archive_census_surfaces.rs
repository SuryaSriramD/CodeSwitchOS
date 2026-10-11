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
            || self.adapter_rows > self.pages
            || self
                .cursor
                .blockers()
                .checked_add(self.adapter_blockers)
                .is_none()
            || self.pages != self.cursor.count()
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
        if self.epoch != m.epoch
            || self.run != m.run
            || self.original_digest != s.original_digest
            || self.cut_digest != pages::digest(&s.cut)?
            || self.previous.as_ref().is_some_and(|v| !hash(v))
            || (self.before.count() == 0) != self.previous.is_none()
            || self.before.count().checked_add(1) != Some(self.after.count())
            || self.after != s.cursor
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
    let cut = surfaces::capture(c, key, &mut |n| b.add(n))?;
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
    let (after, fact) = surfaces::read_one(c, key, &stage.cut, &stage.cursor, &mut |n| b.add(n))?;
    let cut_digest = pages::digest(&stage.cut)?;
    let page = if let Some(fact) = fact {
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
            adapter,
        })
    } else {
        None
    };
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
