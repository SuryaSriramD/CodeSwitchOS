//! One pure native-domain observation shared by historical resolution and the
//! final startup cutover audit. Every candidate and original proof is captured
//! by Store; this decoder never loads mutable state or accepts saved verdicts.
use super::*;

pub(super) struct NativeSnapshot {
    pub(super) activity: Option<BTreeMap<Uuid, OriginalAssociation>>,
    pub(super) candidates: BTreeSet<Uuid>,
    pub(super) known: BTreeMap<Uuid, KnownWriter>,
    pub(super) global_unknown: BTreeSet<GlobalOwnershipUnknown>,
    pub(super) unclassified_keys: Vec<String>,
}

pub(super) fn observe(
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&codeswitch_storage::AuthenticatedAnchoredProjection>,
    session: &CoreSession,
) -> Result<NativeSnapshot> {
    // Re-decode the exact activity bytes inside the transaction callback too;
    // the earlier interpreted map is not a substitute for the rechecked input.
    let activity = activity.map(historical::values_from_anchor).transpose()?;
    let execution = writers.execution_projection().ok_or_else(invalid)?;
    let stored: StoredExecution =
        serde_json::from_value(execution.value.clone()).map_err(persistence)?;
    if stored.snapshot.revision != execution.revision {
        return Err(invalid());
    }
    validate_session(&stored.snapshot, session)?;
    let mut global_unknown = BTreeSet::new();
    if activity.is_none() {
        global_unknown.insert(GlobalOwnershipUnknown::ActivityRegistryUnavailable);
    }
    let mut candidates: BTreeSet<Uuid> = stored.snapshot.direct_chat_runs.keys().copied().collect();
    let mut unclassified_keys = Vec::new();
    let mut reservation_rows: BTreeMap<Uuid, Vec<&codeswitch_storage::CapturedNativeEvent>> =
        BTreeMap::new();
    for event in writers.reservation_events() {
        let original =
            serde_json::from_value::<DirectChatExecutionRun>(event.event().payload.clone());
        match original {
            Ok(original) if !original.id.is_nil() => {
                candidates.insert(original.id);
                reservation_rows.entry(original.id).or_default().push(event);
            }
            _ => {
                global_unknown.insert(GlobalOwnershipUnknown::ReservationStreamMalformed);
            }
        }
    }
    let mut association_rows: BTreeMap<Uuid, Vec<&codeswitch_storage::CapturedNativeEvent>> =
        BTreeMap::new();
    for event in writers.association_events() {
        let run = event
            .event()
            .project_id
            .strip_prefix("project.run.association.v1.")
            .and_then(conversation_id);
        if let Some(run) = run {
            candidates.insert(run);
            association_rows.entry(run).or_default().push(event);
            match serde_json::from_value::<OriginalAssociation>(event.event().payload.clone()) {
                Ok(value)
                    if value.run_id == run
                        && event.event().kind == "projectRunRegistered"
                        && event.schema_version() == 1 => {}
                Ok(value) => {
                    if !value.run_id.is_nil() {
                        candidates.insert(value.run_id);
                    }
                    global_unknown.insert(GlobalOwnershipUnknown::AssociationStreamMalformed);
                }
                Err(_) => {
                    global_unknown.insert(GlobalOwnershipUnknown::AssociationStreamMalformed);
                }
            }
        } else {
            global_unknown.insert(GlobalOwnershipUnknown::AssociationStreamMalformed);
        }
    }
    for (id, run) in &stored.snapshot.direct_chat_runs {
        if id.is_nil() || *id != run.id {
            global_unknown.insert(GlobalOwnershipUnknown::ExecutionMapMalformed);
            if !run.id.is_nil() {
                candidates.insert(run.id);
            }
        }
    }
    if let Some(activity) = &activity {
        candidates.extend(activity.keys().copied());
    }
    let mut known = BTreeMap::new();
    for entry in writers.entries() {
        let Some(run) = run_key(entry.key()) else {
            global_unknown.insert(GlobalOwnershipUnknown::UnclassifiedWriterKey);
            unclassified_keys.push(entry.key().to_owned());
            continue;
        };
        candidates.insert(run);
        if let Ok(native) = writer_from_capture(entry) {
            let reserved = reservation_rows
                .get(&run)
                .filter(|rows| rows.len() == 1)
                .and_then(|rows| rows.first());
            let stream_matches = reserved.is_some_and(|event| {
                event.schema_version() == 1
                    && event.event() == &native.original_command.events[0]
                    && event.ownership()
                        == Some(&InventoryOwnership::project(
                            native.original.run.project_id.to_string(),
                        ))
            });
            let mut consistent = stream_matches
                && stored
                    .snapshot
                    .direct_chat_runs
                    .get(&run)
                    .is_some_and(|current| map_consistent(current, &native.current.run))
                && activity
                    .as_ref()
                    .and_then(|current| current.get(&run))
                    .is_none_or(|association| {
                        association.project_id == native.original.run.project_id
                            && association.working_copy.project_id == native.original.run.project_id
                    });
            let association = match entry.registration() {
                NativeCommandEvidence::Authenticated(command) => {
                    historical::original(command, run).ok()
                }
                NativeCommandEvidence::Unproven => None,
            };
            consistent &= association_stream_matches(
                association_rows.get(&run).map(Vec::as_slice),
                association.as_ref(),
                native.original.run.project_id,
            );
            known.insert(
                run,
                KnownWriter {
                    native,
                    association,
                    consistent,
                },
            );
        }
    }
    // All native candidate families are retained; overflow refuses the
    // audit rather than removing unknown owners to fit the intended limit.
    if candidates.len() > MAX_RUNS {
        return Err(invalid());
    }
    Ok(NativeSnapshot {
        activity,
        candidates,
        known,
        global_unknown,
        unclassified_keys,
    })
}
