use super::*;
use crate::native_activity::{resources::tests::Fixture, Family, State};
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::ordinary_archive::{
    ArchiveIdentityRunPhase, ArchiveSourceCensusPhase, SourceNamespace,
};
use serde_json::json;
struct Setup {
    f: Fixture,
    store: Store,
    project: Uuid,
    backend: Backend,
}
impl Setup {
    fn new() -> Self {
        let f = Fixture::new();
        let runtime = f.runtime();
        let directory = runtime.lock().unwrap().application_directory.clone();
        let project_root = directory.join("source-project");
        std::fs::create_dir(&project_root).unwrap();
        let project = f
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Source census".into(),
                    root_path: project_root.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let store = Store::open(directory.join("state.db"), &[71; 32]).unwrap();
        store.commit(SourceNamespace::Journal.key(),0,"original-census-source",&json!({"conversations":[{"id":Uuid::new_v4(),"projectId":project,"title":"Actual source","updatedAt":1,"turns":[]}]}),&[]).unwrap();
        {
            let gate = store.dispatch_guard().unwrap();
            store
                .begin_archive_migration(&gate, &"a".repeat(64), 0)
                .unwrap();
        }
        let mut identities = {
            let gate = store.dispatch_guard().unwrap();
            store.open_archive_identity_migration_run(&gate).unwrap()
        };
        while identities.phase() != ArchiveIdentityRunPhase::CompleteIdentityCoverage {
            let gate = store.dispatch_guard().unwrap();
            store
                .step_archive_identity_migration_run(&gate, &mut identities)
                .unwrap();
        }
        let backend = Backend {
            service: Arc::clone(&f.service),
            session: Arc::clone(&f.session),
            blobs: Arc::clone(&f.blobs),
            workspace_root: runtime.lock().unwrap().workspace_root.clone(),
            _application_lock: f.lease.try_clone().unwrap(),
        };
        Self {
            f,
            store,
            project,
            backend,
        }
    }
}
#[test]
fn actual_driver_consumes_source_pages_and_lost_adapter_keeps_original_native_slot() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let weak = Arc::downgrade(&driver.native);
    assert_eq!(driver.source_progress().unwrap().revision, 0);
    for _ in 0..12 {
        if driver.source_progress().unwrap().phase == ArchiveSourceCensusPhase::SourceFactsCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let completed = driver.source_progress().unwrap();
    assert_eq!(
        completed.phase,
        ArchiveSourceCensusPhase::SourceFactsCollected
    );
    assert_eq!(completed.pages, 1);
    drop(driver);
    assert!(weak.upgrade().unwrap().lock().unwrap().is_some());
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let collection = ledger.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert!(observed
        .entries()
        .iter()
        .any(|entry| entry.family == Family::ArchiveBackfill
            && entry.state == State::LostRecoveryRequired));
    assert!(!observed.missing_coverage().is_empty());
    let inspected =
        s.f.service
            .inspect_ordinary_history_source_census(
                &s.f.session,
                s.project,
                completed.epoch,
                completed.run_id,
            )
            .unwrap();
    assert_eq!(inspected.phase, ArchiveSourceCensusPhase::Revalidating);
}
#[test]
fn closed_collection_refuses_new_source_owner_while_admitted_step_invalidates_observation() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    collection.revalidate(&before).unwrap();
    drop(collection);
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    driver.step_source_pages().unwrap();
    assert!(collection.revalidate(&before).is_err());
    assert_eq!(driver.source_progress().unwrap().revision, 1);
}
#[test]
fn original_core_loss_refuses_first_intent_and_keeps_charged_native_owner() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let weak = Arc::downgrade(&driver.native);
    let _new_core = s.f.service.begin_execution_lifecycle().unwrap();
    let before = s.store.load_projection("execution.authority.v1").unwrap();
    assert!(driver.step_source_pages().is_err());
    assert_eq!(driver.source_progress().unwrap().revision, 0);
    assert_eq!(
        s.store.load_projection("execution.authority.v1").unwrap(),
        before
    );
    drop(driver);
    assert!(weak.upgrade().is_some());
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
}
#[test]
fn failed_open_is_held_and_other_project_cannot_bypass_the_global_source_slot() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, Uuid::new_v4()).is_err());
    // The original slot was retained before the native catalog check failed.
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let collection = ledger.collect().unwrap();
    assert!(!collection.observe().unwrap().entries().is_empty());
}

