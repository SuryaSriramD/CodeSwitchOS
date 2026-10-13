//! Real SQLCipher and filesystem races; callbacks are synthetic and perform no native effects.
use super::*;
use crate::execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings};
use codeswitch_providers::ProviderKind;
use std::{
    path::Path,
    sync::{mpsc, Arc, Barrier},
    time::Duration,
};

const DB_KEY: [u8; 32] = [91; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    session: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("writer")).unwrap();
        let store = Store::open(dir.path().join("core.db"), &DB_KEY).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("initial-core", 0)
            .unwrap()
            .session;
        Self {
            dir,
            store,
            session,
        }
    }
    fn request(&self, kind: LifecycleKind) -> LifecycleRequest {
        LifecycleRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: WorkspaceLifecycleService::new(&self.store)
                .snapshot()
                .unwrap()
                .revision,
            target: LifecycleTarget::Volume {
                volume_id: Uuid::new_v4(),
            },
            kind,
            operation_digest: "b".repeat(64),
        }
    }
}
fn reserve(
    store: &Store,
    session: &CoreSession,
    path: &Path,
) -> Result<execution::ExecutionReceipt> {
    let authority = ExecutionAuthority::new(store);
    authority.execute(
        session,
        &ExecutionCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: authority.snapshot()?.revision,
            operation: ExecutionOperation::ReserveWriter {
                run_id: Uuid::new_v4(),
                root: path.into(),
                bindings: RunBindings {
                    assignment_id: Uuid::new_v4(),
                    assignment_generation: 1,
                    connection: ConnectionBinding {
                        id: Uuid::new_v4(),
                        generation: 1,
                        provider: ProviderKind::Codex,
                        account_fingerprint: "a".repeat(64),
                        runtime_version: "synthetic".into(),
                        configuration_digest: "b".repeat(64),
                    },
                    supervisor: None,
                    policy_revision: 1,
                    runner_instance: Uuid::new_v4(),
                },
            },
        },
    )
}
#[test]
fn every_unadmitted_writer_blocks_unknown_scope_and_restart_does_not_release_it() {
    let f = Fixture::new();
    let receipt = reserve(&f.store, &f.session, &f.dir.path().join("writer")).unwrap();
    let run = receipt.snapshot.runs.values().next().unwrap();
    assert!(run.actions.is_empty());
    assert_ne!(run.lease.state, LeaseState::Released);
    let service = WorkspaceLifecycleService::new(&f.store);
    for kind in [
        LifecycleKind::Provision,
        LifecycleKind::Mount,
        LifecycleKind::Prepare,
        LifecycleKind::RecoverStorage,
        LifecycleKind::RecoverMount,
        LifecycleKind::RecoverWorkspace,
        LifecycleKind::Detach,
    ] {
        assert!(service.begin(&f.session, &f.request(kind)).is_err());
    }
    let next = ExecutionAuthority::new(&f.store)
        .begin_core("next-core", receipt.snapshot.revision)
        .unwrap();
    assert!(service
        .begin(&next.session, &f.request(LifecycleKind::Mount))
        .is_err());
    assert!(service.snapshot().unwrap().active.is_empty());
}
#[test]
fn durable_intent_blocks_new_reservation_and_drop_never_releases_the_fence() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.request(LifecycleKind::Mount);
    let permit = service.begin(&f.session, &request).unwrap();
    let id = permit.operation_id();
    assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
    drop(permit);
    assert!(service.begin(&f.session, &request).is_err());
    assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
    let mut recovery = f.request(LifecycleKind::RecoverMount);
    recovery.target = request.target;
    service
        .begin_recovery(&f.session, &recovery, id)
        .unwrap()
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    assert!(service.snapshot().unwrap().active.is_empty());
    reserve(&f.store, &f.session, &f.dir.path().join("writer")).unwrap();
}
#[test]
fn successful_effect_commits_before_writer_and_completed_command_cannot_replay() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.request(LifecycleKind::Prepare);
    let permit = service.begin(&f.session, &request).unwrap();
    let id = permit.operation_id();
    permit
        .perform(|observe| {
            assert!(!observe);
            assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    assert_eq!(
        service.operation(id).unwrap().unwrap().phase,
        LifecyclePhase::Settled
    );
    let mut repeat = request;
    repeat.expected_revision = service.snapshot().unwrap().revision;
    assert!(service.begin(&f.session, &repeat).is_err());
    reserve(&f.store, &f.session, &f.dir.path().join("writer")).unwrap();
}
#[test]
fn separate_store_race_commits_exactly_one_writer_or_lifecycle_intent() {
    for _ in 0..8 {
        let f = Fixture::new();
        let barrier = Arc::new(Barrier::new(2));
        let request = f.request(LifecycleKind::Mount);
        let results = std::thread::scope(|scope| {
            let a = barrier.clone();
            let path = f.dir.path().join("core.db");
            let root = f.dir.path().join("writer");
            let session = f.session.clone();
            let writer = scope.spawn(move || {
                let store = Store::open(path, &DB_KEY).unwrap();
                a.wait();
                reserve(&store, &session, &root).is_ok()
            });
            let b = barrier.clone();
            let path = f.dir.path().join("core.db");
            let session = f.session.clone();
            let lifecycle = scope.spawn(move || {
                let store = Store::open(path, &DB_KEY).unwrap();
                b.wait();
                let admitted = WorkspaceLifecycleService::new(&store)
                    .begin(&session, &request)
                    .is_ok();
                admitted
            });
            (writer.join().unwrap(), lifecycle.join().unwrap())
        });
        assert_ne!(results.0, results.1);
        let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
        let lifecycle = WorkspaceLifecycleService::new(&f.store).snapshot().unwrap();
        assert_eq!(execution.runs.len() + lifecycle.active.len(), 1);
    }
}
#[test]
fn live_old_helper_excludes_recovery_and_later_observation_cannot_claim_quiescence() {
    let f = Fixture::new();
    let request = f.request(LifecycleKind::Mount);
    let target = request.target.clone();
    let (started_tx, started_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    std::thread::scope(|threads| {
        let path = f.dir.path().join("core.db");
        let session = f.session.clone();
        let helper = threads.spawn(move || {
            let store = Store::open(path, &DB_KEY).unwrap();
            let permit = WorkspaceLifecycleService::new(&store)
                .begin(&session, &request)
                .unwrap();
            let id = permit.operation_id();
            permit.perform(|_| {
                started_tx.send(id).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(((), true, "c".repeat(64)))
            })
        });
        let id = started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let authority = ExecutionAuthority::new(&f.store);
        let current = authority
            .begin_core("replacement-core", authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let service = WorkspaceLifecycleService::new(&f.store);
        let mut recovery = f.request(LifecycleKind::RecoverMount);
        recovery.target = target;
        assert!(service.begin_recovery(&current, &recovery, id).is_err());
        assert!(reserve(&f.store, &current, &f.dir.path().join("writer")).is_err());
        resume_tx.send(()).unwrap();
        assert!(helper.join().unwrap().is_err());
        service
            .begin_recovery(&current, &recovery, id)
            .unwrap()
            .perform(|observe| {
                assert!(observe);
                Ok(((), true, "d".repeat(64)))
            })
            .unwrap();
        let record = service.operation(id).unwrap().unwrap();
        assert!(record.requires_quiescence);
        assert_eq!(record.phase, LifecyclePhase::Uncertain);
        assert_eq!(service.snapshot().unwrap().active.len(), 1);
        assert!(reserve(&f.store, &current, &f.dir.path().join("writer")).is_err());
    });
}
#[test]
fn callback_error_remains_fenced_and_observation_does_not_replay_effect() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.request(LifecycleKind::Provision);
    let target = request.target.clone();
    let permit = service.begin(&f.session, &request).unwrap();
    let id = permit.operation_id();
    assert!(permit
        .perform::<()>(|_| Err(Error::InvalidState("synthetic helper uncertainty".into())))
        .is_err());
    let mut recovery = f.request(LifecycleKind::RecoverStorage);
    recovery.target = target;
    service
        .begin_recovery(&f.session, &recovery, id)
        .unwrap()
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    assert_eq!(
        service.operation(id).unwrap().unwrap().phase,
        LifecyclePhase::Uncertain
    );
    assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
}

#[test]
fn failed_observation_can_retry_without_inventing_a_mutating_helper() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.request(LifecycleKind::RecoverMount);
    let target = request.target.clone();
    let permit = service.begin(&f.session, &request).unwrap();
    let id = permit.operation_id();
    assert!(permit.observation_only());
    assert!(permit
        .perform::<()>(|observe| {
            assert!(observe);
            Err(Error::InvalidState("observer unavailable".into()))
        })
        .is_err());
    let mut recovery = f.request(LifecycleKind::RecoverMount);
    recovery.target = target;
    service
        .begin_recovery(&f.session, &recovery, id)
        .unwrap()
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    let record = service.operation(id).unwrap().unwrap();
    assert!(!record.requires_quiescence);
    assert_eq!(record.phase, LifecyclePhase::Settled);
    reserve(&f.store, &f.session, &f.dir.path().join("writer")).unwrap();
}

#[test]
fn immutable_origin_is_durable_before_callback_and_survives_recovery_and_store_reopen() {
    let f = Fixture::new();
    let request = f.request(LifecycleKind::Mount);
    let target = request.target.clone();
    let original_boot = Uuid::new_v4();
    let (id, origin) = boot::with_boot(original_boot, || {
        let service = WorkspaceLifecycleService::new(&f.store);
        let permit = service.begin(&f.session, &request).unwrap();
        let id = permit.operation_id();
        let origin = service.operation(id).unwrap().unwrap().origin.unwrap();
        let LifecycleOrigin::Mutation(facts) = &origin else {
            panic!("expected mutation origin")
        };
        assert_eq!(facts.command_id, request.command_id);
        assert_eq!(facts.operation_digest, request.operation_digest);
        assert_eq!(facts.kind, LifecycleKind::Mount);
        assert_eq!(facts.target, target);
        assert_eq!(facts.core_instance, f.session.instance());
        assert!(facts.qualified_helper_profile.is_none());
        assert!(facts.qualified_image_identity.is_none());
        assert!(permit
            .perform::<()>(|observe| {
                assert!(!observe);
                let reopened = Store::open(f.dir.path().join("core.db"), &DB_KEY).unwrap();
                let committed = WorkspaceLifecycleService::new(&reopened)
                    .operation(id)?
                    .unwrap();
                assert_eq!(committed.phase, LifecyclePhase::Started);
                assert_eq!(committed.origin.as_ref(), Some(&origin));
                Err(Error::InvalidState("synthetic interrupted helper".into()))
            })
            .is_err());
        (id, origin)
    });
    boot::with_boot(Uuid::new_v4(), || {
        let reopened = Store::open(f.dir.path().join("core.db"), &DB_KEY).unwrap();
        let authority = ExecutionAuthority::new(&reopened);
        let current = authority
            .begin_core("boot-replacement", authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let service = WorkspaceLifecycleService::new(&reopened);
        for attempt in 0..2 {
            let recovery = LifecycleRequest {
                command_id: format!("recover-origin-{attempt}"),
                expected_revision: service.snapshot().unwrap().revision,
                target: target.clone(),
                kind: LifecycleKind::RecoverMount,
                operation_digest: "d".repeat(64),
            };
            service
                .begin_recovery(&current, &recovery, id)
                .unwrap()
                .perform(|observe| {
                    assert!(observe);
                    Ok(((), true, "e".repeat(64)))
                })
                .unwrap();
            let record = service.operation(id).unwrap().unwrap();
            assert_eq!(record.origin.as_ref(), Some(&origin));
            assert_eq!(record.operation_digest, recovery.operation_digest);
            assert!(record.requires_quiescence);
            assert_eq!(record.phase, LifecyclePhase::Uncertain);
        }
        assert!(reserve(&reopened, &current, &f.dir.path().join("writer")).is_err());
    });
}

#[test]
fn same_boot_and_stale_boot_observations_fail_and_different_boot_never_releases() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = f.request(LifecycleKind::Provision);
    let target = request.target.clone();
    let old_boot = Uuid::new_v4();
    let id = boot::with_boot(old_boot, || {
        let permit = service.begin(&f.session, &request).unwrap();
        let id = permit.operation_id();
        permit.perform(|_| Ok(((), false, "c".repeat(64)))).unwrap();
        assert!(service.observe_boot_change(&f.session, id).is_err());
        id
    });
    boot::with_boot(Uuid::new_v4(), || {
        let before = value(&service.snapshot().unwrap()).unwrap();
        let proof = service.observe_boot_change(&f.session, id).unwrap();
        assert_eq!(proof.operation_id(), id);
        service.validate_boot_change(&f.session, &proof).unwrap();
        assert_eq!(value(&service.snapshot().unwrap()).unwrap(), before);
        assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
        let recovery = LifecycleRequest {
            command_id: "boot-observe".into(),
            expected_revision: service.snapshot().unwrap().revision,
            target,
            kind: LifecycleKind::RecoverStorage,
            operation_digest: "d".repeat(64),
        };
        service
            .begin_recovery(&f.session, &recovery, id)
            .unwrap()
            .perform(|_| Ok(((), true, "e".repeat(64))))
            .unwrap();
        assert!(service.validate_boot_change(&f.session, &proof).is_err());
        let proof = service.observe_boot_change(&f.session, id).unwrap();
        let authority = ExecutionAuthority::new(&f.store);
        let next = authority
            .begin_core("core-after-proof", authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        assert!(service.validate_boot_change(&next, &proof).is_err());
        assert!(service.validate_boot_change(&f.session, &proof).is_err());
        assert!(service.operation(id).unwrap().unwrap().requires_quiescence);
    });
}

#[test]
fn boot_change_between_intent_and_dispatch_prevents_callback() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let permit = boot::with_boot(Uuid::new_v4(), || {
        service
            .begin(&f.session, &f.request(LifecycleKind::Mount))
            .unwrap()
    });
    let id = permit.operation_id();
    boot::with_boot(Uuid::new_v4(), || {
        assert!(permit
            .perform::<()>(|_| panic!("a changed boot cannot dispatch the mutation"))
            .is_err());
    });
    assert_eq!(
        service.operation(id).unwrap().unwrap().phase,
        LifecyclePhase::Intent
    );
    assert!(service.snapshot().unwrap().active.contains_key(&id));
}

#[test]
fn caller_forged_boot_or_removed_origin_fails_the_immutable_receipt_check() {
    for remove in [false, true] {
        let f = Fixture::new();
        let service = WorkspaceLifecycleService::new(&f.store);
        let permit = service
            .begin(&f.session, &f.request(LifecycleKind::Mount))
            .unwrap();
        let id = permit.operation_id();
        drop(permit);
        let mut record = service.operation(id).unwrap().unwrap();
        let old = record.revision;
        if remove {
            record.origin = None;
        } else {
            let LifecycleOrigin::Mutation(origin) = record.origin.as_mut().unwrap() else {
                panic!()
            };
            origin.boot = boot::with_boot(Uuid::new_v4(), || BootSession::observe().unwrap());
        }
        record.revision += 1;
        f.store
            .commit(
                &operation_key(id),
                old,
                "synthetic-forged-origin",
                &value(&record).unwrap(),
                &[],
            )
            .unwrap();
        assert!(service.operation(id).is_err());
        assert!(service.observe_boot_change(&f.session, id).is_err());
    }
}

fn install_legacy_uncertainty(f: &Fixture) -> (Uuid, LifecycleTarget) {
    let id = Uuid::new_v4();
    let target = LifecycleTarget::Volume {
        volume_id: Uuid::new_v4(),
    };
    let record = LifecycleRecord {
        revision: 1,
        inventory_version: None,
        operation_id: id,
        target: target.clone(),
        kind: LifecycleKind::Mount,
        phase: LifecyclePhase::Started,
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        observation_only: false,
        requires_quiescence: false,
        operation_digest: "a".repeat(64),
        evidence_digest: None,
        origin: None,
        claim_id: Uuid::new_v4(),
        request_digest: "b".repeat(64),
    };
    assert!(value(&record).unwrap().get("inventoryVersion").is_none());
    let mut state = WorkspaceLifecycleSnapshot {
        revision: 1,
        ..Default::default()
    };
    state.active.insert(
        id,
        ActiveLifecycle {
            operation_id: id,
            target: target.clone(),
            scope: None,
        },
    );
    f.store
        .commit_with_updates(
            &operation_key(id),
            0,
            "legacy-intent",
            &value(&record).unwrap(),
            &[],
            &[ProjectionUpdate {
                key: KEY.into(),
                expected_revision: 0,
                value: value(&state).unwrap(),
            }],
            &[],
        )
        .unwrap();
    (id, target)
}
#[test]
fn legacy_uncertainty_is_explicitly_quarantined_without_inventing_original_boot() {
    let f = Fixture::new();
    let (id, target) = install_legacy_uncertainty(&f);
    let service = WorkspaceLifecycleService::new(&f.store);
    let mut original_quarantine = None;
    for attempt in 0..2 {
        boot::with_boot(Uuid::new_v4(), || {
            let request = LifecycleRequest {
                command_id: format!("legacy-recover-{attempt}"),
                expected_revision: service.snapshot().unwrap().revision,
                target: target.clone(),
                kind: LifecycleKind::RecoverMount,
                operation_digest: "c".repeat(64),
            };
            service
                .begin_recovery(&f.session, &request, id)
                .unwrap()
                .perform(|observe| {
                    assert!(observe);
                    Ok(((), true, "d".repeat(64)))
                })
                .unwrap();
            let record = service.operation(id).unwrap().unwrap();
            assert!(matches!(
                record.origin,
                Some(LifecycleOrigin::LegacyQuarantined { .. })
            ));
            assert!(record.requires_quiescence);
            assert_eq!(record.phase, LifecyclePhase::Uncertain);
            if let Some(origin) = &original_quarantine {
                assert_eq!(record.origin.as_ref(), Some(origin));
            } else {
                original_quarantine = record.origin;
            }
            assert!(service.observe_boot_change(&f.session, id).is_err());
        });
    }
}

#[test]
fn stable_service_retry_keeps_original_id_and_only_reobserves_settled_effect() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let target = f.request(LifecycleKind::Mount).target;
    let command = serde_json::json!({"command":"mount", "configuration":"synthetic"});
    let expected_id = service_operation_id(&target, LifecycleKind::Mount, "inner-mount").unwrap();
    let first = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "inner-mount",
        &command,
        false,
    )
    .unwrap();
    assert_eq!(first.operation_id(), expected_id);
    assert_eq!(
        service
            .service_operation(&target, LifecycleKind::Mount, "inner-mount")
            .unwrap()
            .unwrap()
            .operation_id,
        expected_id
    );
    first
        .perform(|observe| {
            assert!(!observe);
            Ok(((), true, "a".repeat(64)))
        })
        .unwrap();
    let completed = value(&service.operation(expected_id).unwrap().unwrap()).unwrap();
    let retry = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "inner-mount",
        &command,
        false,
    )
    .unwrap();
    assert!(retry.observation_only());
    assert_ne!(retry.operation_id(), expected_id);
    retry
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "b".repeat(64)))
        })
        .unwrap();
    assert_eq!(
        value(&service.operation(expected_id).unwrap().unwrap()).unwrap(),
        completed
    );
    assert_eq!(
        service
            .service_operation(&target, LifecycleKind::Mount, "inner-mount")
            .unwrap()
            .unwrap()
            .operation_id,
        expected_id
    );
    assert!(service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "inner-mount",
        &"changed",
        false
    )
    .is_err());
    assert!(service_permit_for_command(
        &f.store,
        &f.session,
        target,
        LifecycleKind::RecoverMount,
        "inner-mount",
        &command,
        false
    )
    .is_err());
}

