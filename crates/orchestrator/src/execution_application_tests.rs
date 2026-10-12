//! Real encrypted Store transactions; no Apply, native helper or filesystem effects.
use super::*;
use crate::workspace_lifecycle::{
    LifecycleKind, LifecycleRequest, LifecycleTarget, WorkspaceLifecycleService,
};
use codeswitch_providers::ProviderKind;
use std::{
    path::Path,
    sync::{Arc, Barrier},
};
const DB_KEY: [u8; 32] = [163; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    session: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();
        let store = Store::open(dir.path().join("core.db"), &DB_KEY).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("original-core", 0)
            .unwrap()
            .session;
        Self {
            dir,
            store,
            session,
        }
    }
    fn reservation(&self, root: &str) -> Reservation {
        reservation(&self.dir.path().join(root))
    }
    fn save(&self, root: &str) -> (Uuid, Journal, Companion) {
        let r = self.reservation(root);
        let id = r.id;
        let journal = step(id, 1);
        let companion = reserve(&self.store, &self.session, r, &journal).unwrap();
        commit(&self.store, &companion, &journal).unwrap();
        (id, journal, companion)
    }
    fn state(&self) -> ExecutionSnapshot {
        ExecutionAuthority::new(&self.store).snapshot().unwrap()
    }
    fn lifecycle(&self) -> LifecycleRequest {
        LifecycleRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: WorkspaceLifecycleService::new(&self.store)
                .snapshot()
                .unwrap()
                .revision,
            target: LifecycleTarget::Volume {
                volume_id: Uuid::new_v4(),
            },
            kind: LifecycleKind::Prepare,
            operation_digest: "a".repeat(64),
        }
    }
}
fn reservation(path: &Path) -> Reservation {
    Reservation {
        id: Uuid::new_v4(),
        dispatch_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        candidate_id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        manifest_digest: "a".repeat(64),
        immutable_digest: "b".repeat(64),
        scope: PhysicalScope::observe(path).unwrap(),
    }
}
fn step(id: Uuid, revision: u64) -> Journal {
    Journal::step(
        id,
        revision,
        serde_json::json!({"run":id,"revision":revision,"kind":"resourceFixture"}),
    )
    .unwrap()
}
fn commit(
    store: &Store,
    companion: &Companion,
    journal: &Journal,
) -> Result<codeswitch_storage::CommitResult> {
    let gate = store.dispatch_guard().unwrap();
    companion.commit(store, &gate, journal)
}
fn execute(
    store: &Store,
    session: &CoreSession,
    operation: ExecutionOperation,
) -> Result<ExecutionReceipt> {
    let authority = ExecutionAuthority::new(store);
    authority.execute(
        session,
        &ExecutionCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: authority.snapshot()?.revision,
            operation,
        },
    )
}
fn worker(store: &Store, session: &CoreSession, id: Uuid, path: &Path) -> Result<ExecutionReceipt> {
    execute(
        store,
        session,
        ExecutionOperation::ReserveWriter {
            run_id: id,
            root: path.into(),
            bindings: RunBindings {
                assignment_id: Uuid::new_v4(),
                assignment_generation: 1,
                connection: ConnectionBinding {
                    id: Uuid::new_v4(),
                    generation: 1,
                    provider: ProviderKind::Codex,
                    account_fingerprint: "a".repeat(64),
                    runtime_version: "resource-fixture".into(),
                    configuration_digest: "b".repeat(64),
                },
                supervisor: None,
                policy_revision: 1,
                runner_instance: Uuid::new_v4(),
            },
        },
    )
}
fn check_reservation(f: &Fixture, id: Uuid, path: &Path) -> Result<()> {
    let gate = f.store.dispatch_guard().unwrap();
    let (run, update, _event) = checks::reserve(
        &f.store,
        &f.session,
        id,
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        "c".repeat(64),
        PhysicalScope::observe(path)?,
    )?;
    // Exact existing check reservation companion shape, without a runner/check-result producer.
    let events = [
        NewEvent::new(
            EVENTS,
            "checkResourceFixture",
            serde_json::json!({"run":id}),
        ),
        NewEvent::new("fixture:check", "reservation", value(&run)?),
        checks::reservation_event(&run)?,
    ];
    f.store
        .commit_with_updates_with_dispatch(
            &gate,
            &format!("integration.check.batch.v1.{id}"),
            0,
            &format!("integration-check:{id}:001"),
            &serde_json::json!({"resourceFixture":true}),
            &events,
            &[update],
            &[crate::workspace_lifecycle::writer_guard(
                &f.store,
                &run.lease.scope,
            )?],
        )
        .map_err(persistence)?;
    Ok(())
}
fn rewrite_execution(f: &Fixture, mut state: ExecutionSnapshot) {
    let revision = f.store.load_projection(KEY).unwrap().unwrap().revision;
    state.revision = revision + 1;
    f.store
        .commit(
            KEY,
            revision,
            &Uuid::new_v4().to_string(),
            &value(&StoredExecution {
                snapshot: state,
                digest: "d".repeat(64),
            })
            .unwrap(),
            &[],
        )
        .unwrap();
}

