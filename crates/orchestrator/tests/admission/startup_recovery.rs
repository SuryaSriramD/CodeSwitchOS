//! Synthetic committed native journals; no native process/provider invocation.
use super::*;
use codeswitch_orchestrator::{
    native_dispatch::NativeDispatchRecord,
    startup_recovery::*,
    tool_approvals::{RequestValidity, ResponseState, ToolApprovalRecord, ToolApprovalSnapshot},
};
use codeswitch_runner::{RunnerBinding, RunnerScope};
use codeswitch_storage::NewEvent;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const RECOVERY: &str = "worker.startup.recovery.v1";

fn next(service: &StartupRecoveryService<'_>, session: &CoreSession) -> StartupRecoveryView {
    let view = service.status(session).unwrap();
    service
        .step(
            session,
            &RecoveryStepCommand {
                command_id: id(),
                expected_revision: view.revision,
            },
        )
        .unwrap()
}
fn finish(service: &StartupRecoveryService<'_>, session: &CoreSession) -> StartupRecoveryView {
    for _ in 0..200 {
        let view = next(service, session);
        if matches!(
            view.phase,
            RecoveryPhase::Complete | RecoveryPhase::NeedsAttention
        ) {
            return view;
        }
    }
    panic!("bounded fixture failed to complete");
}
// The two independent Stores must inspect their own source after peer writes.
// Preserve one exact saga command across an unavailable-current response; a
// retry can recover that original or observe a later peer checkpoint, never
// manufacture another identity for an uncertain transition.
fn finish_after_current_inspection(store: &Store, session: &CoreSession) -> StartupRecoveryView {
    let service = StartupRecoveryService::new(store);
    let mut original = None;
    for _ in 0..200 {
        if original.is_none() {
            let view = service.status(session).unwrap();
            original = Some(RecoveryStepCommand {
                command_id: id(),
                expected_revision: view.revision,
            });
        }
        provider_fixture::warm_store(store);
        match service.step(session, original.as_ref().unwrap()) {
            Ok(view) => {
                original = None;
                if matches!(
                    view.phase,
                    RecoveryPhase::Complete | RecoveryPhase::NeedsAttention
                ) {
                    return view;
                }
            }
            Err(Error::Persistence(error))
                if error
                    == codeswitch_storage::Error::RequestClaimArchiveUnavailable.to_string() => {}
            Err(error) => {
                panic!("original startup step failed after current inspection: {error:?}")
            }
        }
    }
    panic!("bounded fixture failed to complete with original current inspections");
}
fn restart(f: &Fixture) -> CoreSession {
    let authority = ExecutionAuthority::new(&f.store);
    authority
        .begin_core(&id(), authority.snapshot().unwrap().revision)
        .unwrap()
        .session
}
fn context(f: &Fixture, p: &Prepared) -> ContextDeliveryRecord {
    ContextDeliveryService::new(&f.store)
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap()
        .record
}

fn journal(f: &Fixture, p: &Prepared, padding: usize) -> Uuid {
    let request = f.request(p);
    let frame = f.frame(p, &request);
    let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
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
    let key = format!(
        "native.dispatch.v1.{}.{}",
        p.subject.run_id(),
        p.subject.action_id()
    );
    let observe = |record: &mut NativeDispatchRecord, kind: &str, payload: serde_json::Value| {
        let expected = record.revision;
        record.revision += 1;
        record.last_observation_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(kind, &payload, &*record)).unwrap())
        );
        // Explicit synthetic historical observations carry the exact project
        // metadata recipe; they mint no native owner, grant, or settled effect.
        f.store.commit_with_inventory(&key, expected, &format!("native-observation.{}.{}", request.dispatch_id, record.revision), &serde_json::to_value(&*record).unwrap(), &[NewEvent::new(f.project.to_string(), "nativeDispatchObserved", json!({"dispatchId":request.dispatch_id,"runId":p.subject.run_id(),"actionId":p.subject.action_id(),"revision":record.revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload}))], &[], &[], &codeswitch_storage::CommitInventory::project(&f.project.to_string(),1)).unwrap();
    };
    observe(&mut native, "dispatchPrepared", json!({}));
    for _ in 0..padding {
        observe(&mut native, "providerObserved", json!({"sourceSequence":2}));
    }
    native.input_written = true;
    observe(
        &mut native,
        "childInputWritten",
        json!({"wireDigest":frame.digest(),"bytes":frame.bytes().len(),"firstControlSequence":1,"lastControlSequence":1,"sourceSequence":3}),
    );
    native.provider_accepted = true;
    native.native_turn_id = Some("synthetic-accepted".into());
    observe(&mut native, "providerAccepted", json!({"sourceSequence":4}));
    request.dispatch_id
}