#[test]
fn stable_uncertain_retry_and_explicit_recovery_preserve_mutation_fence_and_origin() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let target = f.request(LifecycleKind::Mount).target;
    let command = "exact-command";
    let first = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "uncertain-mount",
        &command,
        false,
    )
    .unwrap();
    let id = first.operation_id();
    let original = service.operation(id).unwrap().unwrap().origin;
    first.perform(|_| Ok(((), false, "a".repeat(64)))).unwrap();
    let retry = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "uncertain-mount",
        &command,
        true,
    )
    .unwrap();
    assert_eq!(retry.operation_id(), id);
    retry
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "b".repeat(64)))
        })
        .unwrap();
    assert!(service.operation(id).unwrap().unwrap().requires_quiescence);
    let recovery = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::RecoverMount,
        "explicit-recovery",
        &"read-only-reconcile",
        true,
    )
    .unwrap();
    assert_eq!(recovery.operation_id(), id);
    recovery
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    let record = service
        .service_operation(&target, LifecycleKind::RecoverMount, "explicit-recovery")
        .unwrap()
        .unwrap();
    assert_eq!(record.operation_id, id);
    assert_eq!(record.origin, original);
    assert_eq!(record.phase, LifecyclePhase::Uncertain);
    assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
}

fn synthetic_allocation(f: &Fixture) -> WorkspaceAllocation {
    let scope = PhysicalScope::observe(&f.dir.path().join("writer")).unwrap();
    let allocation = WorkspaceAllocation {
        binding: WorkspaceBinding {
            workspace_id: Uuid::new_v4(),
            project_id: Uuid::new_v4().to_string(),
            assignment_id: Some(Uuid::new_v4().to_string()),
            kind: crate::managed_workspace::WorkspaceKind::Worker,
        },
        capture_id: Uuid::new_v4(),
        volume_id: Uuid::new_v4(),
        volume_uuid: Uuid::new_v4().to_string(),
        snapshot_id: "synthetic".into(),
        capture_digest: "a".repeat(64),
        workspace_scope: scope.clone(),
        volume_scope: scope,
    };
    let mut state = WorkspaceLifecycleSnapshot {
        revision: 1,
        ..Default::default()
    };
    state
        .allocations
        .insert(allocation.binding.workspace_id, allocation.clone());
    f.store
        .commit(KEY, 0, "synthetic-allocation", &value(&state).unwrap(), &[])
        .unwrap();
    allocation
}
#[test]
fn known_target_projection_and_allocation_facts_are_pinned_at_first_intent() {
    let f = Fixture::new();
    let allocation = synthetic_allocation(&f);
    let storage_key = format!("workspace.storage.volume.v1:{}", allocation.volume_id);
    let before = serde_json::json!({"synthetic":"known target before dispatch"});
    f.store
        .commit(&storage_key, 0, "synthetic-target-before", &before, &[])
        .unwrap();
    let service = WorkspaceLifecycleService::new(&f.store);
    let mut request = f.request(LifecycleKind::Prepare);
    request.target = LifecycleTarget::Workspace {
        workspace_id: allocation.binding.workspace_id,
    };
    let permit = service.begin(&f.session, &request).unwrap();
    let id = permit.operation_id();
    permit.perform(|_| Ok(((), false, "b".repeat(64)))).unwrap();
    let original = service.operation(id).unwrap().unwrap().origin.unwrap();
    let LifecycleOrigin::Mutation(facts) = &original else {
        panic!()
    };
    assert_eq!(facts.scope.as_ref(), Some(&allocation.workspace_scope));
    assert_eq!(facts.volume_uuid.as_ref(), Some(&allocation.volume_uuid));
    assert_eq!(
        facts.target_records,
        vec![TargetRecordProvenance {
            key: storage_key.clone(),
            revision: 1,
            digest: digest(&before).unwrap()
        }]
    );
    f.store
        .commit(
            &storage_key,
            1,
            "synthetic-target-after",
            &serde_json::json!({"synthetic":"changed"}),
            &[],
        )
        .unwrap();
    let recovery = LifecycleRequest {
        command_id: "recover-known-target".into(),
        expected_revision: service.snapshot().unwrap().revision,
        target: request.target,
        kind: LifecycleKind::RecoverWorkspace,
        operation_digest: "c".repeat(64),
    };
    let permit = service.begin_recovery(&f.session, &recovery, id).unwrap();
    drop(permit);
    assert_eq!(
        service.operation(id).unwrap().unwrap().origin,
        Some(original)
    );
}

