//! Typed records for bounded atomic publication. Their bodies remain project
//! content, and none of these serializable records carries native freshness.
use super::*;

pub const INDEXED_RECORD_FORMAT: u32 = 2;
pub const MAX_PUBLICATION_RECORDS: usize = 8;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveProvider {
    Codex,
    Claude,
}
impl ArchiveProvider {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ArchivePhase {
    Queued,
    Preparing,
    Running,
    Completed,
    Failed,
    Stopping,
    Stopped,
    Interrupted,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogMetadata {
    pub title: String,
    pub provider: ArchiveProvider,
    pub updated_at: u64,
    pub phase: Option<ArchivePhase>,
    pub needs_attention: bool,
}
impl CatalogMetadata {
    pub fn validate(&self) -> Result<()> {
        if self.title.len() > 1024 || self.updated_at > i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}

/// Catalog fields are part of the original authenticated record. Index columns
/// are derived from this value, never accepted as independent caller locators.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IndexedConversationRecord {
    pub format: u32,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub body: BlobRef,
    pub catalog: CatalogMetadata,
    pub last_turn_ordinal: u64,
    pub first_turn: Option<RequestIdentity>,
    /// Monotonic closed history. Appending a turn does not invalidate an older
    /// page pinned to its original through ordinal.
    pub closed_through_ordinal: u64,
    /// Invalidate closed pages only for lifecycle/epoch or history redaction,
    /// never because an active response's body was updated.
    pub redaction_generation: u64,
}
impl IndexedConversationRecord {
    pub fn validate(&self) -> Result<()> {
        indexed_format(self.format)?;
        ConversationRecord {
            format: FORMAT,
            project_id: self.project_id,
            conversation_id: self.conversation_id,
            body: self.body.clone(),
        }
        .validate()?;
        self.catalog.validate()?;
        if self.last_turn_ordinal > i64::MAX as u64
            || self.closed_through_ordinal > self.last_turn_ordinal
            || self.first_turn.is_none() != (self.last_turn_ordinal == 0)
            || self.redaction_generation == 0
            || self.redaction_generation > i64::MAX as u64
        {
            return Err(Error::InvalidInput);
        }
        if let Some(first) = &self.first_turn {
            first.validate()?;
            if first.project_id != self.project_id || first.conversation_id != self.conversation_id
            {
                return Err(Error::InvalidInput);
            }
        }
        Ok(())
    }
    pub fn key(&self) -> String {
        conversation_key(self.project_id, self.conversation_id)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IndexedTurnRecord {
    pub format: u32,
    pub identity: RequestIdentity,
    pub body: BlobRef,
    pub ordinal: u64,
    pub closed: bool,
}
impl IndexedTurnRecord {
    pub fn validate(&self) -> Result<()> {
        indexed_format(self.format)?;
        self.identity.validate()?;
        body(&self.body)?;
        if self.ordinal == 0 || self.ordinal > i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    pub fn key(&self) -> String {
        self.identity.turn_key()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveTurnRecord {
    pub format: u32,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub identity: Option<RequestIdentity>,
}
impl ActiveTurnRecord {
    pub fn validate(&self) -> Result<()> {
        indexed_format(self.format)?;
        if self.project_id.is_nil() || self.conversation_id.is_nil() {
            return Err(Error::InvalidInput);
        }
        if let Some(identity) = &self.identity {
            identity.validate()?;
            if identity.project_id != self.project_id
                || identity.conversation_id != self.conversation_id
            {
                return Err(Error::InvalidInput);
            }
        }
        Ok(())
    }
    pub fn key(&self) -> String {
        format!(
            "{NAMESPACE}active.{}.{}",
            self.project_id, self.conversation_id
        )
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveDomainKind {
    Handoff,
    SourceSettlement,
    FailoverPolicy,
    ParallelProposal,
}
impl ArchiveDomainKind {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Handoff => "handoff",
            Self::SourceSettlement => "settlement",
            Self::FailoverPolicy => "policy",
            Self::ParallelProposal => "proposal",
        }
    }
}
/// Native consumers validate the bounded domain DTO before staging the body.
/// Namespace and ownership are fixed by this closed kind, never supplied paths.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveLegacyDomainSource {
    pub manifest_digest: String,
    pub source: ArchiveSourceReceipt,
    pub item_ordinal: u64,
    pub original_key: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveDomainRecord {
    pub format: u32,
    pub kind: ArchiveDomainKind,
    pub project_id: Uuid,
    pub id: Uuid,
    pub body: BlobRef,
    /// Project-owned exact legacy locator, never protected global metadata.
    /// Absent for live bodies; populated only by historical source publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_source: Option<ArchiveLegacyDomainSource>,
}
impl ArchiveDomainRecord {
    pub fn validate(&self) -> Result<()> {
        indexed_format(self.format)?;
        if self.project_id.is_nil() || self.id.is_nil() {
            return Err(Error::InvalidInput);
        }
        if let Some(legacy) = &self.legacy_source {
            if !hash(&legacy.manifest_digest)
                || legacy.source.namespace != SourceNamespace::Journal
                || legacy.source.authority != ArchiveSourceAuthority::ObservedLegacyReceipt
                || legacy.source.revision == 0
                || legacy.source.serialized_bytes == 0
                || legacy.source.serialized_bytes > MAX_LEGACY_JOURNAL_SOURCE_BYTES
                || !hash(&legacy.source.raw_json_sha256)
                || !hash(&legacy.source.observed_request_hash)
                || legacy.source.command_id.is_empty()
                || legacy.source.command_id.len() > 256
            {
                return Err(Error::InvalidInput);
            }
            let expected = if self.kind == ArchiveDomainKind::ParallelProposal {
                legacy_proposal_domain_id(self.project_id, &legacy.original_key)?
            } else {
                let id = Uuid::parse_str(&legacy.original_key).map_err(|_| Error::InvalidInput)?;
                if id.to_string() != legacy.original_key {
                    return Err(Error::InvalidInput);
                }
                id
            };
            if expected != self.id
                || (self.kind == ArchiveDomainKind::FailoverPolicy && self.id != self.project_id)
            {
                return Err(Error::InvalidInput);
            }
        }
        body(&self.body)
    }
    pub fn key(&self) -> String {
        format!(
            "{NAMESPACE}{}.{}.{}",
            self.kind.key(),
            self.project_id,
            self.id
        )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ArchiveRecordChange {
    Conversation {
        expected_revision: u64,
        record: IndexedConversationRecord,
    },
    Turn {
        expected_revision: u64,
        record: IndexedTurnRecord,
    },
    ActiveTurn {
        expected_revision: u64,
        record: ActiveTurnRecord,
    },
    Domain {
        expected_revision: u64,
        record: ArchiveDomainRecord,
    },
}
impl ArchiveRecordChange {
    pub fn validate(&self) -> Result<()> {
        if self.expected_revision() >= i64::MAX as u64 {
            return Err(Error::InvalidInput);
        }
        match self {
            Self::Conversation { record, .. } => record.validate(),
            Self::Turn { record, .. } => record.validate(),
            Self::ActiveTurn { record, .. } => record.validate(),
            Self::Domain { record, .. } => record.validate(),
        }
    }
    pub fn expected_revision(&self) -> u64 {
        match self {
            Self::Conversation {
                expected_revision, ..
            }
            | Self::Turn {
                expected_revision, ..
            }
            | Self::ActiveTurn {
                expected_revision, ..
            }
            | Self::Domain {
                expected_revision, ..
            } => *expected_revision,
        }
    }
    pub fn key(&self) -> String {
        match self {
            Self::Conversation { record, .. } => record.key(),
            Self::Turn { record, .. } => record.key(),
            Self::ActiveTurn { record, .. } => record.key(),
            Self::Domain { record, .. } => record.key(),
        }
    }
    pub fn project_id(&self) -> Uuid {
        match self {
            Self::Conversation { record, .. } => record.project_id,
            Self::Turn { record, .. } => record.identity.project_id,
            Self::ActiveTurn { record, .. } => record.project_id,
            Self::Domain { record, .. } => record.project_id,
        }
    }
    pub(super) fn body(&self) -> Option<&BlobRef> {
        match self {
            Self::Conversation { record, .. } => Some(&record.body),
            Self::Turn { record, .. } => Some(&record.body),
            Self::ActiveTurn { .. } => None,
            Self::Domain { record, .. } => Some(&record.body),
        }
    }
    pub(super) fn value(&self) -> Result<Value> {
        Ok(match self {
            Self::Conversation { record, .. } => serde_json::to_value(record)?,
            Self::Turn { record, .. } => serde_json::to_value(record)?,
            Self::ActiveTurn { record, .. } => serde_json::to_value(record)?,
            Self::Domain { record, .. } => serde_json::to_value(record)?,
        })
    }
    pub(super) fn attribution(&self) -> InventoryAttribution {
        match self.body() {
            Some(reference) => content(self.project_id(), reference),
            None => InventoryAttribution::project(self.project_id().to_string()),
        }
    }
}

fn indexed_format(format: u32) -> Result<()> {
    if format != INDEXED_RECORD_FORMAT {
        Err(Error::InvalidInput)
    } else {
        Ok(())
    }
}

/// Stable archive key for a legacy proposal map entry. The native caller must
/// authenticate the project and original parent run independently; this hash
/// is only an identifier and never supplies ownership or execution authority.
/// The complete opaque native request suffix is significant, including colons.
pub(super) fn legacy_proposal_parent(original_key: &str) -> Result<Uuid> {
    let (parent, request) = original_key.split_once(':').ok_or(Error::InvalidInput)?;
    let parent_id = Uuid::parse_str(parent).map_err(|_| Error::InvalidInput)?;
    if parent_id.is_nil()
        || parent_id.to_string() != parent
        || request.is_empty()
        || request.len() > 256
    {
        return Err(Error::InvalidInput);
    }
    Ok(parent_id)
}
pub fn legacy_proposal_domain_id(project: Uuid, original_key: &str) -> Result<Uuid> {
    if project.is_nil() {
        return Err(Error::InvalidInput);
    }
    legacy_proposal_parent(original_key)?;
    let digest = Sha256::digest(serde_json::to_vec(&(
        "CodeSwitchOS/ordinary-archive/legacy-proposal-id/v1",
        project,
        original_key,
    ))?);
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    // RFC variant, version 8 identifies this application-defined SHA256 scheme.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(bytes))
}
#[cfg(test)]
mod legacy_key_tests {
    use super::*;
    #[test]
    fn proposal_key_mapping_preserves_opaque_suffix_and_project_scope() {
        let project = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        let key = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb:tool:request/opaque";
        let id = legacy_proposal_domain_id(project, key).unwrap();
        assert_eq!(id.to_string(), "2df31179-bf67-807d-83ab-d2dbbe284d19");
        assert_eq!(id, legacy_proposal_domain_id(project, key).unwrap());
        assert_ne!(id, legacy_proposal_domain_id(Uuid::new_v4(), key).unwrap());
        assert_ne!(
            id,
            legacy_proposal_domain_id(
                project,
                "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb:tool:request/other"
            )
            .unwrap()
        );
        for invalid in [
            "not-a-parent:opaque",
            "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb:",
            "00000000-0000-0000-0000-000000000000:opaque",
        ] {
            assert!(matches!(
                legacy_proposal_domain_id(project, invalid),
                Err(Error::InvalidInput)
            ));
        }
        assert!(legacy_proposal_domain_id(
            project,
            &format!("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb:{}", "x".repeat(257))
        )
        .is_err());
        assert!(legacy_proposal_domain_id(Uuid::nil(), key).is_err());
    }
}
