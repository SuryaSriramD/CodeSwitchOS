//! Synthetic interruption points around actual durable services and the real
//! watchdog/native fixture. No APFS or live provider qualification is claimed.
use super::managed::ManagedHarness;
use super::native_dispatch::{delivery, native_session, synthetic_command, until};
use super::*;
use codeswitch_orchestrator::native_dispatch::{self, FixtureDispatchFailure, ManagedNativeTurn};
use std::time::{Duration, Instant};

fn native_kinds(f: &Fixture, kind: &str) -> usize {
    f.store
        .replay(&f.project.to_string(), 0, 1000)
        .unwrap()
        .iter()
        .filter(|event| event.kind == "nativeDispatchObserved" && event.payload["kind"] == kind)
        .count()
}
fn await_interruption(turn: &mut ManagedNativeTurn<'_, '_, '_>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Err(error) = turn.tick() {
            assert!(
                error
                    .to_string()
                    .contains("Synthetic dispatcher commit interruption"),
                "{error}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "fixture interruption was not reached"
        );
    }
}

fn recover_command(p: &Prepared, revision: u64, page: u32) -> ReconcileNativeContextCommand {
    ReconcileNativeContextCommand {
        command_id: id(),
        expected_revision: revision,
        run_id: p.subject.run_id(),
        action_id: p.subject.action_id(),
        max_observations: page,
    }
}

#[test]
fn acceptance_before_full_write_stays_queued_and_uses_acceptance_revision_identity() {
    use codeswitch_orchestrator::native_dispatch::NativeDispatchRecord;
    use codeswitch_runner::{RunnerBinding, RunnerScope};
    use codeswitch_storage::NewEvent;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    for (wrong_bytes, acknowledged_first) in [(false, false), (true, false), (false, true)] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
        let p = f.worker_in_workspace(
            0,
            "worker-0",
            f.worker_profile,
            None,
            if acknowledged_first {
                AcknowledgmentCapability::ExactManifest
            } else {
                AcknowledgmentCapability::Unavailable
            },
        );
        let request = f.request(&p);
        let frame = f.frame(&p, &request);
        let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        // Explicit synthetic observation fixture: claim without starting a child.
        // Actual helper/one-frame evidence is covered by the adjacent tests.
        f.admission()
            .submit_once(&f.session, admitted.permit.unwrap(), &frame, |_| Ok(()))
            .unwrap();
        let mut native = NativeDispatchRecord {
            revision: 0,
            last_observation_digest: String::new(),
            project_id: f.project.to_string(),
            binding: RunnerBinding {
                core_instance: f.session.instance(),
                core_generation: f.session.generation(),
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                dispatch_id: request.dispatch_id,
                runner_instance: p.runner,
                scope: RunnerScope::ProjectWriter {
                    generation: p.subject.generation(),
                },
                authority_digest: frame.binding().unwrap().authority_digest.clone(),
            },
            wire_digest: frame.digest(),
            input_digest: admitted.record.input_hash,
            launch_digest: "c".repeat(64),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: None,
            native_turn_id: None,
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        let journal_key = format!(
            "native.dispatch.v1.{}.{}",
            p.subject.run_id(),
            p.subject.action_id()
        );
        let observe = |record: &mut NativeDispatchRecord,
                       kind: &str,
                       payload: serde_json::Value| {
            let expected = record.revision;
            record.revision += 1;
            record.last_observation_digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(kind, &payload, &*record)).unwrap())
            );
            f.store.commit(&journal_key, expected,
                &format!("native-observation.{}.{}", request.dispatch_id, record.revision),
                &serde_json::to_value(&*record).unwrap(),
                &[NewEvent::new(f.project.to_string(), "nativeDispatchObserved", json!({
                    "dispatchId":request.dispatch_id,"runId":p.subject.run_id(),"actionId":p.subject.action_id(),
                    "revision":record.revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload,
                }))]).unwrap();
        };
        observe(&mut native, "dispatchPrepared", json!({}));
        native.provider_accepted = true;
        native.native_turn_id = Some("original-acceptance".into());
        observe(&mut native, "providerAccepted", json!({"sourceSequence":4}));
        native.input_written = true;
        assert_ne!(p.input.len(), frame.bytes().len());
        observe(
            &mut native,
            "childInputWritten",
            json!({
                "wireDigest":frame.digest(),"bytes":if wrong_bytes {p.input.len()} else {frame.bytes().len()},
                "firstControlSequence":1,"lastControlSequence":2,"sourceSequence":5,
            }),
        );
        native.native_turn_id = Some("later-native-observation".into());
        observe(&mut native, "providerObserved", json!({"sourceSequence":6}));
        if acknowledged_first {
            // A supported acknowledgment committed before native acceptance was
            // synchronized. Historical import must retain it and add acceptance.
            let before = delivery(&f, &p).record;
            let target = ContextDeliveryTarget {
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                dispatch_id: request.dispatch_id,
                runner_instance: p.runner,
                writer_generation: p.subject.generation(),
                recipient_id: before.package.manifest.binding.recipient_id,
                manifest_hash: before.package.manifest.content_hash,
            };
            let context = ContextDeliveryService::new(&f.store);
            let included = context
                .observe(
                    &f.session,
                    &ObserveContextCommand {
                        command_id: id(),
                        expected_revision: before.revision,
                        observation: ContextDeliveryObservation::included(
                            &f.session,
                            target.clone(),
                            std::str::from_utf8(&p.input).unwrap(),
                            Uuid::new_v4(),
                            1,
                        ),
                    },
                )
                .unwrap();
            context
                .observe(
                    &f.session,
                    &ObserveContextCommand {
                        command_id: id(),
                        expected_revision: included.record.revision,
                        observation: ContextDeliveryObservation::acknowledged_manifest(
                            &f.session,
                            target,
                            Uuid::new_v4(),
                            2,
                        ),
                    },
                )
                .unwrap();
        }
        let authority = ExecutionAuthority::new(&f.store);
        let session = authority
            .begin_core(&id(), authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let service = ContextDeliveryService::new(&f.store);
        let first = service
            .reconcile_native_history(
                &session,
                &recover_command(&p, delivery(&f, &p).record.revision, 2),
            )
            .unwrap();
        assert_eq!(
            first.record.state,
            if acknowledged_first {
                ContextDeliveryState::Acknowledged
            } else {
                ContextDeliveryState::Queued
            }
        );
        assert_eq!(
            first.record.evidence.len(),
            if acknowledged_first { 2 } else { 0 }
        );
        assert!(first
            .record
            .native_reconciliation
            .as_ref()
            .unwrap()
            .provider_accepted
            .is_some());
        let next = service
            .reconcile_native_history(&session, &recover_command(&p, first.record.revision, 2));
        if wrong_bytes {
            assert!(next.is_err());
            assert_eq!(delivery(&f, &p).record.state, ContextDeliveryState::Queued);
        } else {
            let record = next.unwrap().record;
            assert!(record.native_reconciliation.as_ref().unwrap().complete());
            assert_eq!(
                record.state,
                if acknowledged_first {
                    ContextDeliveryState::Acknowledged
                } else {
                    ContextDeliveryState::ProviderAccepted
                }
            );
            assert_eq!(
                record.evidence.len(),
                if acknowledged_first { 3 } else { 2 }
            );
            assert!(
                matches!(&record.evidence.last().unwrap().kind, DeliveryEvidenceKind::ProviderAccepted {provider_receipt_id} if provider_receipt_id == "original-acceptance")
            );
        }
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    }
}

