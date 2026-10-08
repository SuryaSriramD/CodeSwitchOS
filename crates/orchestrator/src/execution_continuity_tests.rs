//! Real disposable encrypted Store bookkeeping only. No native writer, process,
//! project mutation, backup, installation or authority-producing fixture runs.
use super::*;
use codeswitch_storage::CommitBoundary;
const DB_KEY: [u8; 32] = [197; 32];

struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    core: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("continuity.db"), &DB_KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("original-native-core", 0)
            .unwrap()
            .session;
        Self {
            directory,
            store,
            core,
        }
    }
    fn observation(&self) -> (usize, SharedExecutionContinuityObservation) {
        let gate = self.store.dispatch_guard().unwrap();
        let captured = self.store.observe_execution_continuity(&gate).unwrap();
        self.store
            .validate_execution_continuity(&gate, &captured)
            .unwrap();
        assert_eq!(
            captured.classification(),
            ExecutionContinuityClassification::FreshComplete
        );
        (
            captured.transitions().len(),
            authenticate(&captured, &self.core).unwrap(),
        )
    }
}

#[test]
fn fresh_native_core_and_metadata_noop_join_actual_sealed_store_capture() {
    let f = Fixture::new();
    let (before, proof) = f.observation();
    assert_eq!(proof.state(), SharedExecutionContinuityState::Complete);
    f.store
        .commit(
            "continuity.fixture.metadata.v1",
            0,
            "original-metadata",
            &serde_json::json!({"status":"recorded"}),
            &[],
        )
        .unwrap();
    let (after, proof) = f.observation();
    assert_eq!(after, before + 1);
    assert_eq!(proof.execution_revision(), 1);
    let gate = f.store.dispatch_guard().unwrap();
    let captured = f.store.observe_execution_continuity(&gate).unwrap();
    let last = captured.transitions().last().unwrap();
    assert!(!last.changed());
    assert!(last.after_projection().is_none());
    assert_eq!(last.original().command_id(), "original-metadata");
}

#[test]
fn committed_lost_ack_duplicate_does_not_rewrite_chain_or_restore_a_stale_capture() {
    let f = Fixture::new();
    let captured = {
        let gate = f.store.dispatch_guard().unwrap();
        f.store.observe_execution_continuity(&gate).unwrap()
    };
    let original_count = captured.transitions().len();
    let value = serde_json::json!({"status":"recorded"});
    let lost = f.store.commit_with_observer(
        "continuity.fixture.metadata.v1",
        0,
        "lost-metadata-ack",
        &value,
        &[],
        |boundary| {
            if boundary == CommitBoundary::Committed {
                Err(codeswitch_storage::Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(lost.is_err());
    let (after, _) = f.observation();
    assert_eq!(after, original_count + 1);
    let duplicate = f
        .store
        .commit(
            "continuity.fixture.metadata.v1",
            0,
            "lost-metadata-ack",
            &value,
            &[],
        )
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(f.observation().0, after);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_execution_continuity(&gate, &captured)
        .is_err());
}

#[test]
fn reopen_keeps_history_but_later_core_cannot_reactivate_original_core_receipt() {
    let f = Fixture::new();
    let before = f.observation().0;
    assert!(
        ExecutionAuthority::new(&f.store)
            .begin_core("original-native-core", 0)
            .unwrap()
            .receipt
            .duplicate
    );
    assert_eq!(f.observation().0, before);
    let path = f.directory.path().join("continuity.db");
    let old_core = f.core.clone();
    drop(f.store);
    let reopened = Store::open(path, &DB_KEY).unwrap();
    let new_core = ExecutionAuthority::new(&reopened)
        .begin_core("second-native-core", 1)
        .unwrap()
        .session;
    assert!(ExecutionAuthority::new(&reopened)
        .begin_core("original-native-core", 0)
        .is_err());
    let gate = reopened.dispatch_guard().unwrap();
    let captured = reopened.observe_execution_continuity(&gate).unwrap();
    assert!(authenticate(&captured, &old_core).is_err());
    assert_eq!(
        authenticate(&captured, &new_core).unwrap().state(),
        SharedExecutionContinuityState::Complete
    );
}

#[test]
fn authenticated_generic_write_is_not_a_valid_native_core_restart() {
    let f = Fixture::new();
    let mut state = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    state.revision += 1;
    state.core_generation += 1;
    // Deliberately retain the previous Core instance: a real begin_core cannot.
    // Storage attests the write; the native interpretation must still refuse it.
    let event = serde_json::json!({"type":"coreStarted","coreGeneration":state.core_generation,"coreInstance":state.core_instance});
    let value = serde_json::to_value(StoredExecution {
        snapshot: state,
        digest: "a".repeat(64),
    })
    .unwrap();
    f.store
        .commit(
            KEY,
            1,
            "invalid-native-history",
            &value,
            &[NewEvent::new(EVENTS, "executionAuthorityChanged", event)],
        )
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let captured = f.store.observe_execution_continuity(&gate).unwrap();
    assert_eq!(
        captured.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    assert!(fresh_chain(&captured).is_err());
}