#[test]
fn reservation_is_atomic_authenticated_and_reopens_without_an_owner() {
    let f = Fixture::new();
    let (id, journal, companion) = f.save("a");
    let state = f.state();
    let run = &state.application_runs[&id];
    assert_eq!(run.lease.state, LeaseState::Held);
    assert_eq!(run.claim_count, 0);
    assert_eq!(state.unreleased_writer_leases().count(), 1);
    let proof = f
        .store
        .load_command_evidence(&journal.source.key, &journal.source.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(proof.events.len(), 4);
    assert!(proof.events.iter().any(|e| e.project_id == RESERVATIONS));
    let reopened = Store::open(f.dir.path().join("core.db"), &DB_KEY).unwrap();
    assert_eq!(
        ExecutionAuthority::new(&reopened).snapshot().unwrap(),
        state
    );
    assert!(
        companion
            .acknowledged(&reopened, &journal)
            .unwrap()
            .unwrap()
            .duplicate
    );
}
#[test]
fn companion_conflict_rolls_back_primary_events_and_writer_together() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[ProjectionUpdate {
                key: "fixture.extra".into(),
                expected_revision: 1,
                value: serde_json::json!({"next":true}),
            }],
            &[],
            &[],
        )
        .unwrap();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
    assert!(f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .is_none());
    assert!(f.store.replay(RESERVATIONS, 0, 65).unwrap().is_empty());
    assert!(f.state().application_runs.is_empty());
}
#[test]
fn discarded_commit_reply_retries_exact_companion_without_new_generation() {
    let f = Fixture::new();
    let (id, j, c) = f.save("a");
    let before = f.state();
    let ack = commit(&f.store, &c, &j).unwrap();
    assert!(ack.duplicate);
    assert_eq!(f.state(), before);
    assert_eq!(f.store.replay(RESERVATIONS, 0, 65).unwrap().len(), 1);
    let changed = Journal::step(id, 1, serde_json::json!({"different":true})).unwrap();
    assert!(c.acknowledged(&f.store, &changed).is_err());
}
#[test]
fn changed_companion_payload_cannot_acknowledge_original_command() {
    let f = Fixture::new();
    let (_, j, c) = f.save("a");
    let changed = c
        .with_journal_data(
            &[ProjectionUpdate {
                key: "fixture.extra".into(),
                expected_revision: 0,
                value: serde_json::json!({"changed":true}),
            }],
            &[],
            &[],
        )
        .unwrap();
    assert!(changed.acknowledged(&f.store, &j).is_err());
}
#[test]
fn application_then_worker_rejects_overlap_and_allows_disjoint_sibling() {
    let f = Fixture::new();
    f.save("a");
    assert!(worker(
        &f.store,
        &f.session,
        Uuid::new_v4(),
        &f.dir.path().join("a")
    )
    .is_err());
    worker(
        &f.store,
        &f.session,
        Uuid::new_v4(),
        &f.dir.path().join("b"),
    )
    .unwrap();
    assert_eq!(f.state().unreleased_writer_leases().count(), 2);
}
#[test]
fn worker_then_application_rejects_overlap_and_allows_disjoint_sibling() {
    let f = Fixture::new();
    worker(
        &f.store,
        &f.session,
        Uuid::new_v4(),
        &f.dir.path().join("a"),
    )
    .unwrap();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    assert!(reserve(&f.store, &f.session, r, &j).is_err());
    f.save("b");
    assert_eq!(f.state().unreleased_writer_leases().count(), 2);
}
#[test]
fn application_and_check_reservations_share_scope_exclusion_in_both_orders() {
    let f = Fixture::new();
    f.save("a");
    assert!(check_reservation(&f, Uuid::new_v4(), &f.dir.path().join("a")).is_err());
    check_reservation(&f, Uuid::new_v4(), &f.dir.path().join("b")).unwrap();
    let g = Fixture::new();
    check_reservation(&g, Uuid::new_v4(), &g.dir.path().join("a")).unwrap();
    let r = g.reservation("a");
    let j = step(r.id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
    g.save("b");
    assert_eq!(g.state().unreleased_writer_leases().count(), 2);
}
#[test]
fn application_and_lifecycle_exclude_each_other_in_both_orders() {
    let f = Fixture::new();
    f.save("a");
    assert!(WorkspaceLifecycleService::new(&f.store)
        .begin(&f.session, &f.lifecycle())
        .is_err());
    let g = Fixture::new();
    let service = WorkspaceLifecycleService::new(&g.store);
    let request = g.lifecycle();
    let permit = service.begin(&g.session, &request).unwrap();
    let r = g.reservation("a");
    let j = step(r.id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
    drop(permit);
    let r = g.reservation("a");
    let j = step(r.id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
}
#[test]
fn lifecycle_started_after_staging_prevents_atomic_reservation_commit() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j).unwrap();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.lifecycle();
    let permit = service.begin(&f.session, &request).unwrap();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
    drop(permit);
}
#[test]
fn two_encrypted_connections_cannot_commit_overlapping_staged_reservations() {
    let f = Fixture::new();
    let barrier = Arc::new(Barrier::new(2));
    let outcomes = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..2 {
            let barrier = barrier.clone();
            let path = f.dir.path().join("core.db");
            let root = f.dir.path().join("a");
            let session = &f.session;
            handles.push(scope.spawn(move || {
                let store = Store::open(path, &DB_KEY).unwrap();
                let r = reservation(&root);
                let j = step(r.id, 1);
                let c = reserve(&store, session, r, &j).unwrap();
                barrier.wait();
                commit(&store, &c, &j).is_ok()
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(outcomes.iter().filter(|v| **v).count(), 1);
    assert_eq!(f.state().application_runs.len(), 1);
    assert_eq!(f.store.replay(RESERVATIONS, 0, 65).unwrap().len(), 1);
}
#[test]
fn run_identity_collisions_with_worker_and_check_are_bidirectional() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    assert!(worker(&f.store, &f.session, id, &f.dir.path().join("b")).is_err());
    assert!(check_reservation(&f, id, &f.dir.path().join("b")).is_err());
    let g = Fixture::new();
    let worker_id = Uuid::new_v4();
    worker(&g.store, &g.session, worker_id, &g.dir.path().join("a")).unwrap();
    let mut r = g.reservation("b");
    r.id = worker_id;
    let j = step(r.id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
    let h = Fixture::new();
    let check_id = Uuid::new_v4();
    check_reservation(&h, check_id, &h.dir.path().join("a")).unwrap();
    let mut r = h.reservation("b");
    r.id = check_id;
    let j = step(r.id, 1);
    assert!(reserve(&h.store, &h.session, r, &j).is_err());
}
fn dispatched_worker(f: &Fixture, dispatch_id: Uuid) -> Result<()> {
    let id = Uuid::new_v4();
    let receipt = worker(&f.store, &f.session, id, &f.dir.path().join("b"))?;
    let generation = receipt.snapshot.runs[&id].lease.generation;
    let action_id = Uuid::new_v4();
    execute(
        &f.store,
        &f.session,
        ExecutionOperation::PrepareAction {
            run_id: id,
            writer_generation: generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        },
    )?;
    execute(
        &f.store,
        &f.session,
        ExecutionOperation::MarkDispatched {
            run_id: id,
            writer_generation: generation,
            action_id,
            dispatch_id,
        },
    )?;
    Ok(())
}
#[test]
fn run_dispatch_identity_collides_with_actual_worker_dispatch_in_both_orders() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let dispatch = f.state().application_runs[&id].dispatch_id;
    assert!(dispatched_worker(&f, dispatch).is_err());
    let g = Fixture::new();
    let dispatch = Uuid::new_v4();
    dispatched_worker(&g, dispatch).unwrap();
    let mut r = g.reservation("a");
    r.dispatch_id = dispatch;
    let j = step(r.id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
}
#[test]
fn application_dispatch_blocks_existing_check_claim_identity() {
    let f = Fixture::new();
    let check = Uuid::new_v4();
    let mut r = f.reservation("a");
    r.dispatch_id = checks::ids(check, 0).1;
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j).unwrap();
    commit(&f.store, &c, &j).unwrap();
    check_reservation(&f, check, &f.dir.path().join("b")).unwrap();
    assert!(checks::advance(&f.store, &f.session, check, 0, 0, true).is_err());
}
#[test]
fn exact_claim_observation_sequence_never_releases_even_when_counts_match() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let claim_hash = "c".repeat(64);
    let observed = "d".repeat(64);
    let j2 = step(id, 2);
    let c = claim(&f.store, &f.session, id, 0, &claim_hash, &j2).unwrap();
    commit(&f.store, &c, &j2).unwrap();
    assert!(claim(&f.store, &f.session, id, 1, &claim_hash, &step(id, 3)).is_err());
    assert!(observe(
        &f.store,
        &f.session,
        id,
        0,
        &"e".repeat(64),
        &observed,
        false,
        &step(id, 3)
    )
    .is_err());
    let j3 = step(id, 3);
    let c = observe(
        &f.store,
        &f.session,
        id,
        0,
        &claim_hash,
        &observed,
        false,
        &j3,
    )
    .unwrap();
    commit(&f.store, &c, &j3).unwrap();
    let run = f.state().application_runs[&id].clone();
    assert_eq!((run.claim_count, run.observation_count), (1, 1));
    assert_eq!(run.lease.state, LeaseState::Held);
    let j4 = step(id, 4);
    let c = claim(&f.store, &f.session, id, 1, &claim_hash, &j4).unwrap();
    commit(&f.store, &c, &j4).unwrap();
    assert_eq!(f.state().application_runs[&id].claim_count, 2);
}
#[test]
fn uncertain_observation_blocks_new_claim_and_retains_writer() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let hash = "c".repeat(64);
    let j = step(id, 2);
    let c = claim(&f.store, &f.session, id, 0, &hash, &j).unwrap();
    commit(&f.store, &c, &j).unwrap();
    let j = step(id, 3);
    let c = observe(
        &f.store,
        &f.session,
        id,
        0,
        &hash,
        &"d".repeat(64),
        true,
        &j,
    )
    .unwrap();
    commit(&f.store, &c, &j).unwrap();
    assert!(f.state().application_runs[&id].unknown);
    assert_eq!(
        f.state().application_runs[&id].lease.state,
        LeaseState::ReconciliationRequired
    );
    assert!(claim(&f.store, &f.session, id, 1, &hash, &step(id, 4)).is_err());
    assert!(worker(
        &f.store,
        &f.session,
        Uuid::new_v4(),
        &f.dir.path().join("a")
    )
    .is_err());
}
#[test]
fn stop_fences_pending_claim_but_original_observation_and_ack_remain_historical() {
    let f = Fixture::new();
    let (id, j1, c1) = f.save("a");
    let hash = "c".repeat(64);
    let j2 = step(id, 2);
    let c2 = claim(&f.store, &f.session, id, 0, &hash, &j2).unwrap();
    commit(&f.store, &c2, &j2).unwrap();
    let stop = Journal::stop(Uuid::new_v4(), 1, serde_json::json!({"stop":true})).unwrap();
    let fence = fence_all(&f.store, &f.session, &stop).unwrap().unwrap();
    commit(&f.store, &fence, &stop).unwrap();
    assert!(f.state().application_runs[&id].stop_requested);
    assert!(fence_all(
        &f.store,
        &f.session,
        &Journal::stop(Uuid::new_v4(), 2, serde_json::json!({"stop":true})).unwrap()
    )
    .unwrap()
    .is_none());
    let j3 = step(id, 3);
    let c3 = observe(
        &f.store,
        &f.session,
        id,
        0,
        &hash,
        &"d".repeat(64),
        false,
        &j3,
    )
    .unwrap();
    commit(&f.store, &c3, &j3).unwrap();
    assert!(f.state().application_runs[&id].unknown);
    assert!(claim(&f.store, &f.session, id, 1, &hash, &step(id, 4)).is_err());
    assert!(commit(&f.store, &c1, &j1).unwrap().duplicate);
    assert!(commit(&f.store, &c2, &j2).unwrap().duplicate);
    assert!(commit(&f.store, &c3, &j3).unwrap().duplicate);
}
#[test]
fn restart_preserves_unknown_writer_and_exact_old_ack_without_fresh_claim_authority() {
    let f = Fixture::new();
    let (id, j, c) = f.save("a");
    let started = ExecutionAuthority::new(&f.store)
        .begin_core("new-core", f.state().revision)
        .unwrap();
    let run = &started.receipt.snapshot.application_runs[&id];
    assert!(run.stop_requested);
    assert!(run.unknown);
    assert_eq!(run.lease.state, LeaseState::ReconciliationRequired);
    assert!(claim(&f.store, &f.session, id, 0, &"c".repeat(64), &step(id, 2)).is_err());
    assert!(claim(
        &f.store,
        &started.session,
        id,
        0,
        &"c".repeat(64),
        &step(id, 2)
    )
    .is_err());
    assert!(commit(&f.store, &c, &j).unwrap().duplicate);
    assert!(worker(
        &f.store,
        &started.session,
        Uuid::new_v4(),
        &f.dir.path().join("a")
    )
    .is_err());
}
#[test]
fn rollback_of_progress_or_stop_fails_with_later_immutable_receipts_retained() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let original = f.state();
    let j2 = step(id, 2);
    let c = claim(&f.store, &f.session, id, 0, &"c".repeat(64), &j2).unwrap();
    commit(&f.store, &c, &j2).unwrap();
    assert!(authenticate_reservations(&f.store, &original).is_err());
    let before_stop = f.state();
    let stop = Journal::stop(Uuid::new_v4(), 1, serde_json::json!({"stop":true})).unwrap();
    let c = fence_all(&f.store, &f.session, &stop).unwrap().unwrap();
    commit(&f.store, &c, &stop).unwrap();
    assert!(authenticate_reservations(&f.store, &before_stop).is_err());
    assert!(f
        .store
        .load_command_evidence(&j2.source.key, &j2.source.command_id)
        .unwrap()
        .is_some());
    assert!(f
        .store
        .load_command_evidence(&stop.source.key, &stop.source.command_id)
        .unwrap()
        .is_some());
}
#[test]
fn missing_or_tampered_shared_reservation_fails_closed_and_exact_contents_restore() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let saved = f.state();
    let mut changed = saved.clone();
    changed.application_runs.clear();
    rewrite_execution(&f, changed);
    assert!(ExecutionAuthority::new(&f.store).snapshot().is_err());
    rewrite_execution(&f, saved.clone());
    assert_eq!(f.state().application_runs[&id], saved.application_runs[&id]);
    let mut changed = f.state();
    changed
        .application_runs
        .get_mut(&id)
        .unwrap()
        .manifest_digest = "e".repeat(64);
    rewrite_execution(&f, changed);
    assert!(ExecutionAuthority::new(&f.store).snapshot().is_err());
    rewrite_execution(&f, saved);
    assert!(ExecutionAuthority::new(&f.store).snapshot().is_ok());
}
#[test]
fn replaced_journal_projection_is_not_an_authenticated_current_head() {
    let f = Fixture::new();
    let (_, j, c) = f.save("a");
    f.store
        .commit(
            &j.source.key,
            1,
            "replace-journal",
            &serde_json::json!({"different":true}),
            &[],
        )
        .unwrap();
    assert!(ExecutionAuthority::new(&f.store).snapshot().is_err());
    // Historical original ACK is readable even though this live head is corrupt.
    assert!(c.acknowledged(&f.store, &j).unwrap().is_some());
}
#[test]
fn fabricated_index_event_without_original_receipt_is_rejected() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let run = f.state().application_runs[&id].clone();
    f.store
        .commit(
            "fixture.bad-index",
            0,
            "extra-index",
            &serde_json::json!({"test":true}),
            &[NewEvent::new(
                RESERVATIONS,
                "applicationWriterReserved",
                value(&run).unwrap(),
            )],
        )
        .unwrap();
    assert!(ExecutionAuthority::new(&f.store).snapshot().is_err());
}
#[test]
fn saved_reservation_cannot_be_transplanted_into_another_encrypted_store() {
    let f = Fixture::new();
    f.save("a");
    let state = f.state();
    let g = Fixture::new();
    rewrite_execution(&g, state);
    assert!(ExecutionAuthority::new(&g.store).snapshot().is_err());
}
#[test]
fn root_replacement_between_staging_and_commit_is_rejected_before_primary_write() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j).unwrap();
    std::fs::rename(f.dir.path().join("a"), f.dir.path().join("old-a")).unwrap();
    std::fs::create_dir(f.dir.path().join("a")).unwrap();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
}
#[test]
fn empty_application_map_preserves_legacy_serialized_snapshot_shape() {
    let f = Fixture::new();
    let v = value(&f.state()).unwrap();
    assert!(v.get("applicationRuns").is_none());
    let decoded: ExecutionSnapshot = serde_json::from_value(v.clone()).unwrap();
    assert!(decoded.application_runs.is_empty());
    assert_eq!(value(&decoded).unwrap(), v);
}
#[test]
fn compact_maximum_sequence_is_metadata_only_and_bounds_are_explicit() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let mut run = f.state().application_runs[&id].clone();
    run.claim_count = MAX_STEPS;
    run.observation_count = MAX_STEPS;
    run.last_observation = Some("e".repeat(64));
    run.source = step(id, 2 * MAX_STEPS + 1).source;
    assert!(serde_json::to_vec(&run).unwrap().len() < 16 * 1024);
    assert!(Journal::step(id, 2 * MAX_STEPS + 2, serde_json::json!({})).is_err());
    assert!(Journal::step(id, 1, serde_json::json!({"oversize":"x".repeat(MAX_HEAD)})).is_err());
    assert!(claim(
        &f.store,
        &f.session,
        id,
        MAX_STEPS,
        &"a".repeat(64),
        &step(id, 2)
    )
    .is_err());
    // No thirteen-million-step execution or history is manufactured by this shape test.
}
#[test]
fn at_retained_capacity_stop_still_fences_every_run_without_eviction() {
    let f = Fixture::new();
    for index in 0..MAX_RUNS {
        let name = format!("root-{index}");
        std::fs::create_dir(f.dir.path().join(&name)).unwrap();
        f.save(&name);
    }
    let r = f.reservation("a");
    let j = step(r.id, 1);
    assert!(reserve(&f.store, &f.session, r, &j).is_err());
    let stop = Journal::stop(Uuid::new_v4(), 1, serde_json::json!({"stop":true})).unwrap();
    let c = fence_all(&f.store, &f.session, &stop).unwrap().unwrap();
    commit(&f.store, &c, &stop).unwrap();
    let state = f.state();
    assert_eq!(state.application_runs.len(), MAX_RUNS);
    assert!(state.application_runs.values().all(|r| r.stop_requested
        && r.unknown
        && r.lease.state == LeaseState::ReconciliationRequired));
    assert_eq!(state.unreleased_writer_leases().count(), MAX_RUNS);
    assert_eq!(f.store.replay(FENCES, 0, 65).unwrap().len(), MAX_RUNS);
}

