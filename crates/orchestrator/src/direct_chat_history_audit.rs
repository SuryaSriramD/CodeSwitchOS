//! Native complete-source/native-domain join. Read observations never release a
//! writer or publish an ActiveTurn. The original dispatch gate stays owned by
//! this nonserializable result until it is dropped or a future publisher uses
//! the Store's same-transaction recheck seam.
use super::*;
use crate::project_activity::historical::{self, CurrentRunAssociations, OriginalRunAssociation};
use codeswitch_storage::{
    ordinary_archive::ArchiveConversationCoverage, DirectChatWriterKeyObservation,
    NativeCommandEvidence,
};

#[derive(Debug)]
pub enum NativeOwnerClassification {
    TargetConversation,
    OtherConversation(Uuid),
    OtherProject(Uuid),
    HumanWorkspace,
    NativeFileOperation,
    UnknownAssociation,
}
#[derive(Debug)]
pub struct NativeOwnerObservation {
    pub run_id: Uuid,
    pub classification: NativeOwnerClassification,
    pub reasons: BTreeSet<OwnershipUnknownReason>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GlobalOwnershipUnknown {
    ActivityRegistryUnavailable,
    ReservationStreamMalformed,
    AssociationStreamMalformed,
    ExecutionMapMalformed,
    UnclassifiedWriterKey,
}

pub struct HistoricalOwnershipAudit<'a> {
    store: &'a Store,
    gate: DispatchGuard<'a>,
    core: CoreSession,
    coverage: ArchiveConversationCoverage,
    writers: DirectChatWriterKeyObservation,
    activity: Option<CurrentRunAssociations>,
    requests: Vec<HistoricalRequestOwner>,
    native: Vec<NativeOwnerObservation>,
    unknown_native: BTreeSet<Uuid>,
    global_unknown: BTreeSet<GlobalOwnershipUnknown>,
    unclassified_keys: Vec<String>,
    active: HistoricalActiveObservation,
}
impl HistoricalOwnershipAudit<'_> {
    pub fn project_id(&self) -> Uuid {
        self.coverage.project_id()
    }
    pub fn conversation_id(&self) -> Uuid {
        self.coverage.conversation_id()
    }
    pub fn original_quarantine_publication(&self) -> Uuid {
        self.coverage.original_quarantine_publication()
    }
    pub fn coverage_digest(&self) -> &str {
        self.coverage.coverage_digest()
    }
    pub fn requests(&self) -> &[HistoricalRequestOwner] {
        &self.requests
    }
    pub fn native_owners(&self) -> &[NativeOwnerObservation] {
        &self.native
    }
    pub fn unknown_associations(&self) -> &BTreeSet<Uuid> {
        &self.unknown_native
    }
    pub fn global_unknown(&self) -> &BTreeSet<GlobalOwnershipUnknown> {
        &self.global_unknown
    }
    pub fn unclassified_keys(&self) -> &[String] {
        &self.unclassified_keys
    }
    pub fn active_observation(&self) -> &HistoricalActiveObservation {
        &self.active
    }

    /// Read-only recheck, not the atomic publication boundary. A future publisher
    /// must revalidate these same opaque handles together in its transaction.
    pub fn revalidate(&self, session: &CoreSession) -> Result<()> {
        if session.instance() != self.core.instance()
            || session.generation() != self.core.generation()
        {
            return Err(invalid());
        }
        self.store
            .validate_archive_conversation_coverage(&self.gate, &self.coverage)
            .map_err(persistence)?;
        self.store
            .validate_direct_chat_writer_keys(&self.gate, &self.writers)
            .map_err(persistence)?;
        if let Some(activity) = &self.activity {
            self.store
                .validate_authenticated_anchored_projection(&self.gate, activity.anchor())
                .map_err(persistence)?;
        }
        Ok(())
    }
}
struct KnownWriter {
    native: NativeWriterObservation,
    association: Option<OriginalRunAssociation>,
    consistent: bool,
}
fn map_consistent(current: &DirectChatExecutionRun, saved: &DirectChatExecutionRun) -> bool {
    current.id == saved.id
        && current.project_id == saved.project_id
        && current.human_workspace == saved.human_workspace
        && current.native_file_operation == saved.native_file_operation
        && current.finished == saved.finished
        && current.leases.len() == saved.leases.len()
        && current.leases.iter().zip(&saved.leases).all(|(a, b)| {
            a.scope == b.scope
                && a.generation == b.generation
                && a.admitted_core_generation == b.admitted_core_generation
        })
        && (!saved.unknown || current.unknown)
        && if current.finished {
            !current.unknown
                && current
                    .leases
                    .iter()
                    .all(|lease| lease.state == LeaseState::Released)
        } else if current.unknown {
            current
                .leases
                .iter()
                .all(|lease| lease.state == LeaseState::ReconciliationRequired)
        } else {
            current.leases == saved.leases
        }
}
fn association_matches(
    native: &NativeWriterObservation,
    association: &OriginalAssociation,
) -> bool {
    association.run_id == native.original.run.id
        && association.project_id == native.original.run.project_id
        && association.working_copy.project_id == native.original.run.project_id
        && !association.core_instance.is_nil()
        && association.core_generation > 0
        && native
            .original
            .run
            .leases
            .iter()
            .all(|lease| lease.admitted_core_generation == association.core_generation)
}
fn association_stream_matches(
    rows: Option<&[&codeswitch_storage::CapturedNativeEvent]>,
    association: Option<&OriginalRunAssociation>,
    project: Uuid,
) -> bool {
    if rows.is_none() && association.is_none() {
        return true;
    }
    let original_event = association.and_then(|value| {
        value
            .evidence()
            .events
            .iter()
            .find(|event| event.kind == "projectRunRegistered")
    });
    rows.is_some_and(|events| {
        events.len() == 1
            && Some(events[0].event()) == original_event
            && events[0].schema_version() == 1
            && events[0].ownership() == Some(&InventoryOwnership::project(project.to_string()))
    })
}
fn run_key(value: &str) -> Option<Uuid> {
    value
        .strip_prefix("direct.chat.writer.v1.")
        .and_then(|text| Uuid::parse_str(text).ok())
        .filter(|id| !id.is_nil() && key(*id) == value)
}
fn conversation_id(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == value)
}

