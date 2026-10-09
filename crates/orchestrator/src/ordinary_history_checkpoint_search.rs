//! Bounded title discovery followed by exact checkpoint source joins. Returned
//! rows are authenticated; index completeness and body-text search are not claimed.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveCatalogEntry, ArchiveCatalogPage, ArchiveCatalogQuery,
};
use serde::Serialize;

const MAX_CANDIDATES: usize = 8;
const MAX_AGGREGATE: usize = MAX_SOURCE_BYTES * MAX_CANDIDATES;
const MAX_OUTPUT: usize = 128 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinaryCheckpointSelection {
    NotPresent,
    HeaderOnly,
    Handoff(Uuid),
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrdinaryCheckpointSearch<T> {
    pub project_id: Uuid,
    pub inspected_conversations: usize,
    pub unavailable_conversations: usize,
    pub matches: Vec<T>,
    pub next_cursor: Option<String>,
    pub title_only: bool,
    pub discovery_complete: bool,
    pub execution_available: bool,
}
struct Captured {
    header: ArchiveConversationView,
    handoff: Option<ArchiveDomainView>,
}
fn same_catalog(a: &ArchiveCatalogPage, b: &ArchiveCatalogPage) -> bool {
    a.health == b.health
        && a.next_cursor == b.next_cursor
        && a.entries.len() == b.entries.len()
        && a.entries
            .iter()
            .zip(&b.entries)
            .all(|(a, b)| a.revision == b.revision && a.record == b.record)
}
fn catalog_matches(entry: &ArchiveCatalogEntry, header: &ArchiveConversationView) -> bool {
    entry.revision == header.revision && entry.record == header.record
}
fn total_charge(total: &mut usize, value: &Captured) -> Result<()> {
    let mut current = 0;
    charge(&mut current, &value.header.body, &value.header.record)?;
    if let Some(domain) = &value.handoff {
        charge(&mut current, &domain.body, &domain.record)?;
    }
    *total = total
        .checked_add(current)
        .filter(|n| *n <= MAX_AGGREGATE)
        .ok_or_else(|| invalid("Checkpoint search exceeded its 16 MiB source budget."))?;
    Ok(())
}
impl CoordinatorService {
    /// Search is title/provider/conversation discovery only. The native DTO
    /// callbacks must be pure and cannot publish partial content or effects.
    /// One gate authorizes scope before catalog ranking and every exact read;
    /// every returned source is reread after all callbacks, before output.
    #[allow(clippy::too_many_arguments)]
    pub fn search_ordinary_history_checkpoints<T: Serialize>(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        query: &ArchiveCatalogQuery,
        mut locate: impl FnMut(&ArchiveConversationView) -> Result<OrdinaryCheckpointSelection>,
        mut project: impl FnMut(&ArchiveConversationView, Option<&ArchiveDomainView>) -> Result<T>,
    ) -> Result<ArchiveRecordRead<OrdinaryCheckpointSearch<T>>> {
        if query.project_ids.len() != 1 || !(1..=MAX_CANDIDATES).contains(&query.limit) {
            return Err(invalid(
                "Choose one project and at most eight checkpoint candidates.",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let start = Instant::now();
        self.ordinary_history_scope(session, &query.project_ids)?;
        let project_id = query.project_ids[0];
        let Some(activation) = self
            .store
            .read_archive_activation_with_dispatch(&gate)
            .map_err(persist)?
        else {
            return Ok(ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::ArchiveUnavailable,
            });
        };
        let before_lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        let page = match self
            .store
            .archive_catalog_page(&gate, query)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(value) => value,
            ArchiveRecordRead::RecoveryRequired { reason } => {
                return Ok(ArchiveRecordRead::RecoveryRequired { reason })
            }
        };
        elapsed(start)?;
        let mut captures = Vec::new();
        let mut matches = Vec::new();
        let mut unavailable_conversations = 0;
        let mut source_bytes = 0;
        let mut output_bytes = 0usize;
        for entry in &page.entries {
            elapsed(start)?;
            let header = match self
                .store
                .read_archive_conversation(&gate, blobs, project_id, entry.record.conversation_id)
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) => value,
                ArchiveRecordRead::RecoveryRequired { .. } => {
                    unavailable_conversations += 1;
                    continue;
                }
            };
            if header.epoch != activation.epoch() || !catalog_matches(entry, &header) {
                return Ok(unavailable());
            }
            // Bound each header before the desktop codec sees any bytes.
            let mut header_bytes = 0;
            charge(&mut header_bytes, &header.body, &header.record)?;
            let selection = locate(&header)?;
            elapsed(start)?;
            if selection == OrdinaryCheckpointSelection::NotPresent {
                let captured = Captured {
                    header,
                    handoff: None,
                };
                total_charge(&mut source_bytes, &captured)?;
                captures.push(captured);
                continue;
            }
            let selected = match selection {
                OrdinaryCheckpointSelection::Handoff(id) if !id.is_nil() => Some(id),
                OrdinaryCheckpointSelection::HeaderOnly => None,
                _ => return Err(invalid("Checkpoint selection is invalid.")),
            };
            let joined = self.ordinary_history_checkpoint_with_dispatch(
                &gate,
                session,
                blobs,
                project_id,
                header.record.conversation_id,
                |current| {
                    if !same(&header, current) {
                        return Err(invalid("Checkpoint source changed during discovery."));
                    }
                    Ok(selected)
                },
                |current, domain| {
                    let captured = Captured {
                        header: current.clone(),
                        handoff: domain.cloned(),
                    };
                    total_charge(&mut source_bytes, &captured)?;
                    let value = project(current, domain)?;
                    output_bytes = output_bytes
                        .checked_add(serde_json::to_vec(&value).map_err(persist)?.len())
                        .filter(|n| *n <= MAX_OUTPUT)
                        .ok_or_else(|| invalid("Checkpoint search output exceeds 128 KiB."))?;
                    Ok((value, captured))
                },
            )?;
            match joined {
                ArchiveRecordRead::Present((value, captured)) => {
                    matches.push(value);
                    captures.push(captured);
                }
                ArchiveRecordRead::RecoveryRequired { .. } => unavailable_conversations += 1,
            }
            elapsed(start)?;
        }
        for captured in captures {
            self.ordinary_history_scope(session, &query.project_ids)?;
            match self
                .store
                .read_archive_conversation(
                    &gate,
                    blobs,
                    project_id,
                    captured.header.record.conversation_id,
                )
                .map_err(persist)?
            {
                ArchiveRecordRead::Present(value) if same(&captured.header, &value) => {}
                _ => return Ok(unavailable()),
            }
            if let Some(prior) = captured.handoff {
                match self
                    .store
                    .read_archive_domain(
                        &gate,
                        blobs,
                        ArchiveDomainKind::Handoff,
                        project_id,
                        prior.record.id,
                    )
                    .map_err(persist)?
                {
                    ArchiveRecordRead::Present(value) if same(&prior, &value) => {}
                    _ => return Ok(unavailable()),
                }
            }
            elapsed(start)?;
        }
        self.ordinary_history_scope(session, &query.project_ids)?;
        let after_lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, project_id)?;
        if before_lifecycle.generation != after_lifecycle.generation
            || before_lifecycle.projection_guard != after_lifecycle.projection_guard
        {
            return Ok(unavailable());
        }
        match self
            .store
            .archive_catalog_page(&gate, query)
            .map_err(persist)?
        {
            ArchiveRecordRead::Present(current) if same_catalog(&page, &current) => {}
            _ => return Ok(unavailable()),
        }
        let current = self
            .store
            .read_archive_activation_with_dispatch(&gate)
            .map_err(persist)?;
        if !current.is_some_and(|value| {
            value.epoch() == activation.epoch()
                && value.activation_id() == activation.activation_id()
        }) {
            return Ok(unavailable());
        }
        self.ordinary_history_scope(session, &query.project_ids)?;
        elapsed(start)?;
        Ok(ArchiveRecordRead::Present(OrdinaryCheckpointSearch {
            project_id,
            inspected_conversations: page.entries.len(),
            unavailable_conversations,
            matches,
            next_cursor: page.next_cursor,
            title_only: true,
            discovery_complete: false,
            execution_available: false,
        }))
    }
}
#[cfg(test)]
#[path = "ordinary_history_checkpoint_search_tests.rs"]
mod tests;