#[test]
fn existing_check_dispatch_blocks_application_dispatch_identity() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    check_reservation(&f, id, &f.dir.path().join("b")).unwrap();
    let (_run, update, event) = checks::advance(&f.store, &f.session, id, 0, 0, true).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let before = f.state();
    // Schema 9 refuses an execution companion under an unrelated primary.
    // That refusal must preserve the original check reservation atomically.
    assert!(f
        .store
        .commit_with_updates_with_dispatch(
            &gate,
            "fixture.check-claim",
            0,
            "check-claim",
            &serde_json::json!({"claim":0}),
            std::slice::from_ref(&event),
            std::slice::from_ref(&update),
            &[],
        )
        .is_err());
    assert_eq!(f.state(), before);
    f.store
        .commit_with_updates_with_dispatch(
            &gate,
            &format!("integration.check.batch.v1.{id}"),
            1,
            &format!("integration-check:{id}:002"),
            &serde_json::json!({"claim":0}),
            &[event],
            &[update],
            &[],
        )
        .unwrap();
    drop(gate);
    assert_eq!(f.state().check_runs[&id].claim_count, 1);
    let mut r = f.reservation("a");
    r.dispatch_id = checks::ids(id, 0).1;
    let j = step(r.id, 1);
    assert!(reserve(&f.store, &f.session, r, &j).is_err());
}
fn supervisor(f: &Fixture, id: Uuid) -> Result<ExecutionReceipt> {
    execute(
        &f.store,
        &f.session,
        ExecutionOperation::RegisterSupervisor {
            run_id: id,
            bindings: SupervisorRunBindings {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                supervisor_id: Uuid::new_v4(),
                team_id: Uuid::new_v4(),
                supervisor_generation: 1,
                phase: SupervisorRunPhase::Planning {
                    objective_revision: 1,
                    draft_revision: 1,
                },
                connection: ConnectionBinding {
                    id: Uuid::new_v4(),
                    generation: 1,
                    provider: ProviderKind::Codex,
                    account_fingerprint: "a".repeat(64),
                    runtime_version: "fixture".into(),
                    configuration_digest: "b".repeat(64),
                },
                policy_revision: 1,
                runner_instance: Uuid::new_v4(),
            },
        },
    )
}
#[test]
fn supervisor_and_application_run_identity_collisions_are_bidirectional() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    assert!(supervisor(&f, id).is_err());
    let g = Fixture::new();
    let id = Uuid::new_v4();
    supervisor(&g, id).unwrap();
    let mut r = g.reservation("a");
    r.id = id;
    let j = step(id, 1);
    assert!(reserve(&g.store, &g.session, r, &j).is_err());
}
#[test]
fn current_source_guard_blocks_fresh_commit_but_not_exact_historical_ack() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[],
            &[],
            &[ProjectionGuard {
                key: "fixture.source".into(),
                expected_revision: 0,
            }],
        )
        .unwrap();
    commit(&f.store, &c, &j).unwrap();
    f.store
        .commit(
            "fixture.source",
            0,
            "source-changed",
            &serde_json::json!({"revision":1}),
            &[],
        )
        .unwrap();
    assert!(commit(&f.store, &c, &j).unwrap().duplicate);
    let r = f.reservation("b");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[],
            &[],
            &[ProjectionGuard {
                key: "fixture.source".into(),
                expected_revision: 0,
            }],
        )
        .unwrap();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
}
#[test]
fn restart_after_staging_prevents_fresh_commit_without_reusing_old_core() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j).unwrap();
    ExecutionAuthority::new(&f.store)
        .begin_core("replacement-before-commit", f.state().revision)
        .unwrap();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
}
#[test]
fn copied_index_without_its_original_immutable_command_is_rejected() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let state = f.state();
    let original = state.application_runs[&id].clone();
    let g = Fixture::new();
    rewrite_execution(&g, state);
    g.store
        .commit(
            "fixture.copied-index",
            0,
            "copied-index",
            &serde_json::json!({"copied":true}),
            &[NewEvent::new(
                RESERVATIONS,
                "applicationWriterReserved",
                value(&original).unwrap(),
            )],
        )
        .unwrap();
    assert!(g
        .store
        .load_command_evidence(&original.source.key, &original.source.command_id)
        .unwrap()
        .is_none());
    assert!(ExecutionAuthority::new(&g.store).snapshot().is_err());
}
#[test]
fn tampered_claim_evidence_or_released_lease_cannot_clear_original_reservation() {
    let f = Fixture::new();
    let (id, _, _) = f.save("a");
    let j = step(id, 2);
    let c = claim(&f.store, &f.session, id, 0, &"c".repeat(64), &j).unwrap();
    commit(&f.store, &c, &j).unwrap();
    let saved = f.state();
    for changed in 0..3 {
        let mut state = saved.clone();
        let run = state.application_runs.get_mut(&id).unwrap();
        match changed {
            0 => run.pending_claim = Some("d".repeat(64)),
            1 => run.lease.state = LeaseState::Released,
            _ => run.lease.admitted_core_generation += 1,
        }
        assert!(authenticate_reservations(&f.store, &state).is_err());
    }
    assert!(authenticate_reservations(&f.store, &saved).is_ok());
}

