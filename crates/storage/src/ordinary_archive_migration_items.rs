//! Exact observed-source item selection for the historical content copy pass.
//! No item, locator or mapped record grants dispatch or writer release.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ArchiveMigrationItemLocator {
    ConversationHeader {
        conversation_index: u64,
    },
    Turn {
        conversation_index: u64,
        turn_index: u64,
    },
    ActiveTurn {
        conversation_index: u64,
    },
    Domain {
        domain: ArchiveDomainKind,
        map_key: String,
    },
    EmptySource,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(
    tag = "itemKind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ArchiveMigrationItemKind {
    ConversationHeader {
        project_id: Uuid,
        conversation_id: Uuid,
        first_turn: Option<RequestIdentity>,
        last_turn_ordinal: u64,
        closed_through_ordinal: u64,
        title: String,
        provider: ArchiveProvider,
        updated_at: u64,
        phase: Option<ArchivePhase>,
    },
    Turn {
        identity: RequestIdentity,
        ordinal: u64,
        closed: bool,
    },
    /// The native mapper supplies independently observed owner state. There is
    /// deliberately no source-phase-derived active identity or empty default.
    ActiveTurn {
        project_id: Uuid,
        conversation_id: Uuid,
    },
    Domain {
        kind: ArchiveDomainKind,
        project_id: Option<Uuid>,
        record_id: Option<Uuid>,
        parent_turn_id: Option<Uuid>,
    },
    EmptySource,
}
/// An exact source selection. The final public handle will additionally bind
/// the authenticated body-copy cursor and carry a private keyed seal.
pub(super) struct SelectedItem {
    pub(super) locator: ArchiveMigrationItemLocator,
    pub(super) kind: ArchiveMigrationItemKind,
    pub(super) canonical_body: Option<Vec<u8>>,
    pub(super) total_items: u64,
}
fn uuid(text: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(text).map_err(|_| Error::IntegrityFailed)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Error::IntegrityFailed);
    }
    Ok(id)
}
fn id(value: &Value, key: &str) -> Result<Uuid> {
    uuid(
        value
            .get(key)
            .and_then(Value::as_str)
            .ok_or(Error::IntegrityFailed)?,
    )
}
fn phase(value: &Value) -> Result<ArchivePhase> {
    serde_json::from_value(value.get("phase").cloned().ok_or(Error::IntegrityFailed)?)
        .map_err(|_| Error::IntegrityFailed)
}
fn closed(value: ArchivePhase) -> bool {
    matches!(
        value,
        ArchivePhase::Completed
            | ArchivePhase::Failed
            | ArchivePhase::Stopped
            | ArchivePhase::Interrupted
    )
}
fn identity(manifest: &str, conversation: &Value, turn: &Value) -> Result<RequestIdentity> {
    let project = id(conversation, "projectId")?;
    let conversation = id(conversation, "id")?;
    let turn_id = id(turn, "id")?;
    let request = id(turn, "commandId")?;
    identities::identity(manifest, project, conversation, turn_id, request)
}
fn body(value: &Value) -> Result<Vec<u8>> {
    // Canonical source JSON retains absent optional/default fields. Native DTO
    // validation must not reserialize normalized defaults into this body.
    Ok(serde_json::to_vec(&canonical_value(value))?)
}
fn project_for_turn(conversations: &[Value], turn_id: Uuid) -> Result<Option<Uuid>> {
    let mut owner = None;
    for conversation in conversations {
        let turns = conversation
            .get("turns")
            .and_then(Value::as_array)
            .ok_or(Error::IntegrityFailed)?;
        for turn in turns {
            if id(turn, "id")? == turn_id {
                let project = id(conversation, "projectId")?;
                if owner.replace(project).is_some() {
                    return Err(Error::IntegrityFailed);
                }
            }
        }
    }
    Ok(owner)
}
fn domain_kind(
    kind: ArchiveDomainKind,
    key: &str,
    value: &Value,
    conversations: &[Value],
    owners: Option<&std::collections::BTreeMap<Uuid, Option<Uuid>>>,
) -> Result<ArchiveMigrationItemKind> {
    let owner_for_turn = |turn| match owners {
        Some(owners) => match owners.get(&turn) {
            Some(Some(project)) => Ok(Some(*project)),
            Some(None) => Err(Error::IntegrityFailed),
            None => Ok(None),
        },
        None => project_for_turn(conversations, turn),
    };
    let (project, record, parent) = match kind {
        ArchiveDomainKind::Handoff => {
            let record = uuid(key)?;
            if id(value, "id")? != record {
                return Err(Error::IntegrityFailed);
            }
            (Some(id(value, "projectId")?), Some(record), None)
        }
        ArchiveDomainKind::SourceSettlement => {
            let turn = uuid(key)?;
            let project = id(
                value.get("workingCopy").ok_or(Error::IntegrityFailed)?,
                "projectId",
            )?;
            if owner_for_turn(turn)?.is_some_and(|source| source != project) {
                return Err(Error::IntegrityFailed);
            }
            (Some(project), Some(turn), Some(turn))
        }
        ArchiveDomainKind::FailoverPolicy => {
            let project = uuid(key)?;
            (Some(project), Some(project), None)
        }
        ArchiveDomainKind::ParallelProposal => {
            let parent =
                records::legacy_proposal_parent(key).map_err(|_| Error::IntegrityFailed)?;
            let project = owner_for_turn(parent)?;
            let record = project
                .map(|project| legacy_proposal_domain_id(project, key))
                .transpose()?;
            (project, record, Some(parent))
        }
    };
    Ok(ArchiveMigrationItemKind::Domain {
        kind,
        project_id: project,
        record_id: record,
        parent_turn_id: parent,
    })
}
fn select_locator(source: &Value, ordinal: u64) -> Result<(ArchiveMigrationItemLocator, u64)> {
    let object = source.as_object().ok_or(Error::IntegrityFailed)?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "conversations" | "handoffs" | "sourceSettlements" | "failoverPolicies" | "proposals"
        )
    }) {
        return Err(Error::IntegrityFailed);
    }
    let conversations = object
        .get("conversations")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?;
    let mut count = 0u64;
    let mut selected = None;
    for (conversation_index, conversation) in conversations.iter().enumerate() {
        let turns = conversation
            .get("turns")
            .and_then(Value::as_array)
            .ok_or(Error::IntegrityFailed)?;
        if ordinal == count {
            selected = Some(ArchiveMigrationItemLocator::ConversationHeader {
                conversation_index: conversation_index as u64,
            });
        }
        count = count.checked_add(1).ok_or(Error::InvalidInput)?;
        for turn_index in 0..turns.len() {
            if ordinal == count {
                selected = Some(ArchiveMigrationItemLocator::Turn {
                    conversation_index: conversation_index as u64,
                    turn_index: turn_index as u64,
                });
            }
            count = count.checked_add(1).ok_or(Error::InvalidInput)?;
        }
        if ordinal == count {
            selected = Some(ArchiveMigrationItemLocator::ActiveTurn {
                conversation_index: conversation_index as u64,
            });
        }
        count = count.checked_add(1).ok_or(Error::InvalidInput)?;
    }
    for (field, kind) in [
        ("handoffs", ArchiveDomainKind::Handoff),
        ("sourceSettlements", ArchiveDomainKind::SourceSettlement),
        ("failoverPolicies", ArchiveDomainKind::FailoverPolicy),
        ("proposals", ArchiveDomainKind::ParallelProposal),
    ] {
        if let Some(map) = object.get(field) {
            let map = map.as_object().ok_or(Error::IntegrityFailed)?;
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            for key in keys {
                if ordinal == count {
                    selected = Some(ArchiveMigrationItemLocator::Domain {
                        domain: kind,
                        map_key: key.clone(),
                    });
                }
                count = count.checked_add(1).ok_or(Error::InvalidInput)?;
            }
        }
    }
    if count == 0 && ordinal == 0 {
        return Ok((ArchiveMigrationItemLocator::EmptySource, 1));
    }
    Ok((selected.ok_or(Error::InvalidInput)?, count))
}
pub(super) fn source_item_count(source: &Value) -> Result<u64> {
    select_locator(source, 0).map(|(_, count)| count)
}
fn select(source: &Value, manifest: &str, ordinal: u64) -> Result<SelectedItem> {
    if !hash(manifest) {
        return Err(Error::InvalidInput);
    }
    let (locator, total_items) = select_locator(source, ordinal)?;
    select_at(source, manifest, locator, total_items, None)
}
pub(super) fn select_at(
    source: &Value,
    manifest: &str,
    locator: ArchiveMigrationItemLocator,
    total_items: u64,
    owners: Option<&std::collections::BTreeMap<Uuid, Option<Uuid>>>,
) -> Result<SelectedItem> {
    let conversations = source
        .get("conversations")
        .and_then(Value::as_array)
        .ok_or(Error::IntegrityFailed)?;
    let conversation = |index: u64| {
        conversations
            .get(index as usize)
            .ok_or(Error::IntegrityFailed)
    };
    let (kind, canonical_body) = match &locator {
        ArchiveMigrationItemLocator::ConversationHeader { conversation_index } => {
            let value = conversation(*conversation_index)?;
            let turns = value
                .get("turns")
                .and_then(Value::as_array)
                .ok_or(Error::IntegrityFailed)?;
            let first_turn = turns
                .first()
                .map(|turn| identity(manifest, value, turn))
                .transpose()?;
            let mut through = 0;
            let mut last_phase = None;
            for (index, turn) in turns.iter().enumerate() {
                let current = phase(turn)?;
                if index as u64 == through && closed(current) {
                    through += 1;
                }
                last_phase = Some(current);
            }
            let provider = value
                .get("provider")
                .map(|value| {
                    serde_json::from_value(value.clone()).map_err(|_| Error::IntegrityFailed)
                })
                .transpose()?
                .unwrap_or(ArchiveProvider::Codex);
            let title = value
                .get("title")
                .and_then(Value::as_str)
                .ok_or(Error::IntegrityFailed)?
                .to_owned();
            let updated_at = value
                .get("updatedAt")
                .and_then(Value::as_u64)
                .ok_or(Error::IntegrityFailed)?;
            let mut header = serde_json::Map::new();
            for (key, value) in value.as_object().ok_or(Error::IntegrityFailed)? {
                if key != "turns" {
                    header.insert(key.clone(), value.clone());
                }
            }
            (
                ArchiveMigrationItemKind::ConversationHeader {
                    project_id: id(value, "projectId")?,
                    conversation_id: id(value, "id")?,
                    first_turn,
                    last_turn_ordinal: turns.len() as u64,
                    closed_through_ordinal: through,
                    title,
                    provider,
                    updated_at,
                    phase: last_phase,
                },
                Some(body(&Value::Object(header))?),
            )
        }
        ArchiveMigrationItemLocator::Turn {
            conversation_index,
            turn_index,
        } => {
            let value = conversation(*conversation_index)?;
            let turn = value
                .get("turns")
                .and_then(Value::as_array)
                .and_then(|turns| turns.get(*turn_index as usize))
                .ok_or(Error::IntegrityFailed)?;
            (
                ArchiveMigrationItemKind::Turn {
                    identity: identity(manifest, value, turn)?,
                    ordinal: *turn_index + 1,
                    closed: closed(phase(turn)?),
                },
                Some(body(turn)?),
            )
        }
        ArchiveMigrationItemLocator::ActiveTurn { conversation_index } => {
            let value = conversation(*conversation_index)?;
            (
                ArchiveMigrationItemKind::ActiveTurn {
                    project_id: id(value, "projectId")?,
                    conversation_id: id(value, "id")?,
                },
                None,
            )
        }
        ArchiveMigrationItemLocator::Domain { domain, map_key } => {
            let field = match domain {
                ArchiveDomainKind::Handoff => "handoffs",
                ArchiveDomainKind::SourceSettlement => "sourceSettlements",
                ArchiveDomainKind::FailoverPolicy => "failoverPolicies",
                ArchiveDomainKind::ParallelProposal => "proposals",
            };
            let value = source
                .get(field)
                .and_then(Value::as_object)
                .and_then(|map| map.get(map_key))
                .ok_or(Error::IntegrityFailed)?;
            (
                domain_kind(*domain, map_key, value, conversations, owners)?,
                Some(body(value)?),
            )
        }
        ArchiveMigrationItemLocator::EmptySource => (ArchiveMigrationItemKind::EmptySource, None),
    };
    Ok(SelectedItem {
        locator,
        kind,
        canonical_body,
        total_items,
    })
}

