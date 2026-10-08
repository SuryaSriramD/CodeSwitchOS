//! Actual authorized native reads projected into bounded desktop working data.
//! Component failures preserve independently authenticated owner observations.
//! This module is a child of working_set so already-checked parts can be joined
//! without copying or decoding canonical bodies twice. It grants no authority.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryHistoryWorkingContent, OrdinaryHistoryWorkingView,
};
use codeswitch_storage::{ordinary_archive::ArchiveRecordRead, BlobStore};

const LOAD_CANONICAL_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadState {
    Available,
    Unavailable,
    Inconsistent,
    /// No exact body was selected by an authenticated empty active pointer.
    /// This is a read observation, never native writer settlement.
    NotSelected,
}
pub(crate) struct LoadedWorking {
    pub entry: WorkingEntry,
    pub active: ReadState,
    pub original_body: ReadState,
    pub content: ReadState,
}

/// Outer authorization/session errors return no observation. Callers must not
/// turn that failure or a cache miss into an empty owner or an unused request.
pub(crate) fn load(
    service: &CoordinatorService,
    session: &CoreSession,
    blobs: &BlobStore,
    scope: WorkingScope,
) -> Result<LoadedWorking> {
    let view = service
        .ordinary_history_working_view(session, blobs, scope.project, scope.conversation)
        .map_err(|error| error.to_string())?;
    interpret(scope, view)
}
fn empty(scope: WorkingScope, active: Option<ArchiveActiveTurnView>) -> WorkingObservation {
    WorkingObservation {
        scope,
        active,
        content: None,
        active_request: None,
    }
}
fn bounded(entry: WorkingEntry) -> Result<WorkingEntry> {
    require(entry.canonical_bytes <= LOAD_CANONICAL_BYTES)?;
    Ok(entry)
}
fn content_part(scope: WorkingScope, value: OrdinaryHistoryWorkingContent) -> Result<WorkingEntry> {
    let raw_bytes = value
        .conversation
        .body
        .len()
        .checked_add(value.latest.turn.as_ref().map_or(0, |turn| turn.body.len()))
        .ok_or(INVALID)?;
    require(raw_bytes <= LOAD_CANONICAL_BYTES)?;
    bounded(WorkingEntry::from_observation(WorkingObservation {
        content: Some((value.conversation, value.latest)),
        ..empty(scope, None)
    })?)
}
/// Pure interpretation only; manually assembled read structs are not proof.
fn interpret(scope: WorkingScope, view: OrdinaryHistoryWorkingView) -> Result<LoadedWorking> {
    require(view.project_id == scope.project && view.conversation_id == scope.conversation)?;
    let (mut entry, active) = match view.active {
        Ok(ArchiveRecordRead::Present(value)) => {
            match WorkingEntry::from_observation(empty(scope, Some(value))).and_then(bounded) {
                Ok(entry) => (entry, ReadState::Available),
                Err(_) => (
                    WorkingEntry::from_observation(empty(scope, None))?,
                    ReadState::Inconsistent,
                ),
            }
        }
        _ => (
            WorkingEntry::from_observation(empty(scope, None))?,
            ReadState::Unavailable,
        ),
    };
    let selected = entry
        .active
        .as_ref()
        .and_then(|active| active.record.identity.as_ref())
        .is_some();
    let original_body = match (selected, view.active_request) {
        (true, Some(Ok(value))) => {
            // Refuse large synthetic inputs before parsing; the native reader
            // independently bounds real observations under its dispatch gate.
            let oversized = matches!(&value, ExactRequestRead::Present { body, .. } if body.len() > LOAD_CANONICAL_BYTES);
            if oversized {
                ReadState::Unavailable
            } else {
                let observed = WorkingObservation {
                    active_request: Some(value),
                    ..empty(scope, entry.active.clone())
                };
                match WorkingEntry::from_observation(observed).and_then(bounded) {
                    Ok(with_body) => {
                        let state = if with_body.active_body.is_some() {
                            ReadState::Available
                        } else {
                            ReadState::Unavailable
                        };
                        entry = with_body;
                        state
                    }
                    Err(_) => ReadState::Inconsistent,
                }
            }
        }
        (true, _) => ReadState::Unavailable,
        (false, Some(_)) => ReadState::Inconsistent,
        (false, None) if active == ReadState::Available => ReadState::NotSelected,
        (false, None) => ReadState::Unavailable,
    };
    let content = match view.content {
        Ok(ArchiveRecordRead::Present(value)) => match content_part(scope, value) {
            Ok(mut part) => {
                let candidate = part.content.as_ref().ok_or(INVALID)?;
                let scope_matches = entry.active.as_ref().is_none_or(|active| {
                    active.epoch == candidate.header.epoch
                        && active.lifecycle_revision == candidate.header.lifecycle_revision
                });
                let original_matches = entry.active_body.as_ref().is_none_or(|original| {
                    candidate
                        .latest
                        .turn
                        .as_ref()
                        .filter(|latest| latest.record.identity == original.request.identity)
                        .is_none_or(|latest| {
                            latest.record.body == original.record.body
                                && latest.body == original.body.original
                        })
                });
                if !scope_matches || !original_matches {
                    ReadState::Inconsistent
                } else {
                    // Both checked parts include the fixed entry metadata charge.
                    // The final entry contains it exactly once.
                    match entry
                        .canonical_bytes
                        .checked_add(part.canonical_bytes - ENTRY_METADATA_BYTES)
                        .filter(|bytes| *bytes <= LOAD_CANONICAL_BYTES)
                    {
                        Some(bytes) => {
                            entry.content = part.content.take();
                            entry.content_watermark = part.content_watermark.take();
                            entry.canonical_bytes = bytes;
                            ReadState::Available
                        }
                        None => ReadState::Unavailable,
                    }
                }
            }
            Err(_) => ReadState::Inconsistent,
        },
        _ => ReadState::Unavailable,
    };
    Ok(LoadedWorking {
        entry,
        active,
        original_body,
        content,
    })
}

#[cfg(test)]
#[path = "direct_chat_archive_load_tests.rs"]
mod tests;