#[test]
fn retained_observation_guards_fence_writer_and_settle_only_exact_committed_evidence() {
    let f = Fixture::new();
    let allocation = synthetic_allocation(&f);
    let service = WorkspaceLifecycleService::new(&f.store);
    let mut request = f.request(LifecycleKind::ObserveWorkspace);
    request.target = LifecycleTarget::Workspace {
        workspace_id: allocation.binding.workspace_id,
    };
    let mut permit = service.begin(&f.session, &request).unwrap();
    assert!(permit.observation_only());
    assert!(permit.observation_guards().is_err());
    permit.start_observation().unwrap();
    assert!(permit.start_observation().is_err());
    let guards = permit.observation_guards().unwrap();
    assert_eq!(guards.len(), 3);
    assert!(reserve(&f.store, &f.session, &f.dir.path().join("writer")).is_err());
    f.store
        .commit_guarded(
            "synthetic.observation",
            0,
            "synthetic-evidence",
            &serde_json::json!({"digest":"e".repeat(64)}),
            &[],
            &guards,
        )
        .unwrap();
    permit.finish_observation(&"e".repeat(64)).unwrap();
    permit.finish_observation(&"e".repeat(64)).unwrap();
    assert!(permit.finish_observation(&"f".repeat(64)).is_err());
    assert!(permit.observation_guards().is_err());
    assert_eq!(
        service
            .operation(permit.operation_id())
            .unwrap()
            .unwrap()
            .phase,
        LifecyclePhase::Settled
    );
    reserve(&f.store, &f.session, &f.dir.path().join("writer")).unwrap();
}