/// A bounded, native in-memory view of one observed legacy item. It cannot be
/// constructed from renderer input, cloned, or deserialized. This read handle
/// alone supplies no body-copy advancement, activation, Fresh, or owner release.
pub struct ArchiveMigrationItem {
    manifest_digest: String,
    source: ArchiveSourceReceipt,
    ordinal: u64,
    selected: SelectedItem,
    seal: Vec<u8>,
    cached: bool,
}
impl ArchiveMigrationItem {
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }
    pub fn source(&self) -> &ArchiveSourceReceipt {
        &self.source
    }
    pub fn ordinal(&self) -> u64 {
        self.ordinal
    }
    pub fn locator(&self) -> &ArchiveMigrationItemLocator {
        &self.selected.locator
    }
    pub fn kind(&self) -> &ArchiveMigrationItemKind {
        &self.selected.kind
    }
    pub fn canonical_body(&self) -> Option<&[u8]> {
        self.selected.canonical_body.as_deref()
    }
    pub fn total_items(&self) -> u64 {
        self.selected.total_items
    }
    pub(in crate::ordinary_archive) fn mac(&self, key: &[u8; 32]) -> Result<Hmac<Sha256>> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
        mac.update(b"CodeSwitchOS/ordinary-archive/source-item/v1\0");
        let body_digest = self
            .canonical_body()
            .map(|body| hex::encode(Sha256::digest(body)));
        mac.update(&serde_json::to_vec(&(
            &self.manifest_digest,
            &self.source,
            self.ordinal,
            self.cached,
            &self.selected.locator,
            &self.selected.kind,
            self.selected.total_items,
            body_digest,
        ))?);
        Ok(mac)
    }
}
pub(in crate::ordinary_archive) fn open_in(
    c: &Connection,
    key: &[u8; 32],
    revision: u64,
    ordinal: u64,
) -> Result<ArchiveMigrationItem> {
    if inventory::authenticated_latest_projection_in(c, "ordinary.archive.v1.activation")?.is_some()
    {
        return Err(Error::InvalidInput);
    }
    let freeze = super::read(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    reconstruct_observed(c, key, &freeze, revision, ordinal)
}
/// Historical content reconstruction only, for authenticated blocker-control
/// replay. Activation closes the producer but does not erase its original
/// quarantined item. The caller still checks the owning original item digest.
/// Any attempted producer use re-enters open_in and its activation refusal.
pub(in crate::ordinary_archive) fn open_for_accounting(
    c: &Connection,
    key: &[u8; 32],
    expected_freeze: &ArchiveMigrationFreeze,
    expected_source: &ArchiveSourceReceipt,
    ordinal: u64,
) -> Result<ArchiveMigrationItem> {
    let freeze = super::read(c, key)?.ok_or(Error::RequestClaimArchiveUnavailable)?;
    if &freeze != expected_freeze || expected_source.namespace != SourceNamespace::Journal {
        return Err(Error::IntegrityFailed);
    }
    let item = reconstruct_observed(c, key, &freeze, expected_source.revision, ordinal)?;
    if item.source() != expected_source {
        return Err(Error::IntegrityFailed);
    }
    Ok(item)
}
fn reconstruct_observed(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    revision: u64,
    ordinal: u64,
) -> Result<ArchiveMigrationItem> {
    verify_head(
        c,
        freeze.journal_original.as_ref(),
        SourceNamespace::Journal,
    )?;
    verify_head(
        c,
        freeze.outbox_original.as_ref(),
        SourceNamespace::OutboxStages,
    )?;
    let (_, progress) = identities::read_checkpoint(c, key, freeze)?;
    if !progress.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let source = observations::read(c, key, freeze, SourceNamespace::Journal, revision)?
        .ok_or(Error::RequestClaimArchiveUnavailable)?;
    let proof = sources::capture_in(
        c,
        key,
        SourceNamespace::Journal,
        &source.command_id,
        revision,
    )?;
    if proof.receipt() != &source {
        return Err(Error::IntegrityFailed);
    }
    let value = sources::json_in(c, key, &proof)?;
    let digest = freeze.manifest.digest()?;
    let selected = select(&value, &digest, ordinal)?;
    let mut item = ArchiveMigrationItem {
        manifest_digest: digest,
        source,
        ordinal,
        selected,
        seal: vec![],
        cached: false,
    };
    item.seal = item.mac(key)?.finalize().into_bytes().to_vec();
    Ok(item)
}
pub(in crate::ordinary_archive) fn validate_in(
    c: &Connection,
    key: &[u8; 32],
    item: &ArchiveMigrationItem,
) -> Result<()> {
    item.mac(key)?
        .verify_slice(&item.seal)
        .map_err(|_| Error::IntegrityFailed)?;
    if item.cached {
        source_owner::validate_cached_item_metadata(c, key, item)?;
        return Ok(());
    }
    let current = open_in(c, key, item.source.revision, item.ordinal)?;
    if current.manifest_digest != item.manifest_digest
        || current.source != item.source
        || current.selected.locator != item.selected.locator
        || current.selected.kind != item.selected.kind
        || current.selected.canonical_body != item.selected.canonical_body
        || current.selected.total_items != item.selected.total_items
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
impl ArchiveMigrationItem {
    pub(in crate::ordinary_archive) fn cached(&self) -> bool {
        self.cached
    }
    pub(super) fn from_cached_source(
        key: &[u8; 32],
        manifest: String,
        source: ArchiveSourceReceipt,
        ordinal: u64,
        selected: SelectedItem,
    ) -> Result<Self> {
        let mut item = Self {
            manifest_digest: manifest,
            source,
            ordinal,
            selected,
            seal: vec![],
            cached: true,
        };
        item.seal = item.mac(key)?.finalize().into_bytes().to_vec();
        Ok(item)
    }
}
impl Store {
    /// Returns one source item after every historical request identity has been
    /// reserved. The native mapper must validate its own full DTO against these
    /// exact canonical source bytes, preserving absent optional/default fields.
    /// An indivisible item may exceed the 8 MiB publication budget; it remains
    /// readable within the 16 MiB source bound and must be quarantined, not split
    /// into an invented accepted turn or silently skipped.
    pub fn open_archive_migration_item(
        &self,
        dispatch: &DispatchGuard<'_>,
        journal_revision: u64,
        item_ordinal: u64,
    ) -> Result<ArchiveMigrationItem> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let item = open_in(&tx, &self.key, journal_revision, item_ordinal)?;
        tx.commit()?;
        Ok(item)
    }
    /// Rechecks the original observation and keyed exact item. Uncached items
    /// reread bytes; cached items recheck retained metadata and defer a complete
    /// source rehash to source completion. Success supplies no cursor advance,
    /// publication, activation, or execution authority.
    pub fn validate_archive_migration_item(
        &self,
        dispatch: &DispatchGuard<'_>,
        item: &ArchiveMigrationItem,
    ) -> Result<()> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        validate_in(&tx, &self.key, item)?;
        tx.commit()?;
        Ok(())
    }
}
#[cfg(test)]
#[path = "ordinary_archive_migration_items_tests.rs"]
mod tests;
