//! Private exact historical-section evidence for staged learning; no context selection.
use super::*;
#[derive(Clone)]
pub(crate) struct Source {
    pub pin: HistoryPin,
    pub blob: BlobRef,
    pub import_source: HistorySource,
    pub section_event_id: String,
    pub section_event_sequence: u64,
    pub start: usize,
    pub end: usize,
    pub head_source: HistorySource,
    record: Record,
}
pub(crate) fn source(
    service: &CoordinatorService,
    project: Uuid,
    requested: &HistoryPin,
) -> Result<Source> {
    if requested.conversation_id.is_nil()
        || !hash(&requested.raw_hash)
        || !hash(&requested.section_hash)
        || requested.section_index > RAW / SECTION
    {
        return Err(invalid());
    }
    let saved = read_head(&service.store, project)?.ok_or_else(invalid)?;
    let record = saved
        .head
        .records
        .get(&requested.conversation_id)
        .ok_or_else(invalid)?;
    let s = record
        .sections
        .get(requested.section_index)
        .ok_or_else(invalid)?;
    if pin(record, requested.section_index, s) != *requested {
        return Err(invalid());
    }
    let original = record_receipt(&service.store, &saved.head, record)?;
    let event = section_event(&original, record, requested.section_index)?;
    Ok(Source {
        pin: requested.clone(),
        blob: record.blob.clone(),
        import_source: original.source.clone(),
        section_event_id: event.id.clone(),
        section_event_sequence: event.sequence,
        start: s.start,
        end: s.end,
        head_source: saved.source,
        record: record.clone(),
    })
}
pub(crate) fn authenticate_bytes(source: &Source, blobs: &BlobStore) -> Result<()> {
    let text = raw(blobs, &source.record)?;
    if sha(text
        .get(source.start..source.end)
        .ok_or_else(invalid)?
        .as_bytes())
        != source.pin.section_hash
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) const MAX_RAW_BYTES: usize = RAW;
pub(crate) const MAX_SECTION_INDEX: usize = RAW / SECTION;