#[test]
fn new_core_recovers_committed_gaps_in_bounded_pages_without_native_replay_or_authority() {
    for (kind, point) in [
        ("startupContext", FixtureDispatchFailure::ContextSync),
        ("providerAccepted", FixtureDispatchFailure::AfterCommit),
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let dispatch = request.dispatch_id;
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn =
            ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
        turn.fixture_fail_once(kind, point).unwrap();
        await_interruption(&mut turn);
        let native = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
            .unwrap()
            .unwrap();
        assert!(native.input_written);
        drop(turn);
        let marker_before = std::fs::read(&marker).ok();
        let authority = ExecutionAuthority::new(&f.store);
        let mut session = authority
            .begin_core(&id(), authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let mut unchanged_execution = serde_json::to_value(authority.snapshot().unwrap()).unwrap();
        let unchanged_admission = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
        let context = ContextDeliveryService::new(&f.store);
        let before = delivery(&f, &p);
        assert!(context
            .reconcile_native_history(&f.session, &recover_command(&p, before.record.revision, 1))
            .is_err());
        let receipt = context
            .record_recovery(
                &session,
                &RecoverContextCommand {
                    command_id: id(),
                    expected_revision: before.record.revision,
                    run_id: p.subject.run_id(),
                    action_id: p.subject.action_id(),
                },
            )
            .unwrap();
        let mut record = receipt.record;
        let mut pages = 0;
        loop {
            let command = recover_command(&p, record.revision, 1);
            let receipt = context
                .reconcile_native_history(&session, &command)
                .unwrap();
            assert!(!receipt.duplicate);
            let duplicate = context
                .reconcile_native_history(&session, &command)
                .unwrap();
            assert!(duplicate.duplicate);
            assert_eq!(
                serde_json::to_value(&receipt.record).unwrap(),
                serde_json::to_value(&duplicate.record).unwrap()
            );
            record = receipt.record;
            pages += 1;
            let progress = record.native_reconciliation.as_ref().unwrap();
            assert_eq!(progress.scanned_revision, pages);
            assert_eq!(progress.source_core_generation, f.session.generation());
            assert_eq!(progress.reconciled_by_core_generation, session.generation());
            if progress.complete() {
                break;
            }
            if pages == 1 {
                let old_session = session;
                session = authority
                    .begin_core(&id(), authority.snapshot().unwrap().revision)
                    .unwrap()
                    .session;
                unchanged_execution = serde_json::to_value(authority.snapshot().unwrap()).unwrap();
                assert!(context
                    .reconcile_native_history(
                        &old_session,
                        &recover_command(&p, record.revision, 1)
                    )
                    .is_err());
            }
            assert!(pages < native.revision);
        }
        assert_eq!(pages, native.revision);
        assert_eq!(
            record.state,
            if native.provider_accepted {
                ContextDeliveryState::ProviderAccepted
            } else {
                ContextDeliveryState::Included
            }
        );
        assert_eq!(record.recovery, Some(ContextRecoveryReason::CoreRestarted));
        assert!(!record.whole_manifest_acknowledged);
        assert!(record.acknowledged_event_ids.is_empty());
        assert!(record
            .evidence
            .iter()
            .all(|e| e.observing_core_generation == f.session.generation()));
        assert_eq!(
            serde_json::to_value(authority.snapshot().unwrap()).unwrap(),
            unchanged_execution
        );
        assert_eq!(
            serde_json::to_value(f.admission().snapshot().unwrap()).unwrap(),
            unchanged_admission
        );
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(
            authority.snapshot().unwrap().runs[&p.subject.run_id()]
                .lease
                .state,
            LeaseState::ReconciliationRequired
        );
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&dispatch].state,
            AdmissionState::Claimed
        );
        assert_eq!(std::fs::read(&marker).ok(), marker_before);
        assert!(marker_before.as_ref().is_none_or(|bytes| bytes
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            == 1));
    }
}