// The following fixtures exercise bookkeeping only. Their explicit project
// attribution is not an authenticated Apply source, owner, or deletion approval.
fn application_inventory(
    store: &Store,
    project: Uuid,
) -> codeswitch_storage::ProjectDeletionInventory {
    store
        .project_deletion_inventory(&project.to_string())
        .unwrap()
}
fn assert_application_inventory_row(
    inventory: &codeswitch_storage::ProjectDeletionInventory,
    kind: codeswitch_storage::InventoryRecordKind,
    id: &str,
    project: Option<Uuid>,
) {
    use codeswitch_storage::{InventoryDisposition, InventoryOwnership};
    let row = inventory
        .records
        .iter()
        .find(|row| row.kind == kind && row.id == id)
        .unwrap();
    let (disposition, ownership) = match project {
        Some(project) => (
            if project.to_string() == inventory.project_id {
                InventoryDisposition::ProjectExclusive
            } else {
                InventoryDisposition::OtherProject
            },
            InventoryOwnership::project(project.to_string()),
        ),
        None => (
            InventoryDisposition::Application,
            InventoryOwnership {
                application: true,
                projects: vec![],
            },
        ),
    };
    assert_eq!(row.disposition, disposition);
    assert_eq!(row.ownership.as_ref(), Some(&ownership));
}
fn assert_inventory_commit_partition(
    inventory: &codeswitch_storage::ProjectDeletionInventory,
    original_commands: &[&str],
    continuity_commands: usize,
) {
    use codeswitch_storage::InventoryRecordKind::Command;
    let generated: Vec<_> = inventory
        .records
        .iter()
        .filter(|row| row.kind == Command && row.id.starts_with("execution-continuity:"))
        .collect();
    // Schema 9 contributes one protected anchor plus the Q, private snapshot
    // and private footprint for each execution-changing original. Those rows
    // must remain application-owned; they do not backfill original attribution.
    assert_eq!(generated.len(), continuity_commands);
    for row in &generated {
        assert_application_inventory_row(inventory, Command, &row.id, None);
    }
    let mapped_originals: std::collections::BTreeSet<_> = inventory
        .records
        .iter()
        .filter(|row| {
            row.kind == Command
                && row.ownership.is_some()
                && !row.id.starts_with("execution-continuity:")
        })
        .map(|row| row.id.as_str())
        .collect();
    assert_eq!(
        mapped_originals,
        original_commands
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
    );
    assert_eq!(
        inventory.inventory_commit_records,
        original_commands.len() + generated.len()
    );
}
fn inventoried_application_companion(c: Companion, project: Option<Uuid>) -> Companion {
    let attribution =
        project.map(|p| codeswitch_storage::InventoryAttribution::project(p.to_string()));
    let inventory = c.inventory_for_journal(attribution.as_ref());
    c.with_inventory(inventory).unwrap()
}
fn copy_unfinalized_application_companion(c: &Companion) -> Companion {
    assert!(c.inventory.is_none());
    Companion {
        source: c.source.clone(),
        updates: c.updates.clone(),
        events: c.events.clone(),
        guards: c.guards.clone(),
        fresh_scope: c.fresh_scope.clone(),
        inventory: None,
        journal_events: c.journal_events.clone(),
    }
}