#[test]
fn observation_cannot_adopt_mutation_or_survive_core_replacement_as_authority() {
    let f = Fixture::new();
    let allocation = synthetic_allocation(&f);
    let service = WorkspaceLifecycleService::new(&f.store);
    let mut request = f.request(LifecycleKind::Prepare);
    request.target = LifecycleTarget::Workspace {
        workspace_id: allocation.binding.workspace_id,
    };
    let mut mutation = service.begin(&f.session, &request).unwrap();
    assert!(mutation.start_observation().is_err());
    let id = mutation.operation_id();
    mutation
        .perform(|_| Ok(((), false, "a".repeat(64))))
        .unwrap();
    request.command_id = "not-mutation-recovery".into();
    request.expected_revision = service.snapshot().unwrap().revision;
    request.kind = LifecycleKind::ObserveWorkspace;
    assert!(service.begin_recovery(&f.session, &request, id).is_err());
    assert!(service.begin(&f.session, &request).is_err());

    let f = Fixture::new();
    let allocation = synthetic_allocation(&f);
    let service = WorkspaceLifecycleService::new(&f.store);
    let mut request = f.request(LifecycleKind::ObserveWorkspace);
    request.target = LifecycleTarget::Workspace {
        workspace_id: allocation.binding.workspace_id,
    };
    let mut permit = service.begin(&f.session, &request).unwrap();
    permit.start_observation().unwrap();
    let id = permit.operation_id();
    let authority = ExecutionAuthority::new(&f.store);
    let current = authority
        .begin_core(
            "observation-restart",
            authority.snapshot().unwrap().revision,
        )
        .unwrap()
        .session;
    assert!(permit.observation_guards().is_err());
    assert!(permit.finish_observation(&"a".repeat(64)).is_err());
    assert!(reserve(&f.store, &current, &f.dir.path().join("writer")).is_err());
    drop(permit);
    request.command_id = "explicit-read-only-recovery".into();
    request.expected_revision = service.snapshot().unwrap().revision;
    let mut recovery = service.begin_recovery(&current, &request, id).unwrap();
    recovery.start_observation().unwrap();
    recovery.finish_observation(&"b".repeat(64)).unwrap();
    assert!(!service.operation(id).unwrap().unwrap().requires_quiescence);
}

