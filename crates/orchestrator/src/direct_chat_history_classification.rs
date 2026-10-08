//! Pure native join over exact Store-captured observations. Called again by the
//! storage publication callback only after every opaque capture is rechecked.
use super::*;

pub(super) fn classify(
    source: &sources::CompleteSourceObservations,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&codeswitch_storage::AuthenticatedAnchoredProjection>,
    session: &CoreSession,
) -> Result<Classification> {
    let native_snapshot::NativeSnapshot {
        activity,
        candidates,
        known,
        global_unknown,
        unclassified_keys,
    } = native_snapshot::observe(writers, activity, session)?;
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
                } else if original.native_file_operation {
                    NativeOwnerClassification::NativeFileOperation
                } else if original.human_workspace {
                    NativeOwnerClassification::HumanWorkspace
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