#[test]
fn inventoried_journal_rows_are_project_owned_and_shared_writer_rows_are_application_owned() {
    use codeswitch_storage::InventoryRecordKind::{Command, Event, Projection};
    let f = Fixture::new();
    let r = f.reservation("a");
    let project = r.project_id;
    let id = r.id;
    let j = step(id, 1);
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[ProjectionUpdate {
                key: "fixture.application.detail".into(),
                expected_revision: 0,
                value: serde_json::json!({"project":project,"run":id}),
            }],
            &[NewEvent::new(
                "fixture:application-journal",
                "journalSourceFixture",
                serde_json::json!({"project":project,"run":id}),
            )],
            &[],
        )
        .unwrap();
    let c = inventoried_application_companion(c, Some(project));
    commit(&f.store, &c, &j).unwrap();
    let proof = f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .unwrap();
    let inventory = application_inventory(&f.store, project);
    assert_application_inventory_row(&inventory, Projection, &j.source.key, Some(project));
    assert_application_inventory_row(
        &inventory,
        Projection,
        "fixture.application.detail",
        Some(project),
    );
    assert_application_inventory_row(&inventory, Command, &j.source.command_id, Some(project));
    assert_application_inventory_row(&inventory, Projection, KEY, None);
    assert_eq!(proof.events.len(), 5);
    let journal_events = proof
        .events
        .iter()
        .filter(|e| e.kind == "journalSourceFixture")
        .count();
    assert_eq!(journal_events, 1);
    for event in &proof.events {
        assert_application_inventory_row(
            &inventory,
            Event,
            &event.sequence.to_string(),
            (event.kind == "journalSourceFixture").then_some(project),
        );
    }
    assert!(inventory.resources.is_empty());
    assert!(!inventory.confirmation_available);
    assert!(!inventory.live_work_settled);
    assert_eq!(f.state().unreleased_writer_leases().count(), 1);

    // A different project updates the same global authority without taking
    // ownership of it or relabelling the first journal's immutable records.
    let second = f.reservation("b");
    let other_project = second.project_id;
    let j2 = step(second.id, 1);
    let c2 = inventoried_application_companion(
        reserve(&f.store, &f.session, second, &j2).unwrap(),
        Some(other_project),
    );
    commit(&f.store, &c2, &j2).unwrap();
    let inventory = application_inventory(&f.store, project);
    assert_application_inventory_row(&inventory, Projection, KEY, None);
    assert_application_inventory_row(&inventory, Projection, &j.source.key, Some(project));
    assert_application_inventory_row(&inventory, Command, &j.source.command_id, Some(project));
    assert_application_inventory_row(&inventory, Projection, &j2.source.key, Some(other_project));
    assert_application_inventory_row(
        &inventory,
        Command,
        &j2.source.command_id,
        Some(other_project),
    );
    assert_inventory_commit_partition(
        &inventory,
        &["original-core", &j.source.command_id, &j2.source.command_id],
        10,
    );
    assert!(inventory.resources.is_empty());
    assert_eq!(f.state().unreleased_writer_leases().count(), 2);
}