#[derive(Clone, Copy, Default)]
enum OpenFault {
    #[default]
    None,
    PoisonSlot,
    PoisonPostcheck,
}
type WeakSourceSlot = std::sync::Weak<
    Mutex<Option<codeswitch_orchestrator::ordinary_history::OrdinaryHistorySourceCensus>>,
>;
thread_local! {
    static OPEN_FAULT: std::cell::Cell<OpenFault> = const { std::cell::Cell::new(OpenFault::None) };
    static OPEN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RETAINED_SLOT: std::cell::RefCell<Option<WeakSourceSlot>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn before_slot_lock(slot: &SourceSlot) {
    RETAINED_SLOT.with(|held| *held.borrow_mut() = Some(Arc::downgrade(slot)));
    if OPEN_FAULT.with(|fault| matches!(fault.get(), OpenFault::PoisonSlot)) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = slot.lock().unwrap();
            panic!("disposable original slot poison");
        }));
    }
}
pub(super) fn before_native_open() {
    OPEN_CALLS.with(|calls| calls.set(calls.get() + 1));
}
pub(super) fn after_native_install(activity: &archive_backfill::Original) {
    if OPEN_FAULT.with(|fault| matches!(fault.get(), OpenFault::PoisonPostcheck)) {
        activity.poison_source_ledger_for_test();
    }
}
#[test]
fn poisoned_slot_precedes_native_open_and_failed_postcheck_retains_actual_original() {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OPEN_FAULT.with(|fault| fault.set(OpenFault::None));
        }
    }
    for fault in [OpenFault::PoisonSlot, OpenFault::PoisonPostcheck] {
        let s = Setup::new();
        let ledger = NativeActivity::new();
        OPEN_FAULT.with(|selected| selected.set(fault));
        OPEN_CALLS.with(|calls| calls.set(0));
        let _reset = Reset;
        assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
        let slot = RETAINED_SLOT.with(|held| held.borrow().as_ref().unwrap().upgrade().unwrap());
        match fault {
            OpenFault::PoisonSlot => {
                assert_eq!(OPEN_CALLS.with(|calls| calls.get()), 0);
                assert!(slot.lock().err().unwrap().into_inner().is_none());
            }
            OpenFault::PoisonPostcheck => {
                assert_eq!(OPEN_CALLS.with(|calls| calls.get()), 1);
                let held = slot.lock().unwrap();
                let original = held
                    .as_ref()
                    .expect("original survives failed ledger postcheck");
                assert_eq!(
                    original.progress().phase,
                    ArchiveSourceCensusPhase::IntentPending
                );
                assert_eq!(original.progress().revision, 0);
            }
            OpenFault::None => unreachable!(),
        }
        OPEN_FAULT.with(|fault| fault.set(OpenFault::None));
        assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    }
}