fn old_approval(f: &Fixture, dispatch: Uuid) -> String {
    let approval_id = Uuid::new_v4();
    let record = ToolApprovalRecord {
        id: approval_id,
        identity_digest: "a".repeat(64),
        request_digest: "b".repeat(64),
        item_digest: "c".repeat(64),
        native_identity_digest: "d".repeat(64),
        effect_digest: "e".repeat(64),
        review: json!({"command":"synthetic review is not exposed by recovery"}),
        deadline_ms: now() + 1000,
        validity: RequestValidity::Pending,
        decision: None,
        authorized_effect: None,
        ceiling_revision: None,
        user_scope: None,
        user_scope_command: None,
        response: ResponseState::Claimed,
        claim_id: Some(Uuid::new_v4()),
        wire_digest: Some("f".repeat(64)),
        written: None,
        native_resolved: false,
    };
    let snapshot = ToolApprovalSnapshot {
        revision: 1,
        last_command_digest: "a".repeat(64),
        attempt: f.admission().snapshot().unwrap().attempts[&dispatch].clone(),
        requests: {
            let mut resolved = record.clone();
            resolved.id = Uuid::new_v4();
            resolved.native_resolved = true;
            resolved.response = ResponseState::Written;
            BTreeMap::from([(approval_id, record), (resolved.id, resolved)])
        },
    };
    let key = format!("native.tool.requests.v1:{dispatch}");
    // This is an explicit old synthetic request snapshot, not a live callback.
    // Use the fixed one-event request recipe so recovery authenticates its
    // protected original and project without a permissive test-only reader.
    f.store
        .commit_with_inventory(
            &key,
            0,
            &id(),
            &serde_json::to_value(snapshot).unwrap(),
            &[NewEvent::new(
                f.project.to_string(),
                "toolResponseClaimed",
                json!({"dispatchId":dispatch,"revision":1}),
            )],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 1),
        )
        .unwrap();
    key
}

#[test]
fn empty_startup_is_bounded_idempotent_and_delayed_receipts_refresh_current_view() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let service = StartupRecoveryService::new(&f.store);
    let command = RecoveryStepCommand {
        command_id: id(),
        expected_revision: 0,
    };
    assert_eq!(service.status(&f.session).unwrap().revision, 0);
    assert_eq!(
        service.step(&f.session, &command).unwrap().phase,
        RecoveryPhase::RecoveringContext
    );
    assert_eq!(
        next(&service, &f.session).phase,
        RecoveryPhase::RecoveringWorkerHistory
    );
    let done = finish(&service, &f.session);
    assert_eq!(done.phase, RecoveryPhase::Complete);
    assert!(!done.execution_available);
    assert_eq!(service.step(&f.session, &command).unwrap(), done);
    let changed = RecoveryStepCommand {
        expected_revision: 1,
        ..command
    };
    assert!(service.step(&f.session, &changed).is_err());
    let session = restart(&f);
    assert!(service.status(&f.session).is_err());
    assert_eq!(
        service.status(&session).unwrap().phase,
        RecoveryPhase::InterruptingApprovals
    );
    assert_eq!(finish(&service, &session).phase, RecoveryPhase::Complete);
}

