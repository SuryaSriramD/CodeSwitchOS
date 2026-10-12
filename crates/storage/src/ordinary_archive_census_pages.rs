//! Closed source-fact records. None is census completeness or write authority.
use super::*;
const PAGE_BYTES: usize = 256 * 1024;
pub(super) const PAGE_FACTS: usize = 64;
const RUN_PREFIX: &str = "ordinary.archive.v1.census-run.";
const PAGE_PREFIX: &str = "ordinary.archive.v1.census-page.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    pub epoch: Uuid,
    pub run: Uuid,
    pub project: Uuid,
    pub freeze: ArchiveMigrationFreeze,
    pub root_revision: u64,
    pub root_command: String,
    pub source_count: u64,
    pub source_chain: String,
    pub source_guards: Vec<ProjectionGuard>,
    pub boundary_digest: String,
}
impl Manifest {
    pub fn key(&self) -> String {
        format!("{RUN_PREFIX}{}.{}", self.epoch, self.run)
    }
    pub fn validate(&self) -> Result<()> {
        self.freeze.manifest.validate()?;
        if self.epoch.is_nil()
            || self.run.is_nil()
            || self.project.is_nil()
            || self.epoch != self.freeze.manifest.epoch
            || self.root_revision == 0
            || !hash(&self.source_chain)
            || !hash(&self.boundary_digest)
            || self.source_guards.len() != 3
            || self.source_count
                != self
                    .freeze
                    .manifest
                    .journal
                    .through_revision
                    .checked_add(self.freeze.manifest.outbox_stages.through_revision)
                    .ok_or(Error::InvalidInput)?
        {
            return Err(Error::IntegrityFailed);
        }
        validate_id(&self.root_command)?;
        for (guard, expected) in
            self.source_guards
                .iter()
                .zip([STATE_KEY, identities::KEY, bodies::KEY])
        {
            if guard.key != expected {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Cursor {
    pub journal_after: u64,
    pub outbox_after: u64,
    pub ordinal: u64,
    pub verifying_source: bool,
    pub page_count: u64,
    pub item_count: u64,
    pub observed_sources: u64,
    pub source_chain: String,
    pub last_page: Option<String>,
}
impl Cursor {
    pub fn next(&self, manifest: &Manifest) -> Option<(SourceNamespace, u64)> {
        if self.journal_after < manifest.freeze.manifest.journal.through_revision {
            Some((SourceNamespace::Journal, self.journal_after + 1))
        } else if self.outbox_after < manifest.freeze.manifest.outbox_stages.through_revision {
            Some((SourceNamespace::OutboxStages, self.outbox_after + 1))
        } else {
            None
        }
    }
    fn validate(&self, manifest: &Manifest) -> Result<()> {
        if self.journal_after > manifest.freeze.manifest.journal.through_revision
            || self.outbox_after > manifest.freeze.manifest.outbox_stages.through_revision
            || (self.outbox_after > 0
                && self.journal_after != manifest.freeze.manifest.journal.through_revision)
            || self.observed_sources
                != self
                    .journal_after
                    .checked_add(self.outbox_after)
                    .ok_or(Error::InvalidInput)?
            || !hash(&self.source_chain)
            || self.last_page.as_ref().is_some_and(|v| !hash(v))
            || (self.page_count == 0) != self.last_page.is_none()
            || (self.next(manifest).is_none() && (self.ordinal != 0 || self.verifying_source))
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum FactKind {
    Header,
    Turn,
    Active,
    Handoff,
    Settlement,
    Policy,
    Proposal,
    Empty,
    RetainedInput,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Fact {
    pub ordinal: u64,
    pub kind: FactKind,
    pub locator_digest: String,
    pub item_digest: String,
    pub body_digest: Option<String>,
    pub body_bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Page {
    pub format: u32,
    pub epoch: Uuid,
    pub run: Uuid,
    pub source: ArchiveSourceReceipt,
    pub total_items: u64,
    pub first: u64,
    pub previous: Option<String>,
    pub facts: Vec<Fact>,
}
impl Page {
    pub fn digest(&self) -> Result<String> {
        digest(self)
    }
    pub fn key(&self) -> Result<String> {
        Ok(format!(
            "{PAGE_PREFIX}{}.{}.{}",
            self.epoch,
            self.run,
            self.digest()?
        ))
    }
    fn validate(&self, manifest: &Manifest) -> Result<()> {
        if self.format != 1
            || self.epoch != manifest.epoch
            || self.run != manifest.run
            || self.source.revision == 0
            || self.facts.is_empty()
            || self.facts.len() > PAGE_FACTS
            || self.total_items == 0
            || self.previous.as_ref().is_some_and(|v| !hash(v))
            || self
                .first
                .checked_add(self.facts.len() as u64)
                .is_none_or(|last| last > self.total_items)
            || serde_json::to_vec(self)?.len() > PAGE_BYTES
        {
            return Err(Error::IntegrityFailed);
        }
        validate_id(&self.source.command_id)?;
        let (through, limit, authority) = match self.source.namespace {
            SourceNamespace::Journal => (
                manifest.freeze.manifest.journal.through_revision,
                MAX_LEGACY_JOURNAL_SOURCE_BYTES,
                ArchiveSourceAuthority::ObservedLegacyReceipt,
            ),
            SourceNamespace::OutboxStages => (
                manifest.freeze.manifest.outbox_stages.through_revision,
                1024 * 1024,
                ArchiveSourceAuthority::InventoriedOriginal,
            ),
        };
        if self.source.revision > through
            || self.source.serialized_bytes == 0
            || self.source.serialized_bytes > limit
            || self.source.authority != authority
            || !hash(&self.source.raw_json_sha256)
            || !hash(&self.source.observed_request_hash)
        {
            return Err(Error::IntegrityFailed);
        }
        for (offset, fact) in self.facts.iter().enumerate() {
            if fact.ordinal != self.first + offset as u64
                || !hash(&fact.locator_digest)
                || !hash(&fact.item_digest)
                || fact.body_digest.as_ref().is_some_and(|v| !hash(v))
                || fact.body_digest.is_none() != (fact.body_bytes == 0)
            {
                return Err(Error::IntegrityFailed);
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub format: u32,
    pub manifest: Manifest,
    pub publication: Uuid,
    pub revision: u64,
    pub previous_command: Option<String>,
    pub cursor: Cursor,
    pub page: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originals: Option<originals::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_page: Option<originals::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surfaces: Option<surfaces::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_page: Option<surfaces::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_relations: Option<event_relations::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_page: Option<event_relations::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_resources: Option<projection_resources::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_page: Option<projection_resources::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<search::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_page: Option<search::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<requests::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_page: Option<requests::Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<commit_engine::execution_receipts::census_range::resume::CoreCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<files::Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_page: Option<files::Page>,
}
impl Record {
    pub fn command(&self) -> String {
        format!("archive-census:{}:{}", self.manifest.run, self.publication)
    }
    pub fn validate(&self) -> Result<()> {
        self.manifest.validate()?;
        self.cursor.validate(&self.manifest)?;
        if !matches!(self.format, 1 | 2)
            || self.publication.is_nil()
            || self.revision == 0
            || (self.revision == 1) != self.previous_command.is_none()
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(resume) = &self.resume {
            resume.validate()?;
            if self.format != 2
                || self.revision == 1
                || self.page.is_some()
                || self.original_page.is_some()
                || self.surface_page.is_some()
                || self.event_page.is_some()
                || self.projection_page.is_some()
                || self.search_page.is_some()
                || self.request_page.is_some()
                || self.file_page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if let Some(previous) = &self.previous_command {
            let prefix = format!("archive-census:{}:", self.manifest.run);
            let suffix = previous
                .strip_prefix(&prefix)
                .ok_or(Error::IntegrityFailed)?;
            let id = Uuid::parse_str(suffix).map_err(|_| Error::IntegrityFailed)?;
            if id.is_nil() || id.to_string() != suffix || previous == &self.command() {
                return Err(Error::IntegrityFailed);
            }
        }
        if self.cursor.page_count >= self.revision
            || self.cursor.item_count < self.cursor.page_count
            || self.cursor.item_count
                > self
                    .cursor
                    .page_count
                    .checked_mul(PAGE_FACTS as u64)
                    .ok_or(Error::InvalidInput)?
        {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.originals {
            stage.validate()?;
            if self.cursor.next(&self.manifest).is_some()
                || self.page.is_some()
                || self.revision == 1
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.original_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.original_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.surfaces {
            stage.validate()?;
            if !self
                .originals
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .complete()?
                || self.original_page.is_some()
                || self.page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.surface_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.surface_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.event_relations {
            stage.validate()?;
            if !self
                .surfaces
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .complete()
                || self.surface_page.is_some()
                || self.original_page.is_some()
                || self.page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.event_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.event_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.projection_resources {
            stage.validate()?;
            if !self
                .event_relations
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .complete()
                || self.event_page.is_some()
                || self.surface_page.is_some()
                || self.original_page.is_some()
                || self.page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.projection_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.projection_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.search {
            stage.validate()?;
            if !self
                .projection_resources
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .complete()
                || self.projection_page.is_some()
                || self.event_page.is_some()
                || self.surface_page.is_some()
                || self.original_page.is_some()
                || self.page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.search_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.search_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.requests {
            stage.validate()?;
            if !self
                .search
                .as_ref()
                .ok_or(Error::IntegrityFailed)?
                .complete()
                || self.search_page.is_some()
                || self.projection_page.is_some()
                || self.event_page.is_some()
                || self.surface_page.is_some()
                || self.original_page.is_some()
                || self.page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.request_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.request_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(stage) = &self.files {
            stage.validate()?;
            if self.format != 2
                || !self
                    .requests
                    .as_ref()
                    .ok_or(Error::IntegrityFailed)?
                    .complete()
                || self.page.is_some()
                || self.original_page.is_some()
                || self.surface_page.is_some()
                || self.event_page.is_some()
                || self.projection_page.is_some()
                || self.search_page.is_some()
                || self.request_page.is_some()
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(page) = &self.file_page {
                page.validate(&self.manifest, stage)?;
            }
        } else if self.file_page.is_some() {
            return Err(Error::IntegrityFailed);
        }
        if let Some(page) = &self.page {
            page.validate(&self.manifest)?;
            if self.revision == 1
                || self.cursor.last_page != Some(page.digest()?)
                || self.cursor.ordinal != page.first + page.facts.len() as u64
                || self.cursor.verifying_source != (self.cursor.ordinal == page.total_items)
                || self.cursor.next(&self.manifest)
                    != Some((page.source.namespace, page.source.revision))
            {
                return Err(Error::IntegrityFailed);
            }
        }
        if self.revision == 1 && (self.page.is_some() || self.cursor != initial(&self.manifest)?) {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
}
pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
pub(super) fn initial(manifest: &Manifest) -> Result<Cursor> {
    Ok(Cursor {
        source_chain: identities::initial(&manifest.freeze)?.observed_source_chain,
        ..Default::default()
    })
}
/// One bounded owned recipe, fixed before any SQL attempt. Recovered records
/// authenticate this recipe; they do not reconstruct a live pending attempt.
pub(super) struct Recipe {
    pub record: Record,
    pub key: String,
    pub command: String,
    value: Value,
    updates: Vec<ProjectionUpdate>,
    inventory: CommitInventory,
    guards: Vec<ProjectionGuard>,
}
impl Recipe {
    pub fn new(record: Record) -> Result<Self> {
        record.validate()?;
        let mut updates = record
            .page
            .as_ref()
            .map(|page| -> Result<ProjectionUpdate> {
                Ok(ProjectionUpdate {
                    key: page.key()?,
                    expected_revision: 0,
                    value: serde_json::to_value(page)?,
                })
            })
            .transpose()?
            .into_iter()
            .collect::<Vec<_>>();
        if let Some(page) = &record.original_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        let owner = application();
        if let Some(page) = &record.surface_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        if let Some(page) = &record.event_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        if let Some(page) = &record.search_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        if let Some(page) = &record.projection_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        if let Some(page) = &record.request_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        if let Some(page) = &record.file_page {
            updates.push(ProjectionUpdate {
                key: page.key()?,
                expected_revision: 0,
                value: serde_json::to_value(page)?,
            });
        }
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            events: vec![],
            companions: updates
                .iter()
                .map(|u| (u.key.clone(), owner.clone()))
                .collect(),
        };
        let mut guards = record.manifest.source_guards.clone();
        if let Some(resume) = &record.resume {
            guards.push(resume.guard());
        }
        let recipe = Self {
            key: record.manifest.key(),
            command: record.command(),
            value: serde_json::to_value(&record)?,
            record,
            updates,
            inventory,
            guards,
        };
        recipe.prepared()?;
        Ok(recipe)
    }
    pub fn prepared(&self) -> Result<commit_engine::PreparedCommit<'_>> {
        commit_engine::PreparedCommit::new(
            &self.key,
            self.record.revision - 1,
            &self.command,
            &self.value,
            &[],
            &self.updates,
            &self.guards,
            Some(&self.inventory),
            0,
        )
    }
    pub fn authenticate(
        &self,
        c: &Connection,
        material: &[u8; 32],
        charge: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<CommitResult> {
        // Full exact P/Q, original schemas, recipe and private footprint. The
        // original guards are historical bindings, not today's write guards.
        commit_engine::execution_receipts::authenticate_guarded_witness_charged(
            c,
            material,
            &self.prepared()?,
            charge,
        )?;
        commit_engine::execution_receipts::original_companion::charge_original(
            c,
            &self.key,
            &self.command,
            charge,
        )?;
        let proof = inventory::authenticated_command_projection_bounded_in(
            c,
            &self.key,
            &self.command,
            1024 * 1024,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if proof.projection != self.value
            || proof.result.revision != self.record.revision
            || proof.ownership != application().ownership
        {
            return Err(Error::IntegrityFailed);
        }
        for update in &self.updates {
            let length: usize = c.query_row(
                "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
                [&update.key],
                |r| r.get(0),
            )?;
            if length > PAGE_BYTES {
                return Err(Error::InvalidInput);
            }
            charge(length.checked_add(256).ok_or(Error::InvalidInput)?)?;
            let (revision, bytes, origin): (u64, String, String) = c.query_row(
                "SELECT p.revision,p.value_json,i.origin_command_id FROM projections p JOIN data_inventory_records i ON i.record_kind='projection' AND i.record_id=p.projection_key WHERE p.projection_key=?1",
                [&update.key], |r| Ok((r.get(0)?, text(r,1,PAGE_BYTES)?, text(r,2,256)?)))?;
            if revision != 1
                || origin != self.command
                || serde_json::from_str::<Value>(&bytes)? != update.value
                || inventory::projection_revision_with_ownership_in(c, &update.key)?
                    != Some((1, application().ownership))
            {
                return Err(Error::IntegrityFailed);
            }
        }
        charge(0)?;
        Ok(proof.result)
    }
}
