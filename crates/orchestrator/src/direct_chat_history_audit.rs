//! Native complete-source/native-domain join. Read observations never release a
//! writer or publish an ActiveTurn. The original dispatch gate stays owned by
//! this nonserializable result until it is dropped or consumed into the native
//! resolution owner's Store-controlled atomic recheck and publication seam.
use super::*;
use crate::project_activity::historical::{self, CurrentRunAssociations, OriginalRunAssociation};
use codeswitch_storage::{DirectChatWriterKeyObservation, NativeCommandEvidence};

#[path = "direct_chat_history_activation.rs"]
mod activation;
#[path = "direct_chat_history_classification.rs"]
mod classification;
#[path = "direct_chat_history_native_snapshot.rs"]
mod native_snapshot;
pub use activation::{archive_activation_owner_queries, validate_archive_activation_owners};
#[path = "direct_chat_history_resolution.rs"]
mod resolution;
pub use resolution::HistoricalOwnershipResolution;
#[path = "direct_chat_history_settlement.rs"]
mod settlement;
pub use settlement::NativeArchiveWriterSettlement;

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
    source: sources::CompleteSourceObservations,
    writers: DirectChatWriterKeyObservation,
    activity: Option<CurrentRunAssociations>,
    report: Classification,
}
/// Recomputed inside the transaction callback; never serialized or accepted
/// from callers as a publication verdict.
struct Classification {
    requests: Vec<HistoricalRequestOwner>,
    native: Vec<NativeOwnerObservation>,
    unknown_native: BTreeSet<Uuid>,
    global_unknown: BTreeSet<GlobalOwnershipUnknown>,
    unclassified_keys: Vec<String>,
    active: HistoricalActiveObservation,
}
impl HistoricalOwnershipAudit<'_> {
    pub fn project_id(&self) -> Uuid {
        self.source.coverage.project_id()
    }
    pub fn conversation_id(&self) -> Uuid {
        self.source.coverage.conversation_id()
    }
    pub fn original_quarantine_publication(&self) -> Uuid {
        self.source.coverage.original_quarantine_publication()
    }
    pub fn coverage_digest(&self) -> &str {
        self.source.coverage.coverage_digest()
    }
    pub fn requests(&self) -> &[HistoricalRequestOwner] {
        &self.report.requests
    }
    pub fn native_owners(&self) -> &[NativeOwnerObservation] {
        &self.report.native
    }
    pub fn unknown_associations(&self) -> &BTreeSet<Uuid> {
        &self.report.unknown_native
    }
    pub fn global_unknown(&self) -> &BTreeSet<GlobalOwnershipUnknown> {
        &self.report.global_unknown
    }
    pub fn unclassified_keys(&self) -> &[String] {
        &self.report.unclassified_keys
    }
    pub fn active_observation(&self) -> &HistoricalActiveObservation {
        &self.report.active
    }

    fn same_core(&self, session: &CoreSession) -> Result<()> {
        if session.instance() != self.core.instance()
            || session.generation() != self.core.generation()
        {
            return Err(invalid());
        }
        Ok(())
    }
    /// Read-only recheck, never a substitute for the consuming resolution's
    /// single-transaction recheck and native classification callback.
    pub fn revalidate(&self, session: &CoreSession) -> Result<()> {
        self.same_core(session)?;
        self.store
            .validate_archive_conversation_coverage(&self.gate, &self.source.coverage)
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
        let activity = historical::current(&self.store, &gate).ok();
        let report = classification::classify(
            &source,
            &writers,
            activity.as_ref().map(CurrentRunAssociations::anchor),
            session,
        )?;
        let result = HistoricalOwnershipAudit {
            store: &self.store,
            gate,
            core: session.clone(),
            source,
            writers,
            activity,
            report,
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

#[path = "direct_chat_history_domain_backfill.rs"]
mod domain_backfill;
pub(crate) use domain_backfill::domain_origin_native_run;
pub use domain_backfill::DomainOriginNativeRun;
