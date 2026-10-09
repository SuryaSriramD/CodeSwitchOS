use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_storage::{
    ordinary_archive::{ArchiveMigrationFreeze, SourceNamespace},
    Store,
};
use serde_json::json;

fn freeze(f: &Fixture, count: usize) -> ArchiveMigrationFreeze {
    let runtime = f.runtime();
    let directory = runtime.lock().unwrap().application_directory.clone();
    let store = Store::open(directory.join("state.db"), &[71; 32]).unwrap();
    store.commit(SourceNamespace::Journal.key(),0,"identity-native-source",&json!({"conversations":[{"id":Uuid::new_v4(),"projectId":Uuid::new_v4(),"turns":(0..count).map(|_|json!({"id":Uuid::new_v4(),"commandId":Uuid::new_v4()})).collect::<Vec<_>>()}]}),&[]).unwrap();
    let guard = store.dispatch_guard().unwrap();
    store
        .begin_archive_migration(&guard, &"a".repeat(64), 0)
        .unwrap()
}
fn retain(
    f: &Fixture,
    ledger: &Arc<NativeActivity>,
    freeze: &ArchiveMigrationFreeze,
) -> Result<Original> {
    Original::retain(
        ledger,
        freeze.manifest.epoch,
        freeze.manifest.digest().unwrap(),
        &f.service,
        &f.session,
        &f.blobs,
        &f.lease,
    )
}
#[test]
fn original_ledger_retains_actual_cached_run_after_caller_loss() {
    let f = Fixture::new();
    let frozen = freeze(&f, 2);
    let ledger = NativeActivity::new();
    let mut original = retain(&f, &ledger, &frozen).unwrap();
    original.open().unwrap();
    assert_eq!(original.step().unwrap().progress.visited_identities, 1);
    let weak = Arc::downgrade(&original.task);
    drop(original);
    let retained = weak.upgrade().unwrap();
    assert!(retained.slot.lock().unwrap().native.is_some());
    assert_eq!(
        ledger.lock().unwrap().entries[&(Family::ArchiveIdentities, frozen.manifest.epoch)].state,
        State::LostRecoveryRequired
    );
    assert!(retain(&f, &ledger, &frozen).is_err());
    let capture = ledger.collect().unwrap();
    let observation = capture.observe_archive_identities().unwrap();
    capture.revalidate_archive_identities(&observation).unwrap();
    assert!(!observation.activity.missing_coverage().is_empty());
}
#[test]
fn collection_closes_new_identity_admission_and_existing_step_invalidates_observation() {
    let f = Fixture::new();
    let frozen = freeze(&f, 2);
    let ledger = NativeActivity::new();
    let capture = ledger.collect().unwrap();
    let before = Arc::strong_count(&f.service);
    assert!(retain(&f, &ledger, &frozen).is_err());
    assert_eq!(Arc::strong_count(&f.service), before);
    assert!(capture.observe().unwrap().entries().is_empty());
    capture.reopen().unwrap();
    let mut original = retain(&f, &ledger, &frozen).unwrap();
    original.open().unwrap();
    let capture = ledger.collect().unwrap();
    let before = capture.observe_archive_identities().unwrap();
    original.step().unwrap();
    assert!(capture.revalidate_archive_identities(&before).is_err());
    let current = capture.observe_archive_identities().unwrap();
    assert_eq!(current.activity.entries()[0].state, State::Held);
}
#[test]
fn no_freeze_or_foreign_descriptor_cannot_open_or_remint_an_original() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let mut original = Original::retain(
        &ledger,
        Uuid::new_v4(),
        "a".repeat(64),
        &f.service,
        &f.session,
        &f.blobs,
        &f.lease,
    )
    .unwrap();
    assert!(original.open().is_err());
    assert!(original.open().is_err());
    assert!(original.task.slot.lock().unwrap().native.is_none());
    assert!(original.task.slot.lock().unwrap().opened);
    assert!(Original::retain(
        &ledger,
        Uuid::new_v4(),
        "b".repeat(64),
        &f.service,
        &f.session,
        &f.blobs,
        &f.lease
    )
    .is_err());
}
#[test]
fn core_replacement_refuses_actual_step_and_preserves_pending_source_owner() {
    let f = Fixture::new();
    let frozen = freeze(&f, 2);
    let ledger = NativeActivity::new();
    let mut original = retain(&f, &ledger, &frozen).unwrap();
    original.open().unwrap();
    let _replacement = f.service.begin_execution_lifecycle().unwrap();
    assert!(original.step().is_err());
    assert!(original.task.slot.lock().unwrap().native.is_some());
    assert_eq!(
        ledger.lock().unwrap().entries[&(Family::ArchiveIdentities, frozen.manifest.epoch)].state,
        State::Held
    );
}
#[test]
fn complete_identities_keep_native_obligation_and_exact_opaque_resources() {
    let f = Fixture::new();
    let frozen = freeze(&f, 1);
    let ledger = NativeActivity::new();
    let mut original = retain(&f, &ledger, &frozen).unwrap();
    original.open().unwrap();
    assert_eq!(
        original.step().unwrap().phase,
        ArchiveIdentityRunPhase::CompleteIdentityCoverage
    );
    assert!(Arc::ptr_eq(original.task.resources.service(), &f.service));
    assert!(Arc::ptr_eq(original.task.resources.session(), &f.session));
    assert!(Arc::ptr_eq(original.task.resources.blobs(), &f.blobs));
    let collection = ledger.collect().unwrap();
    let observed = collection.observe_archive_identities().unwrap();
    assert_eq!(
        observed.tasks[0].1,
        Some(ArchiveIdentityRunPhase::CompleteIdentityCoverage)
    );
    assert_eq!(observed.activity.entries()[0].state, State::Held);
    assert!(!observed.activity.missing_coverage().is_empty());
}
#[test]
fn poisoned_or_removed_task_is_unknown_and_does_not_become_empty() {
    for poison in [false, true] {
        let f = Fixture::new();
        let frozen = freeze(&f, 1);
        let ledger = NativeActivity::new();
        let mut original = retain(&f, &ledger, &frozen).unwrap();
        original.open().unwrap();
        let collection = ledger.collect().unwrap();
        let old = collection.observe_archive_identities().unwrap();
        if poison {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _slot = original.task.slot.lock().unwrap();
                panic!("lost cached owner");
            }));
        } else {
            ledger
                .lock()
                .unwrap()
                .archive_identities
                .remove(&frozen.manifest.epoch);
        }
        assert!(collection.observe_archive_identities().is_err());
        assert!(collection.revalidate_archive_identities(&old).is_err());
        assert!(original.step().is_err());
    }
}
#[test]
fn weak_backlink_does_not_keep_ledger_alive_after_all_actual_owners_drop() {
    let f = Fixture::new();
    let frozen = freeze(&f, 1);
    let ledger = NativeActivity::new();
    let mut original = retain(&f, &ledger, &frozen).unwrap();
    original.open().unwrap();
    let task = Arc::downgrade(&original.task);
    let owner = Arc::downgrade(&ledger);
    drop(original);
    assert!(task.upgrade().is_some());
    drop(ledger);
    assert!(owner.upgrade().is_none());
    assert!(task.upgrade().is_none());
}