#[test]
fn interrupt_approvals_before_context_then_recover_child_commit_without_scheduler_ack() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    let dispatch = journal(&f, &p, 0);
    let approval_key = old_approval(&f, dispatch);
    let session = restart(&f);
    let authority_before =
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap();
    let admission_before = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
    let service = StartupRecoveryService::new(&f.store);
    next(&service, &session); // persist the exact approval interruption work
    assert!(context(&f, &p).native_reconciliation.is_none());
    let approval_view = next(&service, &session);
    assert_eq!(approval_view.interrupted_approvals, 1);
    let approvals: ToolApprovalSnapshot = serde_json::from_value(
        f.store
            .load_projection(&approval_key)
            .unwrap()
            .unwrap()
            .value,
    )
    .unwrap();
    assert!(approvals
        .requests
        .values()
        .all(|r| r.validity == RequestValidity::Interrupted));
    assert_eq!(
        approvals
            .requests
            .values()
            .filter(|r| r.response == ResponseState::Uncertain)
            .count(),
        1
    );
    assert_eq!(
        approvals
            .requests
            .values()
            .filter(|r| r.response == ResponseState::Written)
            .count(),
        1
    );
    next(&service, &session); // finish approval scan
    let staged = next(&service, &session); // save context command before applying it
    assert_eq!(staged.phase, RecoveryPhase::RecoveringContext);
    let stored = f.store.load_projection(RECOVERY).unwrap().unwrap().value;
    let pending = &stored["pending"];
    let command = ReconcileNativeContextCommand {
        command_id: pending["command_id"].as_str().unwrap().into(),
        expected_revision: pending["revision"].as_u64().unwrap(),
        run_id: p.subject.run_id(),
        action_id: p.subject.action_id(),
        max_observations: 128,
    };
    ContextDeliveryService::new(&f.store)
        .reconcile_native_history(&session, &command)
        .unwrap();
    let committed_revision = context(&f, &p).revision;
    // Simulate loss of the owner between child acknowledgment and cursor commit.
    let reopened = Store::open(f.path(), &KEY).unwrap();
    let done = finish(&StartupRecoveryService::new(&reopened), &session);
    assert_eq!(done.phase, RecoveryPhase::Complete);
    assert_eq!(done.reconciled_deliveries, 1);
    assert_eq!(context(&f, &p).revision, committed_revision);
    assert_eq!(context(&f, &p).evidence.len(), 2);
    assert_eq!(
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap(),
        authority_before
    );
    // The restarted owner wrote through another connection. Only the final
    // positive metadata read is refreshed; original ACK recovery above stays
    // first and all admission counters must remain byte-identical.
    assert!(f.admission().snapshot().is_err());
    provider_fixture::warm_store(&f.store);
    assert_eq!(
        serde_json::to_value(f.admission().snapshot().unwrap()).unwrap(),
        admission_before
    );
    let public = serde_json::to_string(&done).unwrap();
    assert!(
        !public.contains("synthetic review")
            && !public.contains("command_id")
            && !public.contains("canonicalPath")
    );
}

#[test]
fn second_core_resumes_native_page_after_ack_gap_without_rescanning_original_receipts() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    journal(&f, &p, 128);
    let session = restart(&f);
    let service = StartupRecoveryService::new(&f.store);
    next(&service, &session); // approvals scan
    next(&service, &session); // stage page
    let stored = f.store.load_projection(RECOVERY).unwrap().unwrap().value;
    let pending = &stored["pending"];
    ContextDeliveryService::new(&f.store)
        .reconcile_native_history(
            &session,
            &ReconcileNativeContextCommand {
                command_id: pending["command_id"].as_str().unwrap().into(),
                expected_revision: pending["revision"].as_u64().unwrap(),
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                max_observations: 128,
            },
        )
        .unwrap();
    assert_eq!(
        context(&f, &p)
            .native_reconciliation
            .unwrap()
            .scanned_revision,
        128
    );
    let newer = restart(&f);
    assert!(service
        .step(
            &session,
            &RecoveryStepCommand {
                command_id: id(),
                expected_revision: service.status(&newer).unwrap().revision
            }
        )
        .is_err());
    let done = finish(&service, &newer);
    assert_eq!(done.phase, RecoveryPhase::Complete);
    let record = context(&f, &p);
    assert!(record.native_reconciliation.unwrap().complete());
    assert_eq!(record.evidence.len(), 2);
    assert_eq!(record.state, ContextDeliveryState::ProviderAccepted);
}

#[test]
fn bounded_issue_samples_do_not_stop_later_valid_records() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    journal(&f, &p, 0);
    for _ in 0..35 {
        let key = format!("context.startup.v1:{}:{}", Uuid::new_v4(), Uuid::new_v4());
        f.store
            .commit(
                &key,
                0,
                &id(),
                &json!({"untrusted":"not copied into a recovery summary"}),
                &[],
            )
            .unwrap();
    }
    let session = restart(&f);
    let done = finish(&StartupRecoveryService::new(&f.store), &session);
    assert_eq!(done.phase, RecoveryPhase::NeedsAttention);
    assert_eq!(done.unresolved_records, 35);
    assert_eq!(done.issues.len(), 32);
    assert!(done.issues_truncated);
    assert_eq!(done.reconciled_deliveries, 1);
    assert!(context(&f, &p).native_reconciliation.unwrap().complete());
}