#[test]
fn new_core_recovery_preserves_existing_live_delivery_and_concurrent_retries_commit_once() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    until(&mut turn, |record| record.terminal.is_some());
    drop(turn);
    let before = delivery(&f, &p).record;
    assert_eq!(before.state, ContextDeliveryState::ProviderAccepted);
    let authority = ExecutionAuthority::new(&f.store);
    let session = authority
        .begin_core(&id(), authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let command = recover_command(&p, before.revision, 128);
    let barrier = Arc::new(Barrier::new(2));
    // Each fresh store must complete its provider census before use; warm serially (the dispatch gate is exclusive).
    let stores: Vec<_> = (0..2)
        .map(|_| {
            let store = Store::open(f.path(), &KEY).unwrap();
            super::provider_fixture::warm_store(&store);
            store
        })
        .collect();
    let workers: Vec<_> = stores
        .into_iter()
        .map(|store| {
            let session = session.clone();
            let command = command.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ContextDeliveryService::new(&store)
                    .reconcile_native_history(&session, &command)
                    .unwrap()
            })
        })
        .collect();
    let receipts: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(receipts.iter().filter(|r| !r.duplicate).count(), 1);
    let after = delivery(&f, &p).record;
    assert_eq!(after.revision, before.revision + 1);
    assert!(after.native_reconciliation.as_ref().unwrap().complete());
    assert_eq!(
        serde_json::to_value(after.evidence).unwrap(),
        serde_json::to_value(before.evidence).unwrap()
    );
    assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
}

