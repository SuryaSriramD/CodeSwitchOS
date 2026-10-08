//! Pure native join over exact Store-captured observations. Called again by the
//! storage publication callback only after every opaque capture is rechecked.
use super::*;

pub(super) fn classify(
    source: &sources::CompleteSourceObservations,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&codeswitch_storage::AuthenticatedAnchoredProjection>,
    session: &CoreSession,
) -> Result<Classification> {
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
    let accepted_source_runs: BTreeSet<_> = source
        .requests
        .values()
        .filter(|request| request.first.is_some())
        .map(|request| request.identity.turn_id)
        .collect();
    let mut native = Vec::with_capacity(candidates.len());
    let mut unknown_native = BTreeSet::new();
    for run in candidates {
        let mut reasons = BTreeSet::new();
        let classification = match known.get(&run) {
            Some(value) if value.consistent => {
                let original = &value.native.original.run;
                if original.project_id != source.coverage.project_id() {
                    NativeOwnerClassification::OtherProject(original.project_id)
                } else if original.human_workspace {
                    NativeOwnerClassification::HumanWorkspace
                } else if original.native_file_operation {
                    NativeOwnerClassification::NativeFileOperation
                } else if let Some(association) = value.association.as_ref().filter(|association| {
                    association_matches(&value.native, association.value())
                        && activity.as_ref().and_then(|current| current.get(&run))
                            == Some(association.value())
                }) {
                    match conversation_id(&association.value().conversation_id) {
                        Some(id) if id == source.coverage.conversation_id() => {
                            if accepted_source_runs.contains(&run) {
                                NativeOwnerClassification::TargetConversation
                            } else {
                                reasons.insert(OwnershipUnknownReason::UnknownAssociation);
                                NativeOwnerClassification::UnknownAssociation
                            }
                        }
                        Some(id) => NativeOwnerClassification::OtherConversation(id),
                        None => {
                            reasons.insert(OwnershipUnknownReason::UnknownAssociation);
                            NativeOwnerClassification::UnknownAssociation
                        }
                    }
                } else {
                    reasons.insert(OwnershipUnknownReason::MissingOriginalAssociation);
                    NativeOwnerClassification::UnknownAssociation
                }
            }
            Some(_) => {
                reasons.insert(OwnershipUnknownReason::InvalidNativeOwnership);
                NativeOwnerClassification::UnknownAssociation
            }
            None => {
                reasons.insert(OwnershipUnknownReason::UnprovenNativeOrigin);
                NativeOwnerClassification::UnknownAssociation
            }
        };
        if matches!(
            classification,
            NativeOwnerClassification::UnknownAssociation
        ) {
            unknown_native.insert(run);
        }
        native.push(NativeOwnerObservation {
            run_id: run,
            classification,
            reasons,
        });
    }
    let mut requests = Vec::with_capacity(source.requests.len());
    for request in source.requests.values() {
        let candidate = known.get(&request.identity.turn_id);
        let association = candidate
            .and_then(|candidate| candidate.association.as_ref())
            .filter(|association| {
                candidate.is_some_and(|candidate| {
                    association_matches(&candidate.native, association.value())
                }) && activity
                    .as_ref()
                    .and_then(|current| current.get(&request.identity.turn_id))
                    == Some(association.value())
            });
        let mut state = match &request.first {
            Some(first) => classify_request(
                first,
                &[],
                candidate.map(|candidate| &candidate.native),
                association.map(OriginalRunAssociation::value),
            ),
            None => HistoricalOwnerState::Unresolved(BTreeSet::from([
                OwnershipUnknownReason::MissingNativeOwner,
            ])),
        };
        let mut additional = request.conflicts.clone();
        if candidate.is_some_and(|candidate| !candidate.consistent) {
            additional.insert(OwnershipUnknownReason::InvalidNativeOwnership);
        }
        if !additional.is_empty() {
            match &mut state {
                HistoricalOwnerState::Settled => {
                    state = HistoricalOwnerState::Unresolved(additional)
                }
                HistoricalOwnerState::Unresolved(reasons) => reasons.extend(additional),
            }
        }
        let active_identity_proven = request.first.is_some()
            && association.is_some()
            && candidate.is_some_and(|candidate| candidate.consistent);
        requests.push(HistoricalRequestOwner {
            identity: request.identity.clone(),
            state,
            active_identity_proven,
        });
    }
    let active = if global_unknown.is_empty() {
        active_observation(&requests, &unknown_native)
    } else {
        HistoricalActiveObservation::ReconciliationRequired
    };
    Ok(Classification {
        requests,
        native,
        unknown_native,
        global_unknown,
        unclassified_keys,
        active,
    })
}