#[test]
fn known_wrapper_target_is_preserved_when_uuid_becomes_known_on_exact_retry() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let volume_id = Uuid::new_v4();
    let target = LifecycleTarget::Volume { volume_id };
    let mut context = ServiceTargetContext {
        volume_id,
        volume_uuid: None,
        app_root: f.dir.path().into(),
    };
    let command = "exact-configured-mount";
    let first = service_permit_for_command_with_target(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "context-mount",
        &command,
        false,
        &context,
    )
    .unwrap();
    let id = first.operation_id();
    first
        .perform(|observation| {
            assert!(!observation);
            Ok(((), true, "a".repeat(64)))
        })
        .unwrap();
    let original = service.operation(id).unwrap().unwrap().origin.unwrap();
    let LifecycleOrigin::Mutation(facts) = &original else {
        panic!()
    };
    let known = facts.known_target.as_ref().unwrap();
    assert_eq!(known.volume_id, volume_id);
    assert_eq!(known.app_root, context.app_root);
    assert!(known.volume_uuid.is_none());
    context.volume_uuid = Some(Uuid::new_v4().to_string());
    let retry = service_permit_for_command_with_target(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Mount,
        "context-mount",
        &command,
        false,
        &context,
    )
    .unwrap();
    retry
        .perform(|observation| {
            assert!(observation);
            Ok(((), true, "b".repeat(64)))
        })
        .unwrap();
    assert_eq!(
        service
            .service_operation(&target, LifecycleKind::Mount, "context-mount")
            .unwrap()
            .unwrap()
            .origin,
        Some(original)
    );
    context.app_root = f.dir.path().join("different-configured-root");
    assert!(service_permit_for_command_with_target(
        &f.store,
        &f.session,
        target,
        LifecycleKind::Mount,
        "context-mount",
        &command,
        false,
        &context
    )
    .is_err());
}