impl CoordinatorService {
    /// This native-only read holds one original dispatch guard for the entire
    /// audit. It never installs an owner, grants admission, settles a lease, or
    /// activates migration. Missing native originals are reported as unknown.
    pub fn audit_historical_ordinary_owners<'a>(
        &'a self,
        session: &CoreSession,
        quarantine: Uuid,
    ) -> Result<HistoricalOwnershipAudit<'a>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let source = sources::observe(&self.store, &gate, quarantine)?;
        let writers = self
            .store
            .observe_direct_chat_writer_keys(&gate)
            .map_err(persistence)?;
        let execution = writers.execution_projection().ok_or_else(invalid)?;
        let stored: StoredExecution =
            serde_json::from_value(execution.value.clone()).map_err(persistence)?;
        if stored.snapshot.revision != execution.revision {
            return Err(invalid());
        }
        validate_session(&stored.snapshot, session)?;
        let activity = historical::current(&self.store, &gate).ok();
        let mut global_unknown = BTreeSet::new();
        if activity.is_none() {
            global_unknown.insert(GlobalOwnershipUnknown::ActivityRegistryUnavailable);
        }
        let mut candidates: BTreeSet<Uuid> =
            stored.snapshot.direct_chat_runs.keys().copied().collect();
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
            candidates.extend(activity.values().keys().copied());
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
                        .and_then(|current| current.values().get(&run))
                        .is_none_or(|association| {
                            association.project_id == native.original.run.project_id
                                && association.working_copy.project_id
                                    == native.original.run.project_id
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
                    } else if let Some(association) =
                        value.association.as_ref().filter(|association| {
                            association_matches(&value.native, association.value())
                                && activity
                                    .as_ref()
                                    .and_then(|current| current.values().get(&run))
                                    == Some(association.value())
                        })
                    {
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
        for request in source.requests.into_values() {
            let candidate = known.get(&request.identity.turn_id);
            let association = candidate
                .and_then(|candidate| candidate.association.as_ref())
                .filter(|association| {
                    candidate.is_some_and(|candidate| {
                        association_matches(&candidate.native, association.value())
                    }) && activity
                        .as_ref()
                        .and_then(|current| current.values().get(&request.identity.turn_id))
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
            let mut additional = request.conflicts;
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
                identity: request.identity,
                state,
                active_identity_proven,
            });
        }
        let active = if global_unknown.is_empty() {
            active_observation(&requests, &unknown_native)
        } else {
            HistoricalActiveObservation::ReconciliationRequired
        };
        let result = HistoricalOwnershipAudit {
            store: &self.store,
            gate,
            core: session.clone(),
            coverage: source.coverage,
            writers,
            activity,
            requests,
            native,
            unknown_native,
            global_unknown,
            unclassified_keys,
            active,
        };
        result.revalidate(session)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_orphan_association_event_cannot_be_ignored_when_original_is_valid() {
        let (_dir, service, session, project, revision) = super::super::tests::native_service();
        let writer = service
            .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
            .unwrap();
        service
            .register_project_run(
                &session,
                &writer,
                crate::project_activity::ProjectRunInput {
                    conversation_id: Uuid::new_v4().to_string(),
                    task_id: None,
                    parent_run_id: None,
                    provider: Provider::Codex,
                    objective: "Observe native association".into(),
                    depends_on: vec![],
                    parallel_enabled: false,
                },
            )
            .unwrap();
        let gate = service.store.dispatch_guard().unwrap();
        let snapshot = service
            .store
            .observe_direct_chat_writer_keys(&gate)
            .unwrap();
        let NativeCommandEvidence::Authenticated(command) = snapshot.entries()[0].registration()
        else {
            panic!("missing original registration")
        };
        let association = historical::original(command, writer.run_id).unwrap();
        let rows = snapshot.association_events().iter().collect::<Vec<_>>();
        assert!(association_stream_matches(
            Some(&rows),
            Some(&association),
            project
        ));
        let event = rows[0].event().clone();
        drop(gate);
        service
            .store
            .commit(
                "orphan-association-fixture",
                0,
                "orphan-association-fixture-command",
                &serde_json::json!({}),
                &[NewEvent::new(event.project_id, event.kind, event.payload)],
            )
            .unwrap();
        let gate = service.store.dispatch_guard().unwrap();
        let next = service
            .store
            .observe_direct_chat_writer_keys(&gate)
            .unwrap();
        let rows = next.association_events().iter().collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert!(!association_stream_matches(
            Some(&rows),
            Some(&association),
            project
        ));
    }
    #[test]
    fn original_other_conversation_classification_requires_matching_native_project_and_core() {
        let (_, native, mut association) = super::super::tests::fixture();
        assert!(association_matches(&native, &association));
        association.project_id = Uuid::new_v4();
        assert!(!association_matches(&native, &association));
        association.project_id = native.original.run.project_id;
        association.core_generation += 1;
        assert!(!association_matches(&native, &association));
    }
}