#[test]
fn same_original_driver_continues_into_durable_q_range_without_new_activity_owner() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let original_slot = Arc::clone(&driver.native);
    for _ in 0..12 {
        if driver.source_progress().unwrap().phase == ArchiveSourceCensusPhase::SourceFactsCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let source = driver.source_progress().unwrap();
    assert_eq!(source.phase, ArchiveSourceCensusPhase::SourceFactsCollected);
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    driver.step_source_pages().unwrap();
    assert!(collection.revalidate(&before).is_err());
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingOriginals
    );
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    for _ in 0..256 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::OriginalChainCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let completed = driver.source_progress().unwrap();
    assert_eq!(
        completed.phase,
        ArchiveSourceCensusPhase::OriginalChainCollected
    );
    assert_eq!(completed.run_id, source.run_id);
    assert!(completed.originals > 0);
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let historical =
        s.f.service
            .inspect_ordinary_history_source_census(
                &s.f.session,
                s.project,
                completed.epoch,
                completed.run_id,
            )
            .unwrap();
    assert_eq!(historical.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(historical.originals, completed.originals);
    let _new_core = s.f.service.begin_execution_lifecycle().unwrap();
    assert!(driver.step_source_pages().is_err());
    drop(driver);
    assert!(original_slot.lock().unwrap().is_some());
    assert!(!collection.observe().unwrap().missing_coverage().is_empty());
}

#[test]
fn same_original_driver_collects_command_surfaces_without_retiring_its_native_obligation() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let original_slot = Arc::clone(&driver.native);
    let original = driver.source_progress().unwrap().run_id;
    for _ in 0..256 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::OriginalChainCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::OriginalChainCollected
    );
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    driver.step_source_pages().unwrap();
    assert!(collection.revalidate(&before).is_err());
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingCommandSurfaces
    );
    for _ in 0..4096 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::CommandSurfacesCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let complete = driver.source_progress().unwrap();
    assert_eq!(
        complete.phase,
        ArchiveSourceCensusPhase::CommandSurfacesCollected
    );
    assert_eq!(complete.run_id, original);
    assert!(complete.command_surface_rows > 0);
    assert!(complete.deferred_inventory_rows > 0);
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let cold = s
        .f
        .service
        .inspect_ordinary_history_source_census(&s.f.session, s.project, complete.epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(cold.command_surface_rows, complete.command_surface_rows);
}

#[test]
fn same_original_driver_collects_event_relations_without_retiring_its_native_obligation() {
    let s = Setup::new();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let original_slot = Arc::clone(&driver.native);
    let original = driver.source_progress().unwrap().run_id;
    for _ in 0..10000 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::CommandSurfacesCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CommandSurfacesCollected
    );
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    driver.step_source_pages().unwrap();
    assert!(collection.revalidate(&before).is_err());
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingEventRelations
    );
    for _ in 0..20000 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::EventRelationsCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let complete = driver.source_progress().unwrap();
    assert_eq!(
        complete.phase,
        ArchiveSourceCensusPhase::EventRelationsCollected
    );
    assert_eq!(complete.run_id, original);
    assert!(complete.event_relation_rows > 0);
    assert!(complete.deferred_event_inventory_rows > 0);
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let cold = s
        .f
        .service
        .inspect_ordinary_history_source_census(&s.f.session, s.project, complete.epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(cold.event_relation_rows, complete.event_relation_rows);
}

