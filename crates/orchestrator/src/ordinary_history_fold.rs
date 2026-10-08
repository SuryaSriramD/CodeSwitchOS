//! Complete bounded descending fold. No live session, authority, owner release
//! or partially accumulated result can be inferred from this history operation.
use super::*;
use codeswitch_storage::ordinary_archive::ArchiveTurnView;
use std::time::{Duration, Instant};

const MAX_TURNS: usize = 4096;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ELAPSED: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct OrdinaryHistoryFoldRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub max_turns: usize,
    /// Cumulative canonical record/body bytes, including the header; callers
    /// should use their smaller replay/handoff input budget. Each storage page
    /// additionally retains its existing bounded allocation limit.
    pub max_bytes: usize,
}
impl OrdinaryHistoryFoldRequest {
    fn validate(&self) -> Result<()> {
        if self.project_id.is_nil()
            || self.conversation_id.is_nil()
            || !(1..=MAX_TURNS).contains(&self.max_turns)
            || !(1..=MAX_BYTES).contains(&self.max_bytes)
        {
            return Err(invalid(
                "Choose an exact conversation and finite history budgets.",
            ));
        }
        Ok(())
    }
}
fn elapsed(start: Instant) -> Result<()> {
    if start.elapsed() >= MAX_ELAPSED {
        Err(invalid(
            "The complete history read exceeded five seconds; no partial result is available.",
        ))
    } else {
        Ok(())
    }
}
pub(super) fn same_latest_scope(
    header: &ArchiveConversationView,
    latest: &ArchiveLatestTurnView,
) -> bool {
    header.epoch == latest.epoch
        && header.lifecycle_revision == latest.lifecycle_revision
        && header.revision == latest.conversation_revision
        && match &latest.turn {
            None => header.record.last_turn_ordinal == 0 && header.record.first_turn.is_none(),
            Some(turn) => {
                turn.record.identity.project_id == header.record.project_id
                    && turn.record.identity.conversation_id == header.record.conversation_id
                    && turn.record.ordinal == header.record.last_turn_ordinal
                    && turn.record.closed
                        == (turn.record.ordinal <= header.record.closed_through_ordinal)
            }
        }
}
fn same_header(a: &ArchiveConversationView, b: &ArchiveConversationView) -> bool {
    a.record == b.record
        && a.body == b.body
        && a.revision == b.revision
        && a.epoch == b.epoch
        && a.lifecycle_revision == b.lifecycle_revision
}
fn same_turn(a: &ArchiveTurnView, b: &ArchiveTurnView) -> bool {
    a.record == b.record && a.body == b.body && a.revision == b.revision
}
fn inconsistent<T>() -> Result<ArchiveRecordRead<T>> {
    Ok(unavailable())
}

impl CoordinatorService {
    /// Callbacks are trusted native pure reducers: they must make no outward
    /// effects, recursive Store calls or externally publish partial state. The
    /// owned accumulator is returned only after exact complete coverage, final
    /// header/scope recheck and the five-second elapsed limit. Checks surround
    /// each read/callback; they cannot preempt one blocked I/O or native callback.
    /// Turns arrive newest
    /// first; a caller may reverse its bounded fragments after successful return.
    pub fn ordinary_history_fold<T>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &OrdinaryHistoryFoldRequest,
        initialize: impl FnOnce(&ArchiveConversationView) -> Result<T>,
        reduce: impl FnMut(T, &ArchiveTurnView) -> Result<T>,
    ) -> Result<ArchiveRecordRead<T>> {
        request.validate()?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let start = Instant::now();
        self.ordinary_history_scope(session, &[request.project_id])?;
        elapsed(start)?;
        let header = match self
            .store
            .read_archive_conversation(&gate, blobs, request.project_id, request.conversation_id)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        elapsed(start)?;
        let latest = match self
            .store
            .read_archive_latest_turn(&gate, blobs, request.project_id, request.conversation_id)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        fold_complete(
            request,
            FoldSnapshot {
                header: &header,
                latest: &latest,
            },
            start,
            initialize,
            reduce,
            |cursor| {
                self.store
                    .archive_turn_page(
                        &gate,
                        blobs,
                        &ArchiveTurnPageRequest {
                            project_id: request.project_id,
                            conversation_id: request.conversation_id,
                            limit: request.max_turns.min(100),
                            cursor,
                        },
                    )
                    .map_err(persist)
            },
            || {
                self.ordinary_history_scope(session, &[request.project_id])?;
                self.store
                    .read_archive_conversation(
                        &gate,
                        blobs,
                        request.project_id,
                        request.conversation_id,
                    )
                    .map_err(persist)
            },
        )
    }
}