#[test]
fn missing_native_command_receipt_cannot_be_replaced_by_projection_flags() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    turn.fixture_fail_once("startupContext", FixtureDispatchFailure::ContextSync)
        .unwrap();
    await_interruption(&mut turn);
    drop(turn);
    let mut native = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    let previous = native.revision;
    native.revision += 1;
    // Explicit synthetic corruption: a latest projection with no corresponding
    // native-observation command. It cannot supply historical delivery proof.
    f.store
        .commit(
            &format!(
                "native.dispatch.v1.{}.{}",
                p.subject.run_id(),
                p.subject.action_id()
            ),
            previous,
            &id(),
            &serde_json::to_value(native).unwrap(),
            &[],
        )
        .unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    let session = authority
        .begin_core(&id(), authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let before = delivery(&f, &p).record;
    assert!(ContextDeliveryService::new(&f.store)
        .reconcile_native_history(&session, &recover_command(&p, before.revision, 128))
        .is_err());
    assert_eq!(
        serde_json::to_value(delivery(&f, &p).record).unwrap(),
        serde_json::to_value(before).unwrap()
    );
}

#[test]
fn altered_manifest_prior_acceptance_or_saved_cursor_cannot_be_blessed_by_recovery() {
    for tamper in ["manifest", "acceptance", "cursor"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "normal");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn =
            ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
        until(&mut turn, |record| record.terminal.is_some());
        drop(turn);
        let authority = ExecutionAuthority::new(&f.store);
        let session = authority
            .begin_core(&id(), authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let service = ContextDeliveryService::new(&f.store);
        if tamper == "cursor" {
            service
                .reconcile_native_history(
                    &session,
                    &recover_command(&p, delivery(&f, &p).record.revision, 1),
                )
                .unwrap();
        }
        let context_key = format!(
            "context.startup.v1:{}:{}",
            p.subject.run_id(),
            p.subject.action_id()
        );
        let mut projection = f.store.load_projection(&context_key).unwrap().unwrap();
        // Explicit synthetic corruptions of a mutable projection, not supported
        // production edits. Immutable command receipts remain untouched.
        match tamper {
            "manifest" => {
                projection.value["record"]["package"]["manifest"]["binding"]["simulation"] =
                    serde_json::json!(true)
            }
            "acceptance" => {
                let evidence = projection.value["record"]["evidence"]
                    .as_array_mut()
                    .unwrap();
                let accepted = evidence
                    .iter_mut()
                    .find(|e| e["kind"]["type"] == "providerAccepted")
                    .unwrap();
                accepted["kind"]["provider_receipt_id"] = serde_json::json!("another-native-turn");
            }
            "cursor" => {
                projection.value["record"]["nativeReconciliation"]["scannedDigest"] =
                    serde_json::json!("a".repeat(64))
            }
            _ => unreachable!(),
        }
        projection.value["record"]["revision"] = serde_json::json!(projection.revision + 1);
        f.store
            .commit(
                &context_key,
                projection.revision,
                &id(),
                &projection.value,
                &[],
            )
            .unwrap();
        let revision = projection.revision + 1;
        assert!(
            service
                .reconcile_native_history(&session, &recover_command(&p, revision, 128))
                .is_err(),
            "accepted synthetic {tamper} corruption"
        );
        assert_eq!(delivery(&f, &p).record.revision, revision);
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    }
}

#[test]
fn interrupted_terminal_commit_retains_candidate_and_uncertain_ack_reuses_exact_receipt() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let dispatch = request.dispatch_id;
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn =
            ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
        turn.fixture_fail_once("processTerminal", point).unwrap();
        await_interruption(&mut turn);
        assert!(
            turn.record().terminal.is_none(),
            "uncommitted candidate escaped"
        );
        let stored = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.terminal.is_some(),
            point == FixtureDispatchFailure::AfterCommit
        );
        let before = native_kinds(&f, "processTerminal");
        let record = until(&mut turn, |record| record.terminal.is_some());
        assert_eq!(native_kinds(&f, "processTerminal"), 1);
        assert_eq!(
            before,
            usize::from(point == FixtureDispatchFailure::AfterCommit)
        );
        assert_eq!(record.effects, "unknown");
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&dispatch].state,
            AdmissionState::Claimed
        );
        assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
        assert_eq!(
            serde_json::to_value(turn.record()).unwrap(),
            serde_json::to_value(
                native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
                    .unwrap()
                    .unwrap()
            )
            .unwrap()
        );
        assert_eq!(
            delivery(&f, &p).record.state,
            ContextDeliveryState::ProviderAccepted
        );
    }
}