#[test]
fn same_original_driver_collects_projection_resources_and_search_without_releasing_custody() {
    let s = Setup::new();
    let physical =
        s.f.blobs
            .put(b"unattributed physical census fixture")
            .unwrap();
    let ledger = NativeActivity::new();
    let mut driver =
        OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).unwrap();
    let original_slot = Arc::clone(&driver.native);
    let original = driver.source_progress().unwrap().run_id;
    for _ in 0..10000 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::EventRelationsCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::EventRelationsCollected
    );
    let collection = ledger.collect().unwrap();
    let before = collection.observe().unwrap();
    driver.step_source_pages().unwrap();
    assert!(collection.revalidate(&before).is_err());
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingProjectionResources
    );
    for _ in 0..20000 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::SearchRelationsCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let complete = driver.source_progress().unwrap();
    assert_eq!(
        complete.phase,
        ArchiveSourceCensusPhase::SearchRelationsCollected
    );
    assert_eq!(complete.run_id, original);
    assert!(complete.projection_resource_rows > 0);
    assert!(complete.deferred_projection_rows > 0);
    assert!(complete.search_relation_rows > 0);
    assert_eq!(complete.search_relation_blockers, 0);
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let cold = s
        .f
        .service
        .inspect_ordinary_history_source_census(&s.f.session, s.project, complete.epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(
        cold.projection_resource_rows,
        complete.projection_resource_rows
    );
    assert_eq!(cold.search_relation_rows, complete.search_relation_rows);
    // Continue through the same production adapter and application-instance
    // owner. The empty authenticated root still requires its own durable page.
    driver.step_source_pages().unwrap();
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingRequestRelations
    );
    driver.step_source_pages().unwrap();
    let reverse = driver.source_progress().unwrap();
    assert_eq!(
        reverse.phase,
        ArchiveSourceCensusPhase::RequestRelationsCollected
    );
    assert_eq!(reverse.run_id, original);
    assert_eq!(reverse.request_relation_nodes, 1);
    assert_eq!(reverse.request_relation_leaves, 0);
    assert_eq!(reverse.request_relation_blockers, 0);
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
    let cold = s
        .f
        .service
        .inspect_ordinary_history_source_census(&s.f.session, s.project, reverse.epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(cold.request_relation_nodes, 1);
    assert_eq!(cold.request_relation_leaves, 0);
    driver.step_source_pages().unwrap();
    assert_eq!(
        driver.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingPhysicalEntries
    );
    for _ in 0..8 {
        if driver.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::PhysicalEntriesCollected
        {
            break;
        }
        driver.step_source_pages().unwrap();
    }
    let physical_progress = driver.source_progress().unwrap();
    assert_eq!(
        physical_progress.phase,
        ArchiveSourceCensusPhase::PhysicalEntriesCollected
    );
    assert_eq!(physical_progress.run_id, original);
    assert_eq!(physical_progress.physical_entries, 1);
    assert_eq!(physical_progress.authenticated_physical_entries, 1);
    assert_eq!(physical_progress.unattributed_physical_entries, 1);
    assert_eq!(physical_progress.physical_owner_facts, 0);
    assert_eq!(
        s.f.blobs.get(&physical).unwrap(),
        b"unattributed physical census fixture"
    );
    assert!(Arc::ptr_eq(&original_slot, &driver.native));
    assert_eq!(
        collection.observe().unwrap().entries().len(),
        before.entries().len()
    );
    assert!(OriginBackfillDriver::open_source_pages(&s.backend, &ledger, s.project).is_err());
}

#[test]
fn actual_cold_driver_revalidates_original_pages_before_continuing_and_retains_its_native_fence() {
    let s = Setup::new();
    let old_ledger = NativeActivity::new();
    let mut original =
        OriginBackfillDriver::open_source_pages(&s.backend, &old_ledger, s.project).unwrap();
    for _ in 0..12 {
        if original.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::SourceFactsCollected
        {
            break;
        }
        original.step_source_pages().unwrap();
    }
    let saved = original.source_progress().unwrap();
    assert_eq!(saved.phase, ArchiveSourceCensusPhase::SourceFactsCollected);
    drop(original);
    assert!(OriginBackfillDriver::reopen_source_pages(
        &s.backend,
        &old_ledger,
        s.project,
        saved.epoch,
        saved.run_id
    )
    .is_err());
    // A replacement application ledger supplies new native custody. The saved
    // census run selects history only and must revalidate before continuation.
    let ledger = NativeActivity::new();
    let mut recovered = OriginBackfillDriver::reopen_source_pages(
        &s.backend,
        &ledger,
        s.project,
        saved.epoch,
        saved.run_id,
    )
    .unwrap();
    let weak = Arc::downgrade(&recovered.native);
    assert_eq!(
        recovered.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::Revalidating
    );
    let key = format!(
        "ordinary.archive.v1.census-run.{}.{}",
        saved.epoch, saved.run_id
    );
    let before = s.store.load_projection(&key).unwrap();
    for _ in 0..24 {
        if recovered.source_progress().unwrap().phase != ArchiveSourceCensusPhase::Revalidating {
            break;
        }
        assert!(recovered.step_source_pages().unwrap().recovered);
        assert_eq!(s.store.load_projection(&key).unwrap(), before);
    }
    let validated = recovered.source_progress().unwrap();
    assert_eq!(validated, saved);
    recovered.step_source_pages().unwrap();
    let next = recovered.source_progress().unwrap();
    assert_eq!(next.run_id, saved.run_id);
    assert_eq!(next.revision, saved.revision + 1);
    assert_eq!(next.phase, ArchiveSourceCensusPhase::CollectingOriginals);
    drop(recovered);
    assert!(weak.upgrade().unwrap().lock().unwrap().is_some());
    let collection = ledger.collect().unwrap();
    assert!(collection
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|entry| entry.family == Family::ArchiveBackfill
            && entry.state == State::LostRecoveryRequired));
    assert!(!collection.observe().unwrap().missing_coverage().is_empty());
}