// Inject only read callbacks for deterministic gap/deadline/partial-failure
// tests. Production exclusively supplies authenticated Store readers above.
struct FoldSnapshot<'a> {
    header: &'a ArchiveConversationView,
    latest: &'a ArchiveLatestTurnView,
}
fn fold_complete<T>(
    request: &OrdinaryHistoryFoldRequest,
    snapshot: FoldSnapshot<'_>,
    start: Instant,
    initialize: impl FnOnce(&ArchiveConversationView) -> Result<T>,
    mut reduce: impl FnMut(T, &ArchiveTurnView) -> Result<T>,
    mut page: impl FnMut(Option<String>) -> Result<ArchiveRecordRead<ArchiveTurnPage>>,
    finish: impl FnOnce() -> Result<ArchiveRecordRead<ArchiveConversationView>>,
) -> Result<ArchiveRecordRead<T>> {
    let FoldSnapshot { header, latest } = snapshot;
    request.validate()?;
    elapsed(start)?;
    let record = &header.record;
    if record.project_id != request.project_id
        || record.conversation_id != request.conversation_id
        || record.validate().is_err()
        || header.epoch.is_nil()
        || header.revision == 0
        || !same_latest_scope(header, latest)
        || record
            .last_turn_ordinal
            .saturating_sub(record.closed_through_ordinal)
            > 1
    {
        return inconsistent();
    }
    if record.last_turn_ordinal > request.max_turns as u64 {
        return Err(invalid(
            "Complete history exceeds the turn budget; no partial result is available.",
        ));
    }
    let mut bytes = 0;
    add_bytes(&mut bytes, encoded_bytes(record)?, request.max_bytes)?;
    add_bytes(&mut bytes, header.body.len(), request.max_bytes)?;
    let mut accumulator = initialize(header)?;
    elapsed(start)?;
    let mut expected = record.last_turn_ordinal;
    let mut requests = BTreeSet::new();
    let mut turns = BTreeSet::new();
    let mut accept = |turn: &ArchiveTurnView, state: T| -> Result<Option<T>> {
        elapsed(start)?;
        if turn.record.validate().is_err()
            || turn.revision == 0
            || turn.record.identity.project_id != record.project_id
            || turn.record.identity.conversation_id != record.conversation_id
            || turn.record.ordinal != expected
            || expected == 0
            || turn.record.closed != (expected <= record.closed_through_ordinal)
            || (expected == 1 && record.first_turn.as_ref() != Some(&turn.record.identity))
            || !requests.insert(turn.record.identity.request_id)
            || !turns.insert(turn.record.identity.turn_id)
        {
            return Ok(None);
        }
        add_bytes(&mut bytes, encoded_bytes(&turn.record)?, request.max_bytes)?;
        add_bytes(&mut bytes, turn.body.len(), request.max_bytes)?;
        let state = reduce(state, turn)?;
        elapsed(start)?;
        expected -= 1;
        Ok(Some(state))
    };
    if record.last_turn_ordinal > record.closed_through_ordinal {
        let Some(turn) = &latest.turn else {
            return inconsistent();
        };
        let Some(next) = accept(turn, accumulator)? else {
            return inconsistent();
        };
        accumulator = next;
    }
    let mut cursor = None;
    let mut closed_seen = 0_u64;
    while closed_seen < record.closed_through_ordinal {
        elapsed(start)?;
        let value = match page(cursor.clone())? {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        elapsed(start)?;
        if value.through_ordinal != record.closed_through_ordinal
            || value.turns.is_empty()
            || value.turns.len() > request.max_turns.min(100)
        {
            return inconsistent();
        }
        for turn in &value.turns {
            if closed_seen == 0
                && record.last_turn_ordinal == record.closed_through_ordinal
                && !latest
                    .turn
                    .as_ref()
                    .is_some_and(|last| same_turn(last, turn))
            {
                return inconsistent();
            }
            let Some(next) = accept(turn, accumulator)? else {
                return inconsistent();
            };
            accumulator = next;
            closed_seen += 1;
        }
        if value.next_cursor.is_some() != (closed_seen < record.closed_through_ordinal) {
            return inconsistent();
        }
        if let Some(next) = &value.next_cursor {
            if next.len() > 16 * 1024 || cursor.as_ref() == Some(next) {
                return inconsistent();
            }
        }
        cursor = value.next_cursor;
    }
    if expected != 0 {
        return inconsistent();
    }
    elapsed(start)?;
    match finish()? {
        ArchiveRecordRead::Present(value) if same_header(header, &value) => {}
        ArchiveRecordRead::Present(_) => return inconsistent(),
        ArchiveRecordRead::RecoveryRequired { reason } => {
            return Ok(ArchiveRecordRead::RecoveryRequired { reason })
        }
    }
    elapsed(start)?;
    Ok(ArchiveRecordRead::Present(accumulator))
}

#[cfg(test)]
#[path = "ordinary_history_fold_tests.rs"]
mod tests;
