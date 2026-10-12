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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical: Option<Physical>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Physical {
    format: u32,
    references: u64,
    authenticated: u64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical_before: Option<Physical>,
    after: SurfaceCursor,
    fact: Fact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical: Option<physical::Observation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    following: Vec<Following>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Following {
    after: SurfaceCursor,
    fact: Fact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    physical: Option<physical::Observation>,
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.original_command)?;
        self.cut.validate_cursor(&self.cursor)?;
        if !hash(&self.original_digest)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || self.pages > self.cursor.count()
            || self.cursor.count() > self.pages.checked_mul(8).ok_or(Error::InvalidInput)?
            || (self.pages == 0) != self.last_page.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(physical) = &self.physical {
            if physical.format != 1
                || physical.references > self.cursor.count()
                || physical.authenticated > physical.references
            {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
    pub fn physical_references(&self) -> u64 {
        self.physical.as_ref().map_or(0, |p| p.references)
    }
    pub fn physical_authenticated(&self) -> u64 {
        self.physical.as_ref().map_or(0, |p| p.authenticated)
    }
    pub fn physical_blockers(&self) -> u64 {
        self.physical_references() - self.physical_authenticated()
    }
    pub fn physical_format(&self) -> Option<u32> {
        self.physical.as_ref().map(|p| p.format)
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
        validate_physical(s, &self.fact, self.physical.as_ref())?;
        let mut final_after = &self.after;
        if self.following.len() >= 8 {
            return Err(Error::IntegrityFailed);
        }
        for item in &self.following {
            validate_physical(s, &item.fact, item.physical.as_ref())?;
            item.fact
                .validate_transition(&s.cut, final_after, &item.after)?;
            final_after = &item.after;
        }
        match (&self.physical_before, &s.physical) {
            (Some(before), Some(after)) => {
                if before.format != 1
                    || before.references > self.before.count()
                    || before.authenticated > before.references
                {
                    return Err(Error::IntegrityFailed);
                }
                let mut expected = before.clone();
                for observation in self
                    .physical
                    .iter()
                    .chain(self.following.iter().filter_map(|v| v.physical.as_ref()))
                {
                    expected.references = expected
                        .references
                        .checked_add(1)
                        .ok_or(Error::InvalidInput)?;
                    expected.authenticated = expected
                        .authenticated
                        .checked_add(u64::from(observation.authenticated()))
                        .ok_or(Error::InvalidInput)?;
                }
                if expected != *after {
                    return Err(Error::IntegrityFailed);
                }
            }
            (None, None) => {}
            _ => return Err(Error::IntegrityFailed),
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
        physical: Some(Physical {
            format: 1,
            references: 0,
            authenticated: 0,
        }),
    });
    record.validate()?;
    Ok(record)
}
pub(super) fn next(
    blobs: Option<&BlobStore>,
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
    if stage.physical_format() != Some(1) {
        // Old native recipes remain readable byte-for-byte. Their absent
        // physical lane cannot become complete by resuming under newer code.
        return Err(Error::IntegrityFailed);
    }
    if stage.complete() {
        return Ok(None);
    }
    let (mut after, fact) = projection_resources::read_one(
        c,
        key,
        &stage.cut,
        &stage.cursor,
        &old.command(),
        &mut |n| b.add(n),
    )?;
    let physical = fact
        .as_ref()
        .map(|fact| observe(c, key, blobs, &stage.cut, &old.command(), fact, b))
        .transpose()?
        .flatten();
    let cut_digest = pages::digest(&stage.cut)?;
    let mut page = fact.map(|fact| Page {
        role: Role::ProjectionResources,
        epoch: run.manifest.epoch,
        run: run.manifest.run,
        original_digest: stage.original_digest.clone(),
        cut_digest,
        previous: stage.last_page.clone(),
        before: stage.cursor.clone(),
        physical_before: stage.physical.clone(),
        after: after.clone(),
        fact,
        physical,
        following: vec![],
    });
    if let Some(page) = &mut page {
        // The retained cut and every original are rechecked for each row.
        // Coalesce only bounded facts; no exception to byte/time limits or
        // missing-proof handling is permitted after a partial in-memory batch.
        while page.following.len() < 7
            && b.allow_batch_read()
            && !page.fact.is_reference()
            && page
                .following
                .last()
                .is_none_or(|item| !item.fact.is_reference())
        {
            let (next, fact) = projection_resources::read_one(
                c,
                key,
                &stage.cut,
                &after,
                &old.command(),
                &mut |n| b.add(n),
            )?;
            let Some(fact) = fact else {
                if !next.complete() {
                    return Err(Error::IntegrityFailed);
                }
                // A separate native terminal observation preserves the exact
                // final fact transition and original recovery identity.
                break;
            };
            let physical = observe(c, key, blobs, &stage.cut, &old.command(), &fact, b)?;
            page.following.push(Following {
                after: next.clone(),
                fact,
                physical,
            });
            after = next;
        }
    }
    if let Some(page) = &page {
        if b.serialized(page)? > 256 * 1024 {
            return Err(Error::InvalidInput);
        }
        let physical = stage.physical.as_mut().ok_or(Error::IntegrityFailed)?;
        for observation in page
            .physical
            .iter()
            .chain(page.following.iter().filter_map(|v| v.physical.as_ref()))
        {
            physical.references = physical
                .references
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            physical.authenticated = physical
                .authenticated
                .checked_add(u64::from(observation.authenticated()))
                .ok_or(Error::InvalidInput)?;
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

fn validate_physical(
    stage: &Stage,
    fact: &Fact,
    observation: Option<&physical::Observation>,
) -> Result<()> {
    if stage.physical.is_some() {
        if fact.is_reference() != observation.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(observation) = observation {
            observation.validate()?;
        }
    } else if observation.is_some() {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn observe(
    c: &Connection,
    key: &[u8; 32],
    blobs: Option<&BlobStore>,
    cut: &Cut,
    command: &str,
    fact: &Fact,
    b: &mut proof::Budget,
) -> Result<Option<physical::Observation>> {
    if !fact.is_reference() {
        return Ok(None);
    }
    let resource =
        projection_resources::authenticated_resource(c, key, cut, command, fact, &mut |n| {
            b.add(n)
        })?;
    physical::observe(key, blobs, resource, b).map(Some)
}
