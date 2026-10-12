//! Reverse traversal of the exact captured request root. A bounded frontier
//! and compact node facts replace the old all-identities vector for this lane.
//! Publication/physical ownership joins and activation remain separate gates.
use super::*;
use request_claims::census_range::{self, Cursor as RequestCursor, Cut, Fact};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stage {
    original_command: String,
    original_digest: String,
    cut: Cut,
    cursor: RequestCursor,
    pages: u64,
    last_page: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Role {
    RequestRelations,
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
    before: RequestCursor,
    after: RequestCursor,
    facts: Vec<Fact>,
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.original_command)?;
        self.cut.validate_cursor(&self.cursor)?;
        if !hash(&self.original_digest)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || self.pages > self.cursor.count()
            || self.cursor.count() > self.pages.checked_mul(64).ok_or(Error::InvalidInput)?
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
    pub fn leaves(&self) -> u64 {
        self.cursor.leaves()
    }
    pub fn blockers(&self) -> u64 {
        self.cursor.blockers()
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
        s.cut
            .validate_transition(&self.before, &self.after, &self.facts)?;
        if self.epoch != m.epoch
            || self.run != m.run
            || self.original_digest != s.original_digest
            || self.cut_digest != pages::digest(&s.cut)?
            || self.previous.as_ref().is_some_and(|v| !hash(v))
            || (self.before.count() == 0) != self.previous.is_none()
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
    if old.requests.is_some()
        || !old
            .search
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .complete()
    {
        return Err(Error::IntegrityFailed);
    }
    let cut = census_range::capture(
        c,
        key,
        request_claims::census_point::RootBinding {
            epoch: run.manifest.epoch,
            revision: run.manifest.root_revision,
            command: &run.manifest.root_command,
        },
        &mut |n| b.add(n),
    )?;
    let cursor = cut.initial()?;
    b.serialized(old)?;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.requests = Some(Stage {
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
    let mut stage = old.requests.clone().ok_or(Error::IntegrityFailed)?;
    if stage.complete() {
        return Ok(None);
    }
    let (after, facts) =
        census_range::read_page(c, key, &stage.cut, &stage.cursor, &mut |n| b.add(n))?;
    let page = Page {
        role: Role::RequestRelations,
        epoch: run.manifest.epoch,
        run: run.manifest.run,
        original_digest: stage.original_digest.clone(),
        cut_digest: pages::digest(&stage.cut)?,
        previous: stage.last_page.clone(),
        before: stage.cursor.clone(),
        after: after.clone(),
        facts,
    };
    if b.serialized(&page)? > 256 * 1024 {
        return Err(Error::InvalidInput);
    }
    stage.cursor = after;
    stage.pages = stage.pages.checked_add(1).ok_or(Error::InvalidInput)?;
    stage.last_page = Some(page.digest()?);
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.requests = Some(stage);
    record.request_page = Some(page);
    record.validate()?;
    Ok(Some(record))
}
