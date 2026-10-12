//! Actual retained filesystem observation lane. Even a fully read directory
//! retains uncertain/shared ownership and creates no cleanup authority.
use super::*;
use crate::blobs::inventory::{Entry, Outcome};
use commit_engine::execution_receipts::census_range::blob_owners::{
    self, Cursor as OwnerCursor, Fact as OwnerFact,
};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Active {
    entry: Entry,
    after: Option<OwnerCursor>,
    owners: u64,
    authenticated: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stage {
    format: u32,
    original: String,
    original_digest: String,
    directory: String,
    entries: u64,
    authenticated: u64,
    unattributed: u64,
    owner_facts: u64,
    complete: bool,
    active: Option<Active>,
    pages: u64,
    last_page: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Fact {
    Entry {
        entry: Entry,
    },
    Owner {
        fact: OwnerFact,
    },
    OwnershipUnresolved {
        public_references: u64,
        authenticated_references: u64,
    },
    End,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Page {
    format: u32,
    epoch: Uuid,
    run: Uuid,
    original_digest: String,
    directory: String,
    previous: Option<String>,
    ordinal: u64,
    fact: Fact,
}
impl Stage {
    pub(super) fn validate(&self) -> Result<()> {
        validate_id(&self.original)?;
        if self.format != 2
            || !hash(&self.original_digest)
            || !hash(&self.directory)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || (self.pages == 0) != self.last_page.is_none()
            || self.authenticated > self.entries
            || self.unattributed > self.entries
            || self.entries > self.pages
            || self.owner_facts > self.pages
            || (self.complete && self.active.is_some())
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(active) = &self.active {
            active.entry.validate()?;
            if active.authenticated > active.owners
                || (active.owners == 0) != active.after.is_none()
            {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
    pub(super) fn complete(&self) -> bool {
        self.complete
    }
    pub(super) fn entries(&self) -> u64 {
        self.entries
    }
    pub(super) fn authenticated(&self) -> u64 {
        self.authenticated
    }
    pub(super) fn unattributed(&self) -> u64 {
        self.unattributed
    }
    pub(super) fn owner_facts(&self) -> u64 {
        self.owner_facts
    }
}
impl Page {
    pub(super) fn key(&self) -> Result<String> {
        Ok(format!(
            "ordinary.archive.v1.census-page.{}.{}.{}",
            self.epoch,
            self.run,
            pages::digest(self)?
        ))
    }
    pub(super) fn validate(&self, m: &Manifest, s: &Stage) -> Result<()> {
        s.validate()?;
        if self.format != 2
            || self.epoch != m.epoch
            || self.run != m.run
            || self.original_digest != s.original_digest
            || self.directory != s.directory
            || self.ordinal != s.pages
            || self.ordinal == 0
            || s.last_page.as_ref() != Some(&pages::digest(self)?)
            || (self.ordinal == 1) != self.previous.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
        match &self.fact {
            Fact::Entry { entry } => {
                entry.validate()?;
                if s.active
                    .as_ref()
                    .is_none_or(|v| v.entry != *entry || v.owners != 0)
                {
                    return Err(Error::IntegrityFailed);
                }
            }
            Fact::Owner { fact } => {
                fact.validate()?;
                if s.active
                    .as_ref()
                    .is_none_or(|v| v.after.as_ref() != Some(&fact.cursor))
                {
                    return Err(Error::IntegrityFailed);
                }
            }
            Fact::OwnershipUnresolved {
                public_references,
                authenticated_references,
            } => {
                if s.active.is_some() || authenticated_references > public_references {
                    return Err(Error::IntegrityFailed);
                }
            }
            Fact::End => {
                if !s.complete || s.active.is_some() {
                    return Err(Error::IntegrityFailed);
                }
            }
        }
        Ok(())
    }
}
pub(super) fn begin(
    blobs: &BlobStore,
    key: &[u8; 32],
    run: &mut ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<Record> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    if old.format != 2
        || old.files.is_some()
        || !old
            .requests
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .complete()
    {
        return Err(Error::IntegrityFailed);
    }
    let inventory = blobs.open_inventory(key)?;
    let directory = inventory.binding()?;
    b.add(1024)?;
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.files = Some(Stage {
        format: 2,
        original: old.command(),
        original_digest: pages::digest(old)?,
        directory,
        entries: 0,
        authenticated: 0,
        unattributed: 0,
        owner_facts: 0,
        complete: false,
        active: None,
        pages: 0,
        last_page: None,
    });
    record.validate()?;
    run.files = Some(inventory);
    Ok(record)
}
pub(super) fn next(
    c: &Connection,
    key: &[u8; 32],
    run: &mut ArchiveSourceCensusRun,
    b: &mut proof::Budget,
) -> Result<Option<Record>> {
    let old = run.record.as_ref().ok_or(Error::IntegrityFailed)?;
    let mut stage = old.files.clone().ok_or(Error::IntegrityFailed)?;
    if stage.complete {
        return Ok(None);
    }
    let inventory = run
        .files
        .as_mut()
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    if inventory.binding()? != stage.directory {
        return Err(Error::IntegrityFailed);
    }
    let fact = if let Some(active) = stage.active.as_mut() {
        let owner = active
            .entry
            .reference
            .as_ref()
            .map(|reference| {
                blob_owners::next(c, key, reference, active.after.as_ref(), &mut |n| b.add(n))
            })
            .transpose()?
            .flatten();
        if let Some(fact) = owner {
            active.after = Some(fact.cursor.clone());
            active.owners = active.owners.checked_add(1).ok_or(Error::InvalidInput)?;
            active.authenticated = active
                .authenticated
                .checked_add(u64::from(fact.authenticated))
                .ok_or(Error::InvalidInput)?;
            stage.owner_facts = stage
                .owner_facts
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
            Fact::Owner { fact }
        } else {
            let active = stage.active.take().ok_or(Error::IntegrityFailed)?;
            if active.owners == 0 {
                stage.unattributed = stage
                    .unattributed
                    .checked_add(1)
                    .ok_or(Error::InvalidInput)?;
            }
            Fact::OwnershipUnresolved {
                public_references: active.owners,
                authenticated_references: active.authenticated,
            }
        }
    } else if let Some(entry) = inventory.next(key, &mut |n| b.add(n))? {
        stage.entries = stage.entries.checked_add(1).ok_or(Error::InvalidInput)?;
        stage.authenticated = stage
            .authenticated
            .checked_add(u64::from(entry.outcome == Outcome::Authenticated))
            .ok_or(Error::InvalidInput)?;
        stage.active = Some(Active {
            entry: entry.clone(),
            after: None,
            owners: 0,
            authenticated: 0,
        });
        Fact::Entry { entry }
    } else {
        stage.complete = true;
        Fact::End
    };
    if inventory.binding()? != stage.directory {
        return Err(Error::IntegrityFailed);
    }
    stage.pages = stage.pages.checked_add(1).ok_or(Error::InvalidInput)?;
    let page = Page {
        format: 2,
        epoch: run.manifest.epoch,
        run: run.manifest.run,
        original_digest: stage.original_digest.clone(),
        directory: stage.directory.clone(),
        previous: stage.last_page.clone(),
        ordinal: stage.pages,
        fact,
    };
    stage.last_page = Some(pages::digest(&page)?);
    let mut record = next_record(run, old.cursor.clone(), None)?;
    record.files = Some(stage);
    record.file_page = Some(page);
    record.validate()?;
    Ok(Some(record))
}
