//! One original source, loaded and checked in fixed slices. This cached content
//! cannot create an ArchiveMigrationItem, body publication or dispatch grant.
use super::*;
pub(super) struct CachedSource {
    pub receipt: ArchiveSourceReceipt,
    raw: Vec<u8>,
    pub value: Option<Value>,
    pub index: Option<source_owner::SourceItemIndex>,
    verify_offset: usize,
    verify_hash: Sha256,
}
impl CachedSource {
    pub fn new(receipt: ArchiveSourceReceipt) -> Self {
        Self {
            receipt,
            raw: Vec::new(),
            value: None,
            index: None,
            verify_offset: 0,
            verify_hash: Sha256::new(),
        }
    }
    pub fn total(&self) -> Result<u64> {
        if self.receipt.namespace == SourceNamespace::OutboxStages {
            return Ok(1);
        }
        Ok(self
            .index
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .locators
            .len() as u64)
    }
    pub fn ready(&self) -> bool {
        self.value.is_some()
    }
    fn part(&self, c: &Connection, offset: usize, b: &mut proof::Budget) -> Result<Vec<u8>> {
        let total =
            usize::try_from(self.receipt.serialized_bytes).map_err(|_| Error::InvalidInput)?;
        let count = total
            .checked_sub(offset)
            .ok_or(Error::IntegrityFailed)?
            .min(ARCHIVE_SOURCE_SEGMENT_BYTES);
        if count == 0 {
            return Err(Error::IntegrityFailed);
        }
        // Charge before SQLite copies the actual source BLOB into a Rust Vec.
        b.add(count)?;
        let part: Vec<u8> = c.query_row(
            "SELECT substr(CAST(projection_json AS BLOB),?2,?3) FROM commands WHERE command_id=?1",
            params![self.receipt.command_id, offset + 1, count],
            |r| r.get(0),
        )?;
        if part.len() != count {
            return Err(Error::IntegrityFailed);
        }
        b.add(0)?;
        Ok(part)
    }
    /// Each call performs either one source slice or one bounded parse/index.
    /// No control publication occurs until the initial complete hash matches.
    pub fn load(&mut self, c: &Connection, b: &mut proof::Budget) -> Result<()> {
        if self.ready() {
            return Ok(());
        }
        if (self.raw.len() as u64) < self.receipt.serialized_bytes {
            let part = self.part(c, self.raw.len(), b)?;
            self.raw.extend(part);
            b.add(0)?;
            return Ok(());
        }
        b.add(self.raw.len())?;
        if hex::encode(Sha256::digest(&self.raw)) != self.receipt.raw_json_sha256 {
            return Err(Error::IntegrityFailed);
        }
        let value: Value = serde_json::from_slice(&self.raw)?;
        if self.receipt.namespace == SourceNamespace::Journal {
            // Before constructing locator/UUID maps, conservatively reserve the
            // source's serialized index input plus the fixed maximum entry
            // overhead. Source remains bounded independently of page count.
            let estimate = index_allowance(&value)?;
            b.add(estimate)?;
            self.index = Some(source_owner::index(&value)?);
            #[cfg(test)]
            INDEX_BUILDS.with(|count| count.set(count.get() + 1));
        }
        self.value = Some(value);
        b.add(0)
    }
    pub fn page(
        &self,
        m: &pages::Manifest,
        cursor: &pages::Cursor,
        b: &mut proof::Budget,
    ) -> Result<pages::Page> {
        let total = self.total()?;
        let mut facts = Vec::new();
        let value = self.value.as_ref().ok_or(Error::IntegrityFailed)?;
        for ordinal in cursor.ordinal
            ..total.min(
                cursor
                    .ordinal
                    .checked_add(pages::PAGE_FACTS as u64)
                    .ok_or(Error::InvalidInput)?,
            )
        {
            let fact = if self.receipt.namespace == SourceNamespace::OutboxStages {
                b.serialized(value)?;
                pages::Fact {
                    ordinal,
                    kind: pages::FactKind::RetainedInput,
                    locator_digest: pages::digest(&(self.receipt.namespace, ordinal))?,
                    item_digest: pages::digest(value)?,
                    body_digest: None,
                    body_bytes: 0,
                }
            } else {
                let index = self.index.as_ref().ok_or(Error::IntegrityFailed)?;
                let locator = index
                    .locators
                    .get(ordinal as usize)
                    .ok_or(Error::IntegrityFailed)?;
                // Account the selected source before select_at clones/encodes
                // it. Header allowance includes all turns that header parsing
                // inspects; repeated page accesses pay again.
                let selected = selection(value, locator)?;
                let bytes = b.serialized(selected)?;
                b.add(bytes)?;
                let item = items::select_at(
                    value,
                    &m.freeze.manifest.digest()?,
                    locator.clone(),
                    total,
                    Some(&index.turn_owners),
                )?;
                let kind = match &item.kind {
                    ArchiveMigrationItemKind::ConversationHeader { .. } => pages::FactKind::Header,
                    ArchiveMigrationItemKind::Turn { .. } => pages::FactKind::Turn,
                    ArchiveMigrationItemKind::ActiveTurn { .. } => pages::FactKind::Active,
                    ArchiveMigrationItemKind::Domain { kind, .. } => match kind {
                        ArchiveDomainKind::Handoff => pages::FactKind::Handoff,
                        ArchiveDomainKind::SourceSettlement => pages::FactKind::Settlement,
                        ArchiveDomainKind::FailoverPolicy => pages::FactKind::Policy,
                        ArchiveDomainKind::ParallelProposal => pages::FactKind::Proposal,
                    },
                    ArchiveMigrationItemKind::EmptySource => pages::FactKind::Empty,
                };
                b.serialized(&(&item.kind, &item.locator))?;
                pages::Fact {
                    ordinal,
                    kind,
                    locator_digest: pages::digest(&item.locator)?,
                    item_digest: pages::digest(&item.kind)?,
                    body_digest: item
                        .canonical_body
                        .as_ref()
                        .map(|body| hex::encode(Sha256::digest(body))),
                    body_bytes: item
                        .canonical_body
                        .as_ref()
                        .map_or(0, |body| body.len() as u64),
                }
            };
            facts.push(fact);
        }
        let page = pages::Page {
            format: 1,
            epoch: m.epoch,
            run: m.run,
            source: self.receipt.clone(),
            total_items: total,
            first: cursor.ordinal,
            previous: cursor.last_page.clone(),
            facts,
        };
        b.serialized(&page)?;
        b.add(0)?;
        Ok(page)
    }
    pub fn verify_slice(&mut self, c: &Connection, b: &mut proof::Budget) -> Result<bool> {
        let part = self.part(c, self.verify_offset, b)?;
        self.verify_offset += part.len();
        self.verify_hash.update(&part);
        if self.verify_offset as u64 == self.receipt.serialized_bytes {
            if hex::encode(self.verify_hash.clone().finalize()) != self.receipt.raw_json_sha256 {
                return Err(Error::IntegrityFailed);
            }
            b.add(0)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
fn selection<'a>(value: &'a Value, locator: &ArchiveMigrationItemLocator) -> Result<&'a Value> {
    let selected = match locator {
        ArchiveMigrationItemLocator::ConversationHeader { conversation_index }
        | ArchiveMigrationItemLocator::ActiveTurn { conversation_index } => value
            .get("conversations")
            .and_then(|v| v.get(*conversation_index as usize)),
        ArchiveMigrationItemLocator::Turn {
            conversation_index,
            turn_index,
        } => value
            .get("conversations")
            .and_then(|v| v.get(*conversation_index as usize))
            .and_then(|v| v.get("turns"))
            .and_then(|v| v.get(*turn_index as usize)),
        ArchiveMigrationItemLocator::Domain { domain, map_key } => value
            .get(match domain {
                ArchiveDomainKind::Handoff => "handoffs",
                ArchiveDomainKind::SourceSettlement => "sourceSettlements",
                ArchiveDomainKind::FailoverPolicy => "failoverPolicies",
                ArchiveDomainKind::ParallelProposal => "proposals",
            })
            .and_then(|v| v.get(map_key)),
        ArchiveMigrationItemLocator::EmptySource => Some(value),
    };
    selected.ok_or(Error::IntegrityFailed)
}
fn index_allowance(value: &Value) -> Result<usize> {
    let mut total = 256usize;
    let mut add = |n: usize| -> Result<()> {
        total = total.checked_add(n).ok_or(Error::InvalidInput)?;
        if total > 64 * 1024 * 1024 {
            return Err(Error::InvalidInput);
        }
        Ok(())
    };
    for conversation in value
        .get("conversations")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?
    {
        let turns = conversation
            .get("turns")
            .and_then(Value::as_array)
            .ok_or(Error::IntegrityFailed)?
            .len();
        add(turns
            .checked_add(2)
            .and_then(|n| n.checked_mul(256))
            .ok_or(Error::InvalidInput)?)?;
    }
    for field in [
        "handoffs",
        "sourceSettlements",
        "failoverPolicies",
        "proposals",
    ] {
        if let Some(map) = value.get(field) {
            for key in map.as_object().ok_or(Error::IntegrityFailed)?.keys() {
                add(256usize.checked_add(key.len()).ok_or(Error::InvalidInput)?)?;
            }
        }
    }
    Ok(total)
}

#[cfg(test)]
thread_local! { static INDEX_BUILDS:std::cell::Cell<u64>=const {std::cell::Cell::new(0)}; }
#[cfg(test)]
pub(super) fn index_builds() -> u64 {
    INDEX_BUILDS.with(std::cell::Cell::get)
}
#[cfg(test)]
impl CachedSource {
    pub(super) fn test_part(&self, c: &Connection, b: &mut proof::Budget) -> Result<Vec<u8>> {
        self.part(c, 0, b)
    }
}
