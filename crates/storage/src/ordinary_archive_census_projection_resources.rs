//! Actual projection/resource relation stage. Physical ranges are only bounded traversal;
//! deferred relations and the growing own-control suffix still block closure.
use super::*;
use commit_engine::execution_receipts::census_range::projection_resources::{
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
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Role {
    ProjectionResources,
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
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.original_command)?;
        self.cut.validate_cursor(&self.cursor)?;
        if !hash(&self.original_digest)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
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
        self.cursor.blockers()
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
    if old.projection_resources.is_some()
        || !old
            .event_relations
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .complete()
    {
        return Err(Error::IntegrityFailed);
    }
    let cut =
        projection_resources::capture(c, key, &run.manifest.key(), &old.command(), &mut |n| {
            b.add(n)
        })?;
    let cursor = cut.initial();
    b.serialized(old)?;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.projection_resources = Some(Stage {
        original_command: old.command(),
        original_digest: pages::digest(old)?,
        cut,
        cursor,
        pages: 0,
        last_page: None,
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
    let mut stage = old
        .projection_resources
        .clone()
        .ok_or(Error::IntegrityFailed)?;
    if stage.complete() {
        return Ok(None);
    }
    let (after, fact) = projection_resources::read_one(
        c,
        key,
        &stage.cut,
        &stage.cursor,
        &old.command(),
        &mut |n| b.add(n),
    )?;
    let cut_digest = pages::digest(&stage.cut)?;
    let page = fact.map(|fact| Page {
        role: Role::ProjectionResources,
        epoch: run.manifest.epoch,
        run: run.manifest.run,
        original_digest: stage.original_digest.clone(),
        cut_digest,
        previous: stage.last_page.clone(),
        before: stage.cursor.clone(),
        after: after.clone(),
        fact,
    });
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
    record.projection_resources = Some(stage);
    record.projection_page = page;
    record.validate()?;
    Ok(Some(record))
}
