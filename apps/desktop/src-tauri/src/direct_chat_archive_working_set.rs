//! Bounded native working data, never an owner or a freshness oracle. Callers
//! supply authorized exact reads and must still recheck them at publication.
//! The byte limit counts retained canonical bytes/metadata, not exact resident
//! heap usage of interpreted DTOs. Transcript pages/auxiliary maps are absent.
//! Pins retain cache data only; dropping one neither settles nor cancels an execution owner.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveActiveTurnView, ExactRequestRead, IndexedConversationRecord, IndexedTurnRecord,
    ProtectedRequestRecord, RequestProvenance, TurnRecord,
};
use std::sync::Arc;

const ENTRY_METADATA_BYTES: usize = 128;

#[path = "direct_chat_archive_load.rs"]
pub(crate) mod load;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct WorkingScope {
    pub project: Uuid,
    pub conversation: Uuid,
}
impl WorkingScope {
    fn matches(self, identity: &RequestIdentity) -> bool {
        identity.project_id == self.project && identity.conversation_id == self.conversation
    }
}
/// None means an unavailable component, never an empty conversation/owner.
pub(crate) struct WorkingObservation {
    pub scope: WorkingScope,
    pub content: Option<(ArchiveConversationView, ArchiveLatestTurnView)>,
    pub active: Option<ArchiveActiveTurnView>,
    pub active_request: Option<ExactRequestRead>,
}
struct WorkingContent {
    header: ArchiveConversationView,
    latest: ArchiveLatestTurnView,
    decoded_header: ConversationHeader,
    decoded_latest: Option<Turn>,
}
struct OriginalBody {
    request: ProtectedRequestRecord,
    record: TurnRecord,
    body: HistoricalBody<Turn>,
}
#[derive(Clone, Serialize)]
struct ContentWatermark {
    header: IndexedConversationRecord,
    epoch: Uuid,
    lifecycle_revision: u64,
    revision: u64,
    latest: Option<(u64, IndexedTurnRecord)>,
}
impl ContentWatermark {
    fn from_content(c: &WorkingContent) -> Self {
        Self {
            header: c.header.record.clone(),
            epoch: c.header.epoch,
            lifecycle_revision: c.header.lifecycle_revision,
            revision: c.header.revision,
            latest: c
                .latest
                .turn
                .as_ref()
                .map(|turn| (turn.revision, turn.record.clone())),
        }
    }
}
fn active_watermark_bytes(view: &ArchiveActiveTurnView) -> Result<usize> {
    metadata_bytes(&(
        &view.record,
        view.epoch,
        view.lifecycle_revision,
        view.revision,
    ))
}
pub(crate) struct WorkingEntry {
    scope: WorkingScope,
    content: Option<WorkingContent>,
    active: Option<ArchiveActiveTurnView>,
    active_body: Option<OriginalBody>,
    canonical_bytes: usize,
    // Last observed metadata survives an unavailable component, but is never
    // exposed as current content/owner state. This fences late stale hydration.
    content_watermark: Option<ContentWatermark>,
    active_watermark: Option<ArchiveActiveTurnView>,
}
/// A miss requires native exact recovery. No Unused/Fresh/Settled variant exists.
pub(crate) enum WorkingLookup<T> {
    Present(T),
    NeedsExactRead,
}
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err("Conversation working data needs an exact native read.".into())
    }
}
fn valid_revision(value: u64) -> bool {
    (1..=i64::MAX as u64).contains(&value)
}
fn charge(total: &mut usize, size: usize) -> Result<()> {
    *total = total
        .checked_add(size)
        .ok_or("Conversation working data exceeds its byte budget.")?;
    Ok(())
}
fn metadata_bytes(value: &impl Serialize) -> Result<usize> {
    Ok(serde_json::to_vec(value).map_err(|_| INVALID)?.len())
}
impl WorkingEntry {
    /// Pure consistency construction. It performs no reads/effects and cannot
    /// authenticate manually assembled view structs. Read failures are passed
    /// as None; the independent active metadata survives unavailable content.
    pub(crate) fn from_observation(observed: WorkingObservation) -> Result<Self> {
        let WorkingObservation {
            scope,
            content,
            active,
            active_request,
        } = observed;
        require(!scope.project.is_nil() && !scope.conversation.is_nil())?;
        let mut canonical_bytes = 0;
        let content = content
            .map(|(header, latest)| -> Result<_> {
                require(
                    header.record.project_id == scope.project
                        && header.record.conversation_id == scope.conversation
                        && !header.epoch.is_nil()
                        && valid_revision(header.revision)
                        && header.lifecycle_revision <= i64::MAX as u64,
                )?;
                let decoded_header = decode_conversation(&header)?.decoded;
                let decoded_latest = decode_latest_turn(&latest, &header)?.map(|body| body.decoded);
                charge(&mut canonical_bytes, header.body.len())?;
                charge(&mut canonical_bytes, metadata_bytes(&header.record)?)?;
                if let Some(turn) = &latest.turn {
                    require(valid_revision(turn.revision))?;
                    require(
                        (turn.record.ordinal == 1)
                            == (header.record.first_turn.as_ref() == Some(&turn.record.identity)),
                    )?;
                    charge(&mut canonical_bytes, turn.body.len())?;
                    charge(&mut canonical_bytes, metadata_bytes(&turn.record)?)?;
                }
                Ok(WorkingContent {
                    header,
                    latest,
                    decoded_header,
                    decoded_latest,
                })
            })
            .transpose()?;
        if let Some(view) = &active {
            view.record.validate().map_err(|_| INVALID)?;
            require(
                view.record.project_id == scope.project
                    && view.record.conversation_id == scope.conversation
                    && !view.epoch.is_nil()
                    && valid_revision(view.revision)
                    && view.lifecycle_revision <= i64::MAX as u64,
            )?;
            if let Some(content) = &content {
                require(
                    view.epoch == content.header.epoch
                        && view.lifecycle_revision == content.header.lifecycle_revision,
                )?;
            }
            charge(&mut canonical_bytes, metadata_bytes(&view.record)?)?;
        }
        let identity = active
            .as_ref()
            .and_then(|view| view.record.identity.as_ref());
        let active_body = match active_request {
            None => None,
            Some(_) if identity.is_none() => return Err(INVALID.into()),
            Some(ExactRequestRead::RecoveryRequired { .. }) => None,
            Some(ExactRequestRead::Redacted { request, tombstone }) => {
                request.validate().map_err(|_| INVALID)?;
                tombstone.validate().map_err(|_| INVALID)?;
                require(
                    Some(&request.identity) == identity && tombstone.identity == request.identity,
                )?;
                None
            }
            Some(ExactRequestRead::Present {
                request,
                turn,
                body,
            }) => {
                request.validate().map_err(|_| INVALID)?;
                turn.validate().map_err(|_| INVALID)?;
                require(
                    Some(&request.identity) == identity
                        && turn.identity == request.identity
                        && scope.matches(&request.identity)
                        && turn.body.size == body.len() as u64
                        && turn.body.hash == format!("{:x}", Sha256::digest(&body)),
                )?;
                if matches!(request.provenance, RequestProvenance::RetainedInput { .. }) {
                    None
                } else {
                    let decoded = exact_turn_body(&body, &request.identity)?;
                    if let Some(latest) = content
                        .as_ref()
                        .and_then(|c| c.latest.turn.as_ref())
                        .filter(|latest| latest.record.identity == request.identity)
                    {
                        require(latest.record.body == turn.body && latest.body == body)?;
                    }
                    charge(&mut canonical_bytes, body.len())?;
                    charge(&mut canonical_bytes, metadata_bytes(&request)?)?;
                    charge(&mut canonical_bytes, metadata_bytes(&turn)?)?;
                    Some(OriginalBody {
                        request,
                        record: turn,
                        body: decoded,
                    })
                }
            }
        };
        // Fixed metadata itself remains bounded by entry count even without bodies.
        charge(&mut canonical_bytes, ENTRY_METADATA_BYTES)?;
        let content_watermark = content.as_ref().map(ContentWatermark::from_content);
        let active_watermark = active.clone();
        if let Some(value) = &content_watermark {
            charge(&mut canonical_bytes, metadata_bytes(value)?)?;
        }
        if let Some(value) = &active_watermark {
            charge(&mut canonical_bytes, active_watermark_bytes(value)?)?;
        }
        Ok(Self {
            scope,
            content,
            active,
            active_body,
            canonical_bytes,
            content_watermark,
            active_watermark,
        })
    }
    pub(crate) fn scope(&self) -> WorkingScope {
        self.scope
    }
    pub(crate) fn canonical_bytes(&self) -> usize {
        self.canonical_bytes
    }
    pub(crate) fn header(&self) -> WorkingLookup<&ConversationHeader> {
        self.content
            .as_ref()
            .map_or(WorkingLookup::NeedsExactRead, |c| {
                WorkingLookup::Present(&c.decoded_header)
            })
    }
    /// Complete exact baselines are kept even when their DTOs omit legacy fields.
    pub(crate) fn baselines(
        &self,
    ) -> WorkingLookup<(&ArchiveConversationView, &ArchiveLatestTurnView)> {
        self.content
            .as_ref()
            .map_or(WorkingLookup::NeedsExactRead, |c| {
                WorkingLookup::Present((&c.header, &c.latest))
            })
    }
    pub(crate) fn active(&self) -> WorkingLookup<&ArchiveActiveTurnView> {
        self.active
            .as_ref()
            .map_or(WorkingLookup::NeedsExactRead, WorkingLookup::Present)
    }
    pub(crate) fn latest(&self) -> WorkingLookup<Option<&Turn>> {
        self.content
            .as_ref()
            .map_or(WorkingLookup::NeedsExactRead, |c| {
                WorkingLookup::Present(c.decoded_latest.as_ref())
            })
    }
    pub(crate) fn exact(&self, identity: &RequestIdentity) -> WorkingLookup<&Turn> {
        if !self.scope.matches(identity) || identity.validate().is_err() {
            return WorkingLookup::NeedsExactRead;
        }
        if let Some(body) = self
            .active_body
            .as_ref()
            .filter(|body| &body.request.identity == identity && body.record.identity == *identity)
        {
            return WorkingLookup::Present(body.body.decoded());
        }
        if self.active_identity() == Some(identity) {
            return WorkingLookup::NeedsExactRead;
        }
        if let Some(content) = &self.content {
            if content
                .latest
                .turn
                .as_ref()
                .is_some_and(|t| &t.record.identity == identity)
            {
                if let Some(turn) = &content.decoded_latest {
                    return WorkingLookup::Present(turn);
                }
            }
        }
        WorkingLookup::NeedsExactRead
    }
    /// Caller separately binds this exact identity/provider/copy to its native
    /// evaluation grant. One cached turn alone never proves a one-turn history.
    pub(crate) fn is_single_turn_evaluation(
        &self,
        original: &RequestIdentity,
    ) -> WorkingLookup<bool> {
        if original.validate().is_err() || !self.scope.matches(original) {
            return WorkingLookup::NeedsExactRead;
        }
        self.content
            .as_ref()
            .map_or(WorkingLookup::NeedsExactRead, |c| {
                WorkingLookup::Present(
                    c.header.record.first_turn.as_ref() == Some(original)
                        && c.header.record.last_turn_ordinal == 1,
                )
            })
    }
    fn active_identity(&self) -> Option<&RequestIdentity> {
        self.active
            .as_ref()
            .and_then(|view| view.record.identity.as_ref())
    }
    fn may_replace(&self, next: &mut Self, pinned: bool) -> Result<()> {
        require(self.scope == next.scope)?;
        if pinned {
            require(
                self.active.is_some() == next.active.is_some()
                    && self.active_identity() == next.active_identity(),
            )?;
        }
        if let (Some(old), Some(new)) = (&self.content_watermark, &next.content_watermark) {
            require(
                old.epoch == new.epoch
                    && old.lifecycle_revision == new.lifecycle_revision
                    && new.revision >= old.revision
                    && new.header.catalog.provider == old.header.catalog.provider
                    && old
                        .header
                        .first_turn
                        .as_ref()
                        .is_none_or(|first| new.header.first_turn.as_ref() == Some(first))
                    && new.header.last_turn_ordinal >= old.header.last_turn_ordinal
                    && new.header.closed_through_ordinal >= old.header.closed_through_ordinal
                    && new.header.redaction_generation >= old.header.redaction_generation
                    && (new.revision != old.revision || new.header == old.header),
            )?;
            if let (Some((old_revision, old)), Some((new_revision, new))) =
                (&old.latest, &new.latest)
            {
                require(old.ordinal != new.ordinal || old.identity == new.identity)?;
                if old.identity == new.identity {
                    require(
                        new_revision >= old_revision
                            && (new_revision != old_revision || new == old),
                    )?;
                }
            }
        }
        if let (Some(old), Some(new)) = (&self.active_watermark, &next.active_watermark) {
            require(
                old.epoch == new.epoch
                    && old.lifecycle_revision == new.lifecycle_revision
                    && new.revision >= old.revision
                    && (new.revision != old.revision || new.record == old.record),
            )?;
        }
        if next.content_watermark.is_none() {
            if let Some(old) = &self.content_watermark {
                charge(&mut next.canonical_bytes, metadata_bytes(old)?)?;
                next.content_watermark = Some(old.clone());
            }
        }
        if next.active_watermark.is_none() {
            if let Some(old) = &self.active_watermark {
                charge(&mut next.canonical_bytes, active_watermark_bytes(old)?)?;
                next.active_watermark = Some(old.clone());
            }
        }
        if let (Some(content), Some(active)) = (&next.content_watermark, &next.active_watermark) {
            require(
                content.epoch == active.epoch
                    && content.lifecycle_revision == active.lifecycle_revision,
            )?;
        }
        Ok(())
    }
}
struct Slot {
    entry: WorkingEntry,
    pins: Arc<()>,
}
/// This token pins data only. It is not a native execution or storage permit.
pub(crate) struct WorkingPin {
    _hold: Arc<()>,
}
pub(crate) struct BoundedWorkingSet {
    entries: BTreeMap<WorkingScope, Slot>,
    max_entries: usize,
    max_bytes: usize,
    bytes: usize,
}
impl BoundedWorkingSet {
    pub(crate) fn new(max_entries: usize, max_canonical_bytes: usize) -> Result<Self> {
        require(
            max_entries > 0
                && max_canonical_bytes > 0
                && max_canonical_bytes <= isize::MAX as usize,
        )?;
        Ok(Self {
            entries: BTreeMap::new(),
            max_entries,
            max_bytes: max_canonical_bytes,
            bytes: 0,
        })
    }
    pub(crate) fn canonical_bytes(&self) -> usize {
        self.bytes
    }
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(crate) fn get(&self, scope: WorkingScope) -> WorkingLookup<&WorkingEntry> {
        self.entries
            .get(&scope)
            .map_or(WorkingLookup::NeedsExactRead, |slot| {
                WorkingLookup::Present(&slot.entry)
            })
    }
    /// The caller obtains capacity before native effects. Failed replacements
    /// leave the whole old entry/budget/pins intact; no automatic eviction occurs.
    pub(crate) fn insert(&mut self, mut entry: WorkingEntry) -> Result<()> {
        let old = self.entries.get(&entry.scope);
        if let Some(old) = old {
            old.entry
                .may_replace(&mut entry, Arc::strong_count(&old.pins) > 1)?;
        }
        require(old.is_some() || self.entries.len() < self.max_entries)?;
        let bytes = self
            .bytes
            .checked_sub(old.map_or(0, |old| old.entry.canonical_bytes))
            .and_then(|bytes| bytes.checked_add(entry.canonical_bytes))
            .ok_or(INVALID)?;
        require(bytes <= self.max_bytes)?;
        let pins = old.map_or_else(|| Arc::new(()), |old| Arc::clone(&old.pins));
        self.entries.insert(entry.scope, Slot { entry, pins });
        self.bytes = bytes;
        Ok(())
    }
    pub(crate) fn pin(&self, scope: WorkingScope) -> WorkingLookup<WorkingPin> {
        self.entries
            .get(&scope)
            .map_or(WorkingLookup::NeedsExactRead, |slot| {
                WorkingLookup::Present(WorkingPin {
                    _hold: Arc::clone(&slot.pins),
                })
            })
    }
    /// Cache-only eviction. It never alters an active pointer, writer, Stop
    /// handle, or receipt; the caller must retain all those independently.
    pub(crate) fn evict(&mut self, scope: WorkingScope) -> Result<()> {
        let Some(slot) = self.entries.get(&scope) else {
            return Ok(());
        };
        require(Arc::strong_count(&slot.pins) == 1)?;
        let bytes = self
            .bytes
            .checked_sub(slot.entry.canonical_bytes)
            .ok_or(INVALID)?;
        self.entries.remove(&scope);
        self.bytes = bytes;
        Ok(())
    }
}
#[cfg(test)]
#[path = "direct_chat_archive_working_set_tests.rs"]
mod tests;