#[test]
fn inventoried_companion_conflict_rolls_back_journal_writer_events_and_inventory() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let project = r.project_id;
    let j = step(r.id, 1);
    let before_inventory = application_inventory(&f.store, project);
    let before_execution = f.state();
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[ProjectionUpdate {
                key: "fixture.application.conflicting-detail".into(),
                expected_revision: 1,
                value: serde_json::json!({"mustNotPersist":true}),
            }],
            &[NewEvent::new(
                "fixture:application-conflict",
                "mustNotPersist",
                serde_json::json!({"run":j.source.key}),
            )],
            &[],
        )
        .unwrap();
    let c = inventoried_application_companion(c, Some(project));
    assert!(commit(&f.store, &c, &j).is_err());
    assert_eq!(application_inventory(&f.store, project), before_inventory);
    assert_eq!(f.state(), before_execution);
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
    assert!(f
        .store
        .load_projection("fixture.application.conflicting-detail")
        .unwrap()
        .is_none());
    assert!(f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .is_none());
    assert!(f.store.replay(RESERVATIONS, 0, 65).unwrap().is_empty());
    assert!(f
        .store
        .replay("fixture:application-conflict", 0, 2)
        .unwrap()
        .is_empty());
}

#[test]
fn inventoried_companion_lost_ack_reopens_with_exact_receipt_and_no_new_mapping() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let project = r.project_id;
    let j = step(r.id, 1);
    let c = inventoried_application_companion(
        reserve(&f.store, &f.session, r, &j).unwrap(),
        Some(project),
    );
    // Discard the commit reply, then close the original encrypted connection.
    commit(&f.store, &c, &j).unwrap();
    let proof = f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .unwrap();
    let before_inventory = application_inventory(&f.store, project);
    let before_execution = f.state();
    drop(f.store);
    let reopened = Store::open(f.dir.path().join("core.db"), &DB_KEY).unwrap();
    let mut expected = proof.result.clone();
    expected.duplicate = true;
    assert_eq!(c.acknowledged(&reopened, &j).unwrap().unwrap(), expected);
    assert_eq!(commit(&reopened, &c, &j).unwrap(), expected);
    assert_eq!(
        reopened
            .load_command_evidence(&j.source.key, &j.source.command_id)
            .unwrap()
            .unwrap(),
        proof
    );
    assert_eq!(application_inventory(&reopened, project), before_inventory);
    assert_eq!(
        ExecutionAuthority::new(&reopened).snapshot().unwrap(),
        before_execution
    );
}