#[test]
fn preparation_records_known_held_volume_before_allocation_and_rejects_changed_uuid() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let target = LifecycleTarget::Workspace {
        workspace_id: Uuid::new_v4(),
    };
    let mut context = ServiceTargetContext {
        volume_id: Uuid::new_v4(),
        volume_uuid: Some(Uuid::new_v4().to_string()),
        app_root: f.dir.path().into(),
    };
    let mount_key = format!("workspace.managed.mount.v1:{}", context.volume_id);
    let mounted = serde_json::json!({"fixture": "existing held mount"});
    f.store
        .commit(&mount_key, 0, "fixture-held-mount", &mounted, &[])
        .unwrap();
    let first = service_permit_for_command_with_target(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::Prepare,
        "context-prepare",
        &"exact-preparation",
        false,
        &context,
    )
    .unwrap();
    let id = first.operation_id();
    let record = service.operation(id).unwrap().unwrap();
    let Some(LifecycleOrigin::Mutation(facts)) = &record.origin else {
        panic!()
    };
    assert_eq!(facts.volume_id, Some(context.volume_id));
    assert_eq!(facts.volume_uuid, context.volume_uuid);
    assert_eq!(
        facts.target_records,
        vec![TargetRecordProvenance {
            key: mount_key,
            revision: 1,
            digest: digest(&mounted).unwrap()
        }]
    );
    assert!(facts.scope.is_none());
    assert!(facts.qualified_image_identity.is_none());
    first
        .perform(|observation| {
            assert!(!observation);
            Ok(((), true, "c".repeat(64)))
        })
        .unwrap();
    context.volume_uuid = Some(Uuid::new_v4().to_string());
    assert!(service_permit_for_command_with_target(
        &f.store,
        &f.session,
        target,
        LifecycleKind::Prepare,
        "context-prepare",
        &"exact-preparation",
        false,
        &context
    )
    .is_err());
}