#[test]
fn failed_input_commit_and_context_sync_retry_before_terminal_without_losing_observations() {
    for (kind, point) in [
        ("childInputWritten", FixtureDispatchFailure::BeforeCommit),
        ("startupContext", FixtureDispatchFailure::ContextSync),
        ("providerAccepted", FixtureDispatchFailure::AfterCommit),
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn =
            ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
        turn.fixture_fail_once(kind, point).unwrap();
        await_interruption(&mut turn);
        if kind == "childInputWritten" {
            assert!(!turn.record().input_written);
        }
        if kind == "startupContext" {
            assert!(turn.record().input_written);
            assert_eq!(delivery(&f, &p).record.state, ContextDeliveryState::Queued);
        }
        let record = until(&mut turn, |record| record.terminal.is_some());
        assert!(record.input_written);
        assert!(record.stop_requested);
        assert_eq!(native_kinds(&f, "childInputWritten"), 1);
        assert_eq!(native_kinds(&f, "processTerminal"), 1);
        assert!(native_kinds(&f, "providerAccepted") <= 1);
        assert_ne!(delivery(&f, &p).record.state, ContextDeliveryState::Queued);
        assert!(delivery(&f, &p).recovery_required);
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
        if kind == "providerAccepted" {
            assert!(record.provider_accepted);
            assert_eq!(
                delivery(&f, &p).record.state,
                ContextDeliveryState::ProviderAccepted
            );
        }
    }
}

#[test]
fn helper_loss_without_terminal_marks_unknown_and_preserves_the_unresolved_reservation() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "lose-helper");
    // The explicitly synthetic native child kills only its own packaged helper,
    // then exits itself. This exercises actual EOF/helper loss without a terminal.
    let path = &command.arguments[0];
    let source = std::fs::read_to_string(path).unwrap();
    let trigger = "            if scenario == \"hang\":";
    assert_eq!(source.matches(trigger).count(), 1);
    std::fs::write(path, source.replace(trigger, "            if scenario == \"lose-helper\":\n                os.kill(os.getppid(), 9)\n                return\n            if scenario == \"hang\":")).unwrap();
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let dispatch = request.dispatch_id;
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    let record = until(&mut turn, |record| record.fault.is_some());
    assert!(record.terminal.is_none());
    assert!(record.stop_requested);
    assert_eq!(record.effects, "unknown");
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&dispatch].state,
        AdmissionState::Claimed
    );
    for _ in 0..3 {
        assert!(turn.tick().unwrap().terminal.is_none());
    }
    assert_eq!(std::fs::read_to_string(marker).unwrap().lines().count(), 1);
}

#[test]
fn exact_late_delivery_facts_after_unknown_do_not_restore_authority_and_reject_wrong_bindings() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = h.run(&workspace);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let frame = h.frame(&managed, &p, &request);
    let receipt = managed.admit(&f.session, &request, &frame).unwrap();
    managed
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| Ok(()))
        .unwrap();
    f.execution(ExecutionOperation::MarkUnknown {
        target: ActionTarget {
            run_id: p.subject.run_id(),
            action_id: p.subject.action_id(),
            writer_generation: p.subject.generation(),
            runner_instance: p.runner,
            dispatch_id: Some(request.dispatch_id),
        },
    });
    let before = delivery(&f, &p);
    let target = ContextDeliveryTarget {
        run_id: p.subject.run_id(),
        action_id: p.subject.action_id(),
        dispatch_id: request.dispatch_id,
        runner_instance: p.runner,
        writer_generation: p.subject.generation(),
        recipient_id: before.record.package.manifest.binding.recipient_id,
        manifest_hash: before.record.package.manifest.content_hash,
    };
    let context = ContextDeliveryService::new(&f.store);
    let other = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    for wrong_core in [false, true] {
        let mut wrong = target.clone();
        if !wrong_core {
            wrong.dispatch_id = Uuid::new_v4();
        }
        let observation = ContextDeliveryObservation::included(
            if wrong_core {
                &other.session
            } else {
                &f.session
            },
            wrong,
            std::str::from_utf8(&p.input).unwrap(),
            Uuid::new_v4(),
            1,
        );
        assert!(context
            .observe(
                &f.session,
                &ObserveContextCommand {
                    command_id: id(),
                    expected_revision: before.record.revision,
                    observation
                }
            )
            .is_err());
    }
    context
        .observe(
            &f.session,
            &ObserveContextCommand {
                command_id: id(),
                expected_revision: before.record.revision,
                observation: ContextDeliveryObservation::included(
                    &f.session,
                    target,
                    std::str::from_utf8(&p.input).unwrap(),
                    Uuid::new_v4(),
                    1,
                ),
            },
        )
        .unwrap();
    assert_eq!(
        delivery(&f, &p).record.state,
        ContextDeliveryState::Included
    );
    assert!(delivery(&f, &p).recovery_required);
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert!(managed
        .claimed_write_guard(&f.session, request.dispatch_id)
        .is_err());
}