#[test]
fn changed_inventory_cannot_acknowledge_the_original_sealed_companion() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let project = r.project_id;
    let j = step(r.id, 1);
    let staged = reserve(&f.store, &f.session, r, &j).unwrap();
    // Both requests share the exact original journal/update/event/guard bytes.
    // Only the explicitly finalized ownership differs.
    let changed = inventoried_application_companion(
        copy_unfinalized_application_companion(&staged),
        Some(Uuid::new_v4()),
    );
    let original = inventoried_application_companion(staged, Some(project));
    assert_eq!(original.source, changed.source);
    assert_eq!(original.updates, changed.updates);
    assert_eq!(original.guards, changed.guards);
    assert_eq!(
        original.events[..original.events.len() - 1],
        changed.events[..changed.events.len() - 1]
    );
    assert_ne!(original.events.last(), changed.events.last());
    commit(&f.store, &original, &j).unwrap();
    let before_inventory = application_inventory(&f.store, project);
    let before_execution = f.state();
    assert!(changed.acknowledged(&f.store, &j).is_err());
    assert!(commit(&f.store, &changed, &j).is_err());
    assert!(commit(&f.store, &original, &j).unwrap().duplicate);
    assert_eq!(application_inventory(&f.store, project), before_inventory);
    assert_eq!(f.state(), before_execution);
}

#[test]
fn legacy_companion_seal_and_ack_keep_original_tuple_bytes_without_inventory_backfill() {
    use codeswitch_storage::{
        InventoryDisposition,
        InventoryRecordKind::{Command, Event, Projection},
    };
    let f = Fixture::new();
    let original_core = f
        .store
        .load_command_evidence(KEY, "original-core")
        .unwrap()
        .unwrap();
    let original_owner = f
        .store
        .event_ownership(original_core.events[0].sequence)
        .unwrap()
        .unwrap();
    let r = f.reservation("a");
    let project = r.project_id;
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j)
        .unwrap()
        .with_journal_data(
            &[ProjectionUpdate {
                key: "fixture.application.legacy-detail".into(),
                expected_revision: 0,
                value: serde_json::json!({"legacy":true}),
            }],
            &[NewEvent::new(
                "fixture:application-legacy",
                "legacyDetail",
                serde_json::json!({"legacy":true}),
            )],
            &[],
        )
        .unwrap();
    assert!(c.inventory.is_none());
    assert_eq!(c.journal_events.len(), 1);
    let mut old_events = c.events[..c.events.len() - 1].to_vec();
    // Independent old protocol oracle: the original four-element JSON tuple,
    // with no schema tag, inventory, or new event-index bookkeeping field.
    let old_bytes = serde_json::to_vec(&(&c.source, &c.updates, &old_events, &c.guards)).unwrap();
    let old_digest = format!("{:x}", Sha256::digest(&old_bytes));
    old_events.push(NewEvent::new(
        EVENTS,
        "applicationWriterCompanionSealed",
        serde_json::json!({"digest":old_digest}),
    ));
    assert_eq!(
        serde_json::to_vec(&c.events).unwrap(),
        serde_json::to_vec(&old_events).unwrap()
    );
    // Persist through the original non-inventory Store API, as an old caller did.
    let original = {
        let gate = f.store.dispatch_guard().unwrap();
        f.store
            .commit_with_updates_with_dispatch(
                &gate,
                &j.source.key,
                0,
                &j.source.command_id,
                &j.projection,
                &old_events,
                &c.updates,
                &c.guards,
            )
            .unwrap()
    };
    let proof = f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .unwrap();
    let before_inventory = application_inventory(&f.store, project);
    assert_inventory_commit_partition(&before_inventory, &["original-core"], 7);
    let mut expected = original;
    expected.duplicate = true;
    assert_eq!(commit(&f.store, &c, &j).unwrap(), expected);
    assert_eq!(application_inventory(&f.store, project), before_inventory);
    let mut original_rows = vec![
        (Projection, j.source.key.clone()),
        (Projection, KEY.to_owned()),
        (Projection, "fixture.application.legacy-detail".to_owned()),
        (Command, j.source.command_id.clone()),
    ];
    original_rows.extend(proof.events.iter().map(|e| (Event, e.sequence.to_string())));
    for (kind, id) in original_rows {
        let row = before_inventory
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        // The legacy writer invalidates the current projection mapping in
        // the same transaction. It neither retains stale attribution nor
        // invents a new owner for this uninventoried companion.
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
        assert!(row.ownership.is_none());
    }
    // Invalidating the current head must preserve the exact startup original
    // and its authenticated historical ownership.
    assert_eq!(
        f.store
            .load_command_evidence(KEY, "original-core")
            .unwrap()
            .unwrap(),
        original_core
    );
    assert_eq!(
        f.store
            .event_ownership(original_core.events[0].sequence)
            .unwrap(),
        Some(original_owner)
    );
    // Upgrading the request's inventory does not retrofit or acknowledge the
    // immutable old command under a new seal.
    let upgraded = inventoried_application_companion(c, Some(project));
    assert!(upgraded.acknowledged(&f.store, &j).is_err());
    assert!(commit(&f.store, &upgraded, &j).is_err());
    assert_eq!(application_inventory(&f.store, project), before_inventory);
    assert_eq!(
        f.store
            .load_command_evidence(&j.source.key, &j.source.command_id)
            .unwrap()
            .unwrap(),
        proof
    );
}