#[test]
fn separate_store_owners_converge_without_duplicate_historical_facts() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    journal(&f, &p, 0);
    let session = restart(&f);
    let stores = (0..2)
        .map(|_| Store::open(f.path(), &KEY).unwrap())
        .collect::<Vec<_>>();
    std::thread::scope(|scope| {
        let threads = stores
            .iter()
            .map(|store| {
                let session = &session;
                scope.spawn(move || finish_after_current_inspection(store, session))
            })
            .collect::<Vec<_>>();
        for thread in threads {
            assert_eq!(thread.join().unwrap().phase, RecoveryPhase::Complete);
        }
    });
    let record = context(&f, &p);
    assert_eq!(record.evidence.len(), 2);
    assert_eq!(record.revision, 2);
}

#[test]
fn retained_page_receipt_follows_a_concurrent_later_checkpoint_instead_of_livelocking() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    journal(&f, &p, 128);
    let session = restart(&f);
    let service = StartupRecoveryService::new(&f.store);
    next(&service, &session);
    next(&service, &session);
    let stored = f.store.load_projection(RECOVERY).unwrap().unwrap().value;
    let pending = &stored["pending"];
    let delivery = ContextDeliveryService::new(&f.store);
    let first = delivery
        .reconcile_native_history(
            &session,
            &ReconcileNativeContextCommand {
                command_id: pending["command_id"].as_str().unwrap().into(),
                expected_revision: pending["revision"].as_u64().unwrap(),
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                max_observations: 128,
            },
        )
        .unwrap();
    let second = delivery
        .reconcile_native_history(
            &session,
            &ReconcileNativeContextCommand {
                command_id: id(),
                expected_revision: first.record.revision,
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                max_observations: 128,
            },
        )
        .unwrap();
    assert!(second
        .record
        .native_reconciliation
        .as_ref()
        .unwrap()
        .complete());
    let done = finish(&service, &session);
    assert_eq!(done.phase, RecoveryPhase::Complete);
    assert_eq!(done.reconciled_deliveries, 1);
    assert_eq!(context(&f, &p).revision, second.record.revision);
    assert_eq!(context(&f, &p).evidence.len(), 2);
}

#[test]
fn completed_context_checkpoint_corruption_is_an_issue_not_completed_or_retry_forever() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let p = f.worker(0);
    journal(&f, &p, 0);
    let session = restart(&f);
    ContextDeliveryService::new(&f.store)
        .reconcile_native_history(
            &session,
            &ReconcileNativeContextCommand {
                command_id: id(),
                expected_revision: context(&f, &p).revision,
                run_id: p.subject.run_id(),
                action_id: p.subject.action_id(),
                max_observations: 128,
            },
        )
        .unwrap();
    let key = format!(
        "context.startup.v1:{}:{}",
        p.subject.run_id(),
        p.subject.action_id()
    );
    let mut projection = f.store.load_projection(&key).unwrap().unwrap();
    projection.value["record"]["revision"] = json!(projection.revision + 1);
    f.store
        .commit(&key, projection.revision, &id(), &projection.value, &[])
        .unwrap();
    let done = finish(&StartupRecoveryService::new(&f.store), &session);
    assert_eq!(done.phase, RecoveryPhase::NeedsAttention);
    assert_eq!(done.unresolved_records, 1);
    assert_eq!(done.reconciled_deliveries, 0);
    assert_eq!(done.issues[0].code, RecoveryIssueCode::InvalidEvidence);
}

#[test]
fn altered_scheduler_cursor_cannot_claim_completion_without_original_receipt() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 1);
    let service = StartupRecoveryService::new(&f.store);
    next(&service, &f.session);
    let mut current = f.store.load_projection(RECOVERY).unwrap().unwrap();
    current.value["view"]["revision"] = json!(current.revision + 1);
    current.value["view"]["phase"] = json!("complete");
    f.store
        .commit(RECOVERY, current.revision, &id(), &current.value, &[])
        .unwrap();
    assert!(service.status(&f.session).is_err());
}