#[test]
fn a_legacy_state_hint_cannot_rewrite_a_known_read_only_origin_as_mutating() {
    let f = Fixture::new();
    let service = WorkspaceLifecycleService::new(&f.store);
    let target = f.request(LifecycleKind::RecoverStorage).target;
    let first = service_permit_for_command(
        &f.store,
        &f.session,
        target.clone(),
        LifecycleKind::RecoverStorage,
        "known-observer",
        &"read-only-command",
        false,
    )
    .unwrap();
    let id = first.operation_id();
    first
        .perform(|observe| {
            assert!(observe);
            Ok(((), false, "a".repeat(64)))
        })
        .unwrap();
    let original = service.operation(id).unwrap().unwrap().origin;
    // ReconciliationRequired in the inner storage projection is only a conservative legacy hint.
    // The durable outer origin already proves this claim has never had mutation authority.
    let retry = service_permit_for_command(
        &f.store,
        &f.session,
        target,
        LifecycleKind::RecoverStorage,
        "next-observer",
        &"new-read-only-command",
        true,
    )
    .unwrap();
    retry
        .perform(|observe| {
            assert!(observe);
            Ok(((), true, "b".repeat(64)))
        })
        .unwrap();
    let record = service.operation(id).unwrap().unwrap();
    assert_eq!(record.origin, original);
    assert_eq!(record.phase, LifecyclePhase::Settled);
    assert!(!record.requires_quiescence);
}