#[test]
fn actual_cold_driver_rechecks_visited_original_chain_pages_before_advancing_the_same_run() {
    let s = Setup::new();
    let old_ledger = NativeActivity::new();
    let mut original =
        OriginBackfillDriver::open_source_pages(&s.backend, &old_ledger, s.project).unwrap();
    for _ in 0..32 {
        if original.source_progress().unwrap().original_pages > 0 {
            break;
        }
        original.step_source_pages().unwrap();
    }
    let saved = original.source_progress().unwrap();
    assert_eq!(saved.original_pages, 1);
    drop(original);
    let ledger = NativeActivity::new();
    let mut recovered = OriginBackfillDriver::reopen_source_pages(
        &s.backend,
        &ledger,
        s.project,
        saved.epoch,
        saved.run_id,
    )
    .unwrap();
    let key = format!(
        "ordinary.archive.v1.census-run.{}.{}",
        saved.epoch, saved.run_id
    );
    let before = s.store.load_projection(&key).unwrap();
    for _ in 0..40 {
        if recovered.source_progress().unwrap().phase != ArchiveSourceCensusPhase::Revalidating {
            break;
        }
        assert!(recovered.step_source_pages().unwrap().recovered);
        assert_eq!(s.store.load_projection(&key).unwrap(), before);
    }
    assert_eq!(recovered.source_progress().unwrap(), saved);
    recovered.step_source_pages().unwrap();
    let next = recovered.source_progress().unwrap();
    assert_eq!(next.run_id, saved.run_id);
    assert_eq!(next.revision, saved.revision + 1);
    drop(recovered);
    assert!(ledger
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|entry| entry.family == Family::ArchiveBackfill
            && entry.state == State::LostRecoveryRequired));
}

