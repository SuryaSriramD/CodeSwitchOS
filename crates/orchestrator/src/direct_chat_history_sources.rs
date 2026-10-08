//! Sequential native consumption of the Store-owned complete frozen range.
use super::*;
use codeswitch_storage::ordinary_archive::ArchiveConversationCoverage;
const MAX_AUDIT_SOURCE_METADATA: usize = 16 * 1024 * 1024;

pub(super) struct RequestSources {
    pub(super) identity: RequestIdentity,
    pub(super) first: Option<HistoricalRequestObservation>,
    pub(super) conflicts: BTreeSet<OwnershipUnknownReason>,
    pub(super) retained_input: bool,
}
pub(super) struct CompleteSourceObservations {
    pub(super) coverage: ArchiveConversationCoverage,
    pub(super) requests: BTreeMap<Uuid, RequestSources>,
}
fn size(value: &HistoricalRequestObservation) -> Result<usize> {
    [
        512usize,
        value.manifest.len(),
        value.source.command_id.len(),
        value.source.raw_json_sha256.len(),
        value.source.observed_request_hash.len(),
        value.identity.descriptor_digest.len(),
        value.turn_copy_id.as_ref().map_or(0, String::len),
        value
            .header_copy
            .as_ref()
            .map_or(0, |v| v.working_copy_id.len() + v.root_generation.len()),
        value
            .header_root
            .as_ref()
            .map_or(0, |v| v.as_os_str().len()),
    ]
    .into_iter()
    .try_fold(0usize, |total, n| total.checked_add(n).ok_or_else(invalid))
}
fn same_immutable_request(
    a: &HistoricalRequestObservation,
    b: &HistoricalRequestObservation,
) -> bool {
    a.manifest == b.manifest && a.identity == b.identity && a.turn_copy_id == b.turn_copy_id
}
fn merge(
    requests: &mut BTreeMap<Uuid, RequestSources>,
    metadata: &mut usize,
    value: HistoricalRequestObservation,
) -> Result<()> {
    let id = value.identity.request_id;
    if let Some(prior) = requests.get_mut(&id) {
        if prior.identity != value.identity {
            prior
                .conflicts
                .insert(OwnershipUnknownReason::ConflictingHistoricalBinding);
        }
        if let Some(first) = &prior.first {
            if !same_immutable_request(first, &value)
                || value.source.revision <= first.source.revision
            {
                prior
                    .conflicts
                    .insert(OwnershipUnknownReason::ConflictingHistoricalBinding);
            }
        } else {
            *metadata = metadata.checked_add(size(&value)?).ok_or_else(invalid)?;
            prior.first = Some(value);
        }
    } else {
        *metadata = metadata.checked_add(size(&value)?).ok_or_else(invalid)?;
        requests.insert(
            id,
            RequestSources {
                identity: value.identity.clone(),
                first: Some(value),
                conflicts: BTreeSet::new(),
                retained_input: false,
            },
        );
    }
    if *metadata > MAX_AUDIT_SOURCE_METADATA {
        return Err(invalid());
    }
    Ok(())
}
fn ambiguous_runs(requests: &mut BTreeMap<Uuid, RequestSources>) {
    let mut runs: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for value in requests.values() {
        runs.entry(value.identity.turn_id)
            .or_default()
            .push(value.identity.request_id);
    }
    for ids in runs.values().filter(|ids| ids.len() > 1) {
        for id in ids {
            requests
                .get_mut(id)
                .expect("retained request")
                .conflicts
                .insert(OwnershipUnknownReason::AmbiguousRequestAssociation);
        }
    }
}

pub(super) fn observe(
    store: &Store,
    gate: &DispatchGuard<'_>,
    quarantine: Uuid,
) -> Result<CompleteSourceObservations> {
    let mut scan = store
        .begin_archive_conversation_coverage(gate, quarantine)
        .map_err(persistence)?;
    let mut requests: BTreeMap<Uuid, RequestSources> = BTreeMap::new();
    let mut metadata = 0usize;
    while let Some(page) = store
        .prepare_archive_conversation_coverage_page(gate, &scan)
        .map_err(persistence)?
    {
        let mut headers = BTreeMap::new();
        let mut seen_requests = BTreeSet::new();
        for item in page.items() {
            match item.locator() {
                ArchiveMigrationItemLocator::ConversationHeader { conversation_index } => {
                    if headers.insert(*conversation_index, item).is_some() {
                        return Err(invalid());
                    }
                }
                ArchiveMigrationItemLocator::Turn {
                    conversation_index, ..
                } => {
                    let header = headers.get(conversation_index).ok_or_else(invalid)?;
                    let value = observe_archive_request(store, gate, header, item)?;
                    let id = value.identity.request_id;
                    let repeated = !seen_requests.insert(id);
                    merge(&mut requests, &mut metadata, value)?;
                    if repeated {
                        requests
                            .get_mut(&id)
                            .ok_or_else(invalid)?
                            .conflicts
                            .insert(OwnershipUnknownReason::AmbiguousRequestAssociation);
                    }
                }
                _ => return Err(invalid()),
            }
        }
        if let Some(identity) = page.retained_input() {
            match requests.get_mut(&identity.request_id) {
                Some(value) => {
                    if value.identity != *identity {
                        return Err(invalid());
                    }
                    value.retained_input = true;
                }
                None => {
                    metadata = metadata
                        .checked_add(512 + identity.descriptor_digest.len())
                        .ok_or_else(invalid)?;
                    if metadata > MAX_AUDIT_SOURCE_METADATA {
                        return Err(invalid());
                    }
                    requests.insert(
                        identity.request_id,
                        RequestSources {
                            identity: identity.clone(),
                            first: None,
                            conflicts: BTreeSet::new(),
                            retained_input: true,
                        },
                    );
                }
            }
        }
        // Every source, including empty and input-only pages, must advance the
        // sealed sequence. Interruption produces no complete coverage handle.
        store
            .advance_archive_conversation_coverage(gate, &mut scan, &page)
            .map_err(persistence)?;
    }
    let coverage = store
        .finish_archive_conversation_coverage(gate, scan)
        .map_err(persistence)?;
    if requests.len() != coverage.requests().len() {
        return Err(invalid());
    }
    for original in coverage.requests() {
        let value = requests
            .get(&original.identity.request_id)
            .ok_or_else(invalid)?;
        if original.identity != value.identity {
            return Err(invalid());
        }
    }
    ambiguous_runs(&mut requests);
    Ok(CompleteSourceObservations { coverage, requests })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn different_requests_for_one_native_run_are_all_retained_as_ambiguous() {
        let (one, _, _) = super::super::tests::fixture();
        let (mut two, _, _) = super::super::tests::fixture();
        two.identity.turn_id = one.identity.turn_id;
        two.identity.project_id = one.identity.project_id;
        two.identity.conversation_id = one.identity.conversation_id;
        let mut requests = BTreeMap::new();
        let mut bytes = 0;
        merge(&mut requests, &mut bytes, one).unwrap();
        merge(&mut requests, &mut bytes, two).unwrap();
        ambiguous_runs(&mut requests);
        assert_eq!(requests.len(), 2);
        assert!(requests.values().all(|v| v
            .conflicts
            .contains(&OwnershipUnknownReason::AmbiguousRequestAssociation)));
    }
    #[test]
    fn metadata_overflow_refuses_the_audit_without_a_truncated_success() {
        let (one, _, _) = super::super::tests::fixture();
        let mut requests = BTreeMap::new();
        let mut bytes = MAX_AUDIT_SOURCE_METADATA;
        assert!(merge(&mut requests, &mut bytes, one).is_err());
    }
}