#[test]
fn first_owned_operation_keeps_original_project_after_repository_changes() {
    let f = Fixture::new();
    let allocation = synthetic_allocation(&f);
    let name = format!(
        "workspace.managed.repository.v1:{}",
        allocation.binding.workspace_id
    );
    let body = serde_json::json!({"snapshot":{"revision":1,"binding":allocation.binding}});
    f.store
        .commit_with_inventory(
            &name,
            0,
            "repository-first",
            &body,
            &[NewEvent::new(
                "application:managed-workspaces",
                "workspace.repository.observed",
                serde_json::json!({"workspaceRecord":name,"revision":1,"executionEligible":false}),
            )],
            &[],
            &[],
            &CommitInventory::project(&allocation.binding.project_id, 1),
        )
        .unwrap();
    let service = WorkspaceLifecycleService::new(&f.store);
    let request = LifecycleRequest {
        command_id: "owned-operation".into(),
        expected_revision: 1,
        target: LifecycleTarget::Workspace {
            workspace_id: allocation.binding.workspace_id,
        },
        kind: LifecycleKind::Prepare,
        operation_digest: "b".repeat(64),
    };
    let permit = service.begin(&f.session, &request).unwrap();
    let first = f
        .store
        .read_workspace_lifecycle_original_inventory(permit.operation_id(), &request.command_id)
        .unwrap()
        .unwrap();
    let inventory = first.inventory.unwrap();
    assert_eq!(
        inventory.primary.ownership,
        InventoryOwnership::project(&allocation.binding.project_id)
    );
    assert_eq!(
        inventory.companions[KEY].ownership,
        application_attribution().ownership
    );
    let changed = Uuid::new_v4().to_string();
    let body = serde_json::json!({"snapshot":{"revision":2,"binding":{"workspaceId":allocation.binding.workspace_id,"projectId":changed}}});
    f.store
        .commit_with_inventory(
            &name,
            1,
            "repository-other-project",
            &body,
            &[],
            &[],
            &[],
            &CommitInventory::project(&changed, 0),
        )
        .unwrap();
    let operation = permit.operation_id();
    permit.perform(|_| Ok(((), true, "c".repeat(64)))).unwrap();
    let current = f
        .store
        .authenticated_latest_projection(&operation_key(operation))
        .unwrap()
        .unwrap();
    assert_eq!(current.ownership, inventory.primary.ownership);
    assert_eq!(current.projection["inventoryVersion"], serde_json::json!(1));
    let original = f
        .store
        .read_workspace_lifecycle_original_inventory(operation, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(original.inventory, Some(inventory));
}

#[test]
fn shared_allocation_registry_keeps_sixty_five_projects_without_project_cap() {
    let f = Fixture::new();
    let template = synthetic_allocation(&f);
    let mut state = WorkspaceLifecycleSnapshot {
        revision: 2,
        ..Default::default()
    };
    for _ in 0..65 {
        let mut allocation = template.clone();
        allocation.binding.workspace_id = Uuid::new_v4();
        allocation.binding.project_id = Uuid::new_v4().to_string();
        state
            .allocations
            .insert(allocation.binding.workspace_id, allocation);
    }
    let inventory = aggregate_inventory(&state).unwrap();
    assert_eq!(
        inventory.primary.ownership,
        application_attribution().ownership
    );
    assert_eq!(inventory.primary.resources.len(), 65);
    assert!(inventory.events[0].resources.is_empty());
    f.store
        .commit_with_inventory(
            KEY,
            1,
            "sixty-five-projects",
            &value(&state).unwrap(),
            &[event("allocationRegistered", &state.revision).unwrap()],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
    assert_eq!(
        WorkspaceLifecycleService::new(&f.store)
            .snapshot()
            .unwrap()
            .allocations
            .len(),
        65
    );
    assert_eq!(
        f.store
            .authenticated_command_projection(KEY, "sixty-five-projects")
            .unwrap()
            .unwrap()
            .ownership,
        application_attribution().ownership
    );
}

#[test]
fn every_actual_serialized_origin_kind_authenticates_its_first_inventory() {
    for kind in 0..3 {
        let f = Fixture::new();
        let legacy = if kind == 2 {
            Some(install_legacy_uncertainty(&f))
        } else {
            None
        };
        let service = WorkspaceLifecycleService::new(&f.store);
        let mut request = f.request(if kind == 0 {
            LifecycleKind::Mount
        } else {
            LifecycleKind::RecoverMount
        });
        if let Some((_, target)) = &legacy {
            request.target = target.clone();
        }
        let permit = match legacy {
            Some((id, _)) => service.begin_recovery(&f.session, &request, id),
            None => service.begin(&f.session, &request),
        }
        .unwrap();
        let actual = service.operation(permit.operation_id()).unwrap().unwrap();
        let encoded = value(&actual).unwrap();
        assert_eq!(encoded["inventoryVersion"], serde_json::json!(1));
        if kind == 0 {
            assert_eq!(encoded["origin"]["commandId"], request.command_id);
        } else {
            assert_eq!(encoded["origin"]["command_id"], request.command_id);
        }
        let first = f
            .store
            .read_workspace_lifecycle_original_inventory(permit.operation_id(), &request.command_id)
            .unwrap()
            .unwrap();
        assert_eq!(first.evidence.projection, encoded);
        assert_eq!(
            first.inventory.unwrap().primary.ownership,
            application_attribution().ownership
        );
        drop(permit); // No callback, settlement or resumed authority.
    }
}