#[test]
fn actual_core_startup_is_checkpointed_before_the_same_cold_census_can_continue() {
    let s = Setup::new();
    let old_ledger = NativeActivity::new();
    let mut original =
        OriginBackfillDriver::open_source_pages(&s.backend, &old_ledger, s.project).unwrap();
    for _ in 0..12 {
        if original.source_progress().unwrap().phase
            == ArchiveSourceCensusPhase::SourceFactsCollected
        {
            break;
        }
        original.step_source_pages().unwrap();
    }
    let saved = original.source_progress().unwrap();
    assert_eq!(saved.phase, ArchiveSourceCensusPhase::SourceFactsCollected);
    drop(original);
    let current = Arc::new(s.f.service.begin_execution_lifecycle().unwrap());
    assert_ne!(current.instance(), s.backend.session.instance());
    let backend = Backend {
        service: Arc::clone(&s.backend.service),
        session: current,
        blobs: Arc::clone(&s.backend.blobs),
        workspace_root: s.backend.workspace_root.clone(),
        _application_lock: s.f.lease.try_clone().unwrap(),
    };
    let ledger = NativeActivity::new();
    let mut recovered = OriginBackfillDriver::reopen_source_pages(
        &backend,
        &ledger,
        s.project,
        saved.epoch,
        saved.run_id,
    )
    .unwrap();
    let key = format!(
        "ordinary.archive.v1.census-run.{}.{}",
        saved.epoch, saved.run_id
    );
    let before = s.store.load_projection(&key).unwrap();
    for _ in 0..32 {
        if recovered.source_progress().unwrap().phase != ArchiveSourceCensusPhase::Revalidating {
            break;
        }
        assert!(recovered.step_source_pages().unwrap().recovered);
        assert_eq!(s.store.load_projection(&key).unwrap(), before);
    }
    assert_eq!(recovered.source_progress().unwrap(), saved);
    recovered.step_source_pages().unwrap();
    let checkpoint = s.store.load_projection(&key).unwrap().unwrap();
    assert_eq!(checkpoint.revision, saved.revision + 1);
    assert_eq!(checkpoint.value["format"], 2);
    assert_eq!(
        checkpoint.value["resume"]["instance"],
        backend.session.instance().to_string()
    );
    assert_eq!(
        recovered.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::SourceFactsCollected
    );
    recovered.step_source_pages().unwrap();
    assert_eq!(
        recovered.source_progress().unwrap().phase,
        ArchiveSourceCensusPhase::CollectingOriginals
    );
    assert_eq!(recovered.source_progress().unwrap().run_id, saved.run_id);
    drop(recovered);
    assert!(ledger
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|e| e.family == Family::ArchiveBackfill && e.state == State::LostRecoveryRequired));
}

#[test]
fn actual_core_restart_revalidates_mutable_inventory_and_only_its_control_suffix() {
    let s = Setup::new();
    let old_ledger = NativeActivity::new();
    let mut original =
        OriginBackfillDriver::open_source_pages(&s.backend, &old_ledger, s.project).unwrap();
    for _ in 0..100 {
        if original.source_progress().unwrap().deferred_inventory_rows >= 4 {
            break;
        }
        original.step_source_pages().unwrap();
    }
    let saved = original.source_progress().unwrap();
    assert!(saved.deferred_inventory_rows >= 4);
    assert_eq!(
        saved.phase,
        ArchiveSourceCensusPhase::CollectingCommandSurfaces
    );
    drop(original);
    let current = Arc::new(s.f.service.begin_execution_lifecycle().unwrap());
    let backend = Backend {
        service: Arc::clone(&s.backend.service),
        session: current,
        blobs: Arc::clone(&s.backend.blobs),
        workspace_root: s.backend.workspace_root.clone(),
        _application_lock: s.f.lease.try_clone().unwrap(),
    };
    let ledger = NativeActivity::new();
    let mut recovered = OriginBackfillDriver::reopen_source_pages(
        &backend,
        &ledger,
        s.project,
        saved.epoch,
        saved.run_id,
    )
    .unwrap();
    let key = format!(
        "ordinary.archive.v1.census-run.{}.{}",
        saved.epoch, saved.run_id
    );
    let before = s.store.load_projection(&key).unwrap();
    for _ in 0..1024 {
        if recovered.source_progress().unwrap().phase != ArchiveSourceCensusPhase::Revalidating {
            break;
        }
        assert!(recovered.step_source_pages().unwrap().recovered);
        assert_eq!(s.store.load_projection(&key).unwrap(), before);
    }
    assert_eq!(recovered.source_progress().unwrap(), saved);
    recovered.step_source_pages().unwrap();
    assert_eq!(
        recovered.source_progress().unwrap().command_surface_rows,
        saved.command_surface_rows
    );
    assert_eq!(
        recovered.source_progress().unwrap().revision,
        saved.revision + 1
    );
    recovered.step_source_pages().unwrap();
    assert!(recovered.source_progress().unwrap().command_surface_rows > saved.command_surface_rows);
    drop(recovered);
    assert!(ledger
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .iter()
        .any(|e| e.family == Family::ArchiveBackfill && e.state == State::LostRecoveryRequired));
}