#[test]
fn inventoried_fence_one_preserves_other_run_and_fence_all_keeps_first_fence_provenance() {
    use codeswitch_storage::InventoryRecordKind::{Command, Event, Projection};
    let f = Fixture::new();
    let (first, _, _) = f.save("a");
    let (second, _, _) = f.save("b");
    let before = f.state();
    let project = before.application_runs[&first].project_id;
    let inventory_before = application_inventory(&f.store, project);
    let stop = Journal::stop(Uuid::new_v4(), 1, serde_json::json!({"stop":first})).unwrap();
    assert!(fence_one(&f.store, &f.session, &stop, Uuid::new_v4()).is_err());
    assert_eq!(f.state(), before);
    assert_eq!(application_inventory(&f.store, project), inventory_before);
    let one = inventoried_application_companion(
        fence_one(&f.store, &f.session, &stop, first)
            .unwrap()
            .unwrap(),
        None,
    );
    commit(&f.store, &one, &stop).unwrap();
    let stopped = f.state();
    assert_eq!(
        stopped.application_runs[&second],
        before.application_runs[&second]
    );
    assert!(stopped.application_runs[&first].stop_requested);
    assert!(stopped.application_runs[&first].unknown);
    assert_eq!(
        stopped.application_runs[&first].lease.state,
        LeaseState::ReconciliationRequired
    );
    assert_eq!(
        stopped.application_runs[&first].source,
        before.application_runs[&first].source
    );
    assert_eq!(stopped.unreleased_writer_leases().count(), 2);
    let first_fences = f.store.replay(FENCES, 0, 65).unwrap();
    assert_eq!(first_fences.len(), 1);
    let first_fence: Fence = serde_json::from_value(first_fences[0].payload.clone()).unwrap();
    assert_eq!(first_fence.run_id, first);
    assert_eq!(first_fence.source, stop.source);
    let after_one_inventory = application_inventory(&f.store, project);
    let stop_all = Journal::stop(Uuid::new_v4(), 2, serde_json::json!({"stopAll":true})).unwrap();
    assert!(fence_one(&f.store, &f.session, &stop_all, first)
        .unwrap()
        .is_none());
    assert_eq!(
        application_inventory(&f.store, project),
        after_one_inventory
    );
    let all = inventoried_application_companion(
        fence_all(&f.store, &f.session, &stop_all).unwrap().unwrap(),
        None,
    );
    commit(&f.store, &all, &stop_all).unwrap();
    let final_state = f.state();
    assert_eq!(
        final_state.application_runs[&first],
        stopped.application_runs[&first]
    );
    assert!(final_state.application_runs[&second].stop_requested);
    assert_eq!(
        final_state.application_runs[&second].lease.state,
        LeaseState::ReconciliationRequired
    );
    assert_eq!(final_state.unreleased_writer_leases().count(), 2);
    let fences = f.store.replay(FENCES, 0, 65).unwrap();
    assert_eq!(fences.len(), 2);
    assert_eq!(fences[0], first_fences[0]);
    let second_fence: Fence = serde_json::from_value(fences[1].payload.clone()).unwrap();
    assert_eq!(second_fence.run_id, second);
    assert_eq!(second_fence.source, stop_all.source);
    let inventory = application_inventory(&f.store, project);
    assert_application_inventory_row(&inventory, Projection, KEY, None);
    assert_application_inventory_row(&inventory, Projection, &stop.source.key, None);
    for journal in [&stop, &stop_all] {
        let proof = f
            .store
            .load_command_evidence(&journal.source.key, &journal.source.command_id)
            .unwrap()
            .unwrap();
        assert_application_inventory_row(&inventory, Command, &journal.source.command_id, None);
        for event in proof.events {
            assert_application_inventory_row(&inventory, Event, &event.sequence.to_string(), None);
        }
    }
    assert_inventory_commit_partition(
        &inventory,
        &[
            "original-core",
            &stop.source.command_id,
            &stop_all.source.command_id,
        ],
        16,
    );
    assert!(inventory.resources.is_empty());
    assert!(!inventory.live_work_settled);
    assert!(!inventory.confirmation_available);
    assert!(commit(&f.store, &one, &stop).unwrap().duplicate);
    assert_eq!(application_inventory(&f.store, project), inventory);
}

#[test]
fn malformed_inventory_cannot_partially_commit_an_application_reservation() {
    let f = Fixture::new();
    let r = f.reservation("a");
    let project = r.project_id;
    let j = step(r.id, 1);
    let c = reserve(&f.store, &f.session, r, &j).unwrap();
    let attribution = codeswitch_storage::InventoryAttribution::project(project.to_string());
    let mut inventory = c.inventory_for_journal(Some(&attribution));
    inventory.companions.remove(KEY).unwrap();
    let c = c.with_inventory(inventory).unwrap();
    let before_inventory = application_inventory(&f.store, project);
    let before_execution = f.state();
    assert!(commit(&f.store, &c, &j).is_err());
    assert!(f.store.load_projection(&j.source.key).unwrap().is_none());
    assert!(f
        .store
        .load_command_evidence(&j.source.key, &j.source.command_id)
        .unwrap()
        .is_none());
    assert_eq!(application_inventory(&f.store, project), before_inventory);
    assert_eq!(f.state(), before_execution);
}
