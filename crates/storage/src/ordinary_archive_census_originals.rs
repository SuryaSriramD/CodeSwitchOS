//! Consumed historical original-chain stage. Global survivor relations remain
//! open even when this exact selected Q range has been read completely.
use super::*;
use commit_engine::execution_receipts::census_range::{self, RangeCursor, RangeCut, RangeFact};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stage {
    source_command: String,
    source_digest: String,
    cut: RangeCut,
    cursor: RangeCursor,
    pages: u64,
    last_page: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Role {
    OriginalChain,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Page {
    role: Role,
    epoch: Uuid,
    run: Uuid,
    source_digest: String,
    cut_digest: String,
    previous: Option<String>,
    before: RangeCursor,
    after: RangeCursor,
    facts: Vec<RangeFact>,
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.source_command)?;
        self.cut.validate()?;
        self.cut.complete(&self.cursor)?;
        if !hash(&self.source_digest)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || (self.pages == 0) != self.last_page.is_none()
            || (self.pages == 0) != (self.cursor.sequence() == 0)
            || self.pages > self.cursor.sequence()
            || self.cursor.sequence() > self.pages.checked_mul(64).ok_or(Error::InvalidInput)?
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    pub fn complete(&self) -> Result<bool> {
        self.cut.complete(&self.cursor)
    }
    pub fn count(&self) -> u64 {
        self.cursor.sequence()
    }
    pub fn terminal_sequence(&self) -> u64 {
        self.cut.terminal_sequence()
    }
    #[cfg(test)]
    pub(super) fn cut(&self) -> &RangeCut {
        &self.cut
    }
    pub fn page_count(&self) -> u64 {
        self.pages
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
    pub fn validate(&self, manifest: &Manifest, stage: &Stage) -> Result<()> {
        stage.validate()?;
        stage.cut.complete(&self.before)?;
        if self.epoch != manifest.epoch
            || self.run != manifest.run
            || self.source_digest != stage.source_digest
            || self.cut_digest != pages::digest(&stage.cut)?
            || self.facts.is_empty()
            || self.facts.len() > 64
            || self.previous.as_ref().is_some_and(|v| !hash(v))
            || (self.before.sequence() == 0) != self.previous.is_none()
            || self.before.sequence().checked_add(self.facts.len() as u64)
                != Some(self.after.sequence())
            || self.after != stage.cursor
            || stage.last_page != Some(self.digest()?)
            || serde_json::to_vec(self)?.len() > 256 * 1024
        {
            return Err(Error::IntegrityFailed);
        }
        for (index, fact) in self.facts.iter().enumerate() {
            fact.validate(self.before.sequence() + index as u64 + 1)?;
        }
        Ok(())
    }
}

/// First durable stage intent is separate from the first range-page read.
pub(super) fn begin(
    c: &Connection,
    key: &[u8; 32],
    run: &ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<Record> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    if old.cursor.next(&run.manifest).is_some() || old.originals.is_some() {
        return Err(Error::IntegrityFailed);
    }
    let cut = census_range::capture(c, key, &mut |n| b.add(n))?;
    let cursor = cut.initial();
    b.serialized(old)?;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.originals = Some(Stage {
        source_command: old.command(),
        source_digest: pages::digest(old)?,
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
    let mut stage = old.originals.clone().ok_or(Error::IntegrityFailed)?;
    if stage.complete()? {
        return Ok(None);
    }
    let (after, facts) =
        census_range::read_page(c, key, &stage.cut, &stage.cursor, 1, &mut |n| b.add(n))?;
    let page = Page {
        role: Role::OriginalChain,
        epoch: run.manifest.epoch,
        run: run.manifest.run,
        source_digest: stage.source_digest.clone(),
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
    record.originals = Some(stage);
    record.original_page = Some(page);
    record.validate()?;
    Ok(Some(record))
}
