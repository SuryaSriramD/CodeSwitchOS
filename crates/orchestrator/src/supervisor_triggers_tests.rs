//! Synthetic native evidence and protocol fixtures; no provider is launched.
use super::*;
use crate::{
    admission::{AdmissionService, AdmissionSetting},
    execution::{ExecutionCommand, ExecutionOperation, ObservedOutcome},
    plans::PlanOperation,
    supervisor_instructions::{
        tests::{context_options, Fixture, Prepared},
        SupervisorDecisionKind,
    },
};
use codeswitch_providers::{session::OutboundFrame, ChargeExposure, ProviderKind, TurnStatus};
use std::sync::{Arc, Barrier};

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn recipient(f: &Fixture) -> InboxRecipient {
    TeamInboxService::new(&f.store)
        .recipients(&f.session, f.team)
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
}
fn request(f: &Fixture) -> CoalesceSupervisorTriggers {
    let recipient = recipient(f);
    CoalesceSupervisorTriggers {
        command_id: id(),
        expected_revision: SupervisorTriggerService::new(&f.store)
            .progress(&recipient)
            .unwrap()
            .revision,
        expected_team_revision: f.approved().revision,
        recipient,
        max_scan: 64,
    }
}
fn source(kind: &str) -> (String, serde_json::Value) {
    (
        kind.into(),
        serde_json::json!({"diagnostic":"SYNTHETIC-PRIVATE-EVIDENCE"}),
    )
}
fn observed(body: EventBody) -> (String, serde_json::Value) {
    (
        "providerObserved".into(),
        serde_json::json!({"sourceSequence":1,"observation":NormalizedEvent { provider:ProviderKind::Codex,native_session_id:Some("synthetic-session".into()),native_turn_id:Some("synthetic-turn".into()),native_item_id:None,native_event_id:None,parent_tool_use_id:None,coverage:"synthetic bounded observation".into(),body }}),
    )
}
fn fixture(exposure: ChargeExposure) -> Fixture {
    let f = Fixture::new(exposure, 4);
    f.approved();
    TeamInboxService::new(&f.store)
        .reconcile(
            &f.session,
            &crate::team_inbox::ReconcileTeamInboxRequest {
                team_id: f.team,
                max_events: 16,
            },
        )
        .unwrap();
    assert_eq!(
        TeamInboxService::new(&f.store)
            .context_queued(&recipient(&f))
            .unwrap(),
        1
    );
    f
}
fn assert_new_supervisor_blocked(f: &Fixture, prepared: &Prepared) {
    let authority = ExecutionAuthority::new(&f.store);
    let snapshot = authority.snapshot().unwrap();
    let mut bindings = snapshot.supervisor_runs[&prepared.subject.run_id()]
        .bindings
        .clone();
    bindings.runner_instance = Uuid::new_v4();
    assert!(authority
        .execute(
            &f.session,
            &ExecutionCommand {
                command_id: id(),
                expected_revision: snapshot.revision,
                operation: ExecutionOperation::RegisterSupervisor {
                    run_id: Uuid::new_v4(),
                    bindings
                },
            }
        )
        .is_err());
}
fn setup(count: usize) -> (Fixture, SupervisorTriggerRecord) {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    f.add_observations(
        &(0..count)
            .map(|_| source("requestFailed"))
            .collect::<Vec<_>>(),
    );
    let trigger = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap()
        .created
        .unwrap();
    (f, trigger)
}
fn prepare(f: &Fixture, sequences: &[u64]) -> (Prepared, AdmitRequest, OutboundFrame) {
    let prepared = f.supervisor_selection(Some(sequences));
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    (prepared, request, frame)
}
fn finish(
    f: &Fixture,
    prepared: Prepared,
    request: AdmitRequest,
    frame: &OutboundFrame,
    receipt: crate::admission::AdmissionReceipt,
    outcome: ObservedOutcome,
) -> (
    Prepared,
    crate::supervisor_instructions::RecordSupervisorDecisionCommand,
) {
    f.admission()
        .submit_once(&f.session, receipt.permit.unwrap(), frame, |bytes| {
            assert_eq!(bytes, frame.bytes());
            Ok(())
        })
        .unwrap();
    f.complete_review(prepared, request, receipt.record, true, Some(outcome))
}

#[test]
fn coalescing_uses_structured_sources_only_and_never_consumes_decisions_or_admission() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    f.add_observations(&[
        source("processStarted"),
        observed(EventBody::MessageCompleted {
            text: "BLOCKED: question? dependency ready, checks passed, completed!".into(),
        }),
        observed(EventBody::PermissionDenied {
            operation: Some("untrusted tool".into()),
        }),
        observed(EventBody::TurnCompleted {
            status: TurnStatus::Completed,
            input_tokens: None,
            output_tokens: None,
        }),
        source("processTerminal"),
        source("approvalBlocked"),
        source("requestFailed"),
        // Unsupported notifications alone do not prove a blocked runtime.
        source("unsupportedNativeEvent"),
    ]);
    let admission = value(&f.admission().snapshot().unwrap()).unwrap();
    let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let req = request(&f);
    let result = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &req)
        .unwrap();
    let created = result.created.unwrap();
    assert_scan_owned(&f.store, &req, &created);

    assert_eq!(
        created
            .evidence
            .iter()
            .map(|e| e.sequence)
            .collect::<Vec<_>>(),
        vec![4, 5, 6, 7, 8]
    );
    assert_eq!(result.progress.scanned_through, 9);
    assert_eq!(created.coverage, INPUT_COVERAGE);
    assert!(created.coverage.contains("No answer or resume is provided"));
    assert!(!serde_json::to_string(&created)
        .unwrap()
        .contains("SYNTHETIC-PRIVATE-EVIDENCE"));
    assert_eq!(
        value(&f.admission().snapshot().unwrap()).unwrap(),
        admission
    );
    assert_eq!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap(),
        execution
    );
    assert_eq!(
        f.instruction_service()
            .progress(&req.recipient)
            .unwrap()
            .revision,
        0
    );
    assert!(
        SupervisorTriggerService::new(&f.store)
            .coalesce(&f.session, &req)
            .unwrap()
            .duplicate
    );
    let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
    let idle = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap();
    assert!(idle.created.is_none());
    assert_eq!(
        f.store
            .replay(&f.project.to_string(), 0, 1000)
            .unwrap()
            .len(),
        events.len()
    );
}

#[test]
fn bounded_batches_and_concurrent_duplicate_pollers_have_one_membership_per_source() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    f.add_observations(&(0..35).map(|_| source("requestFailed")).collect::<Vec<_>>());
    let req = request(&f);
    let gate = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let mut threads = vec![];
        for _ in 0..2 {
            let path = f.path();
            let request = req.clone();
            let gate = Arc::clone(&gate);
            let session = &f.session;
            threads.push(scope.spawn(move || {
                let store = Store::open(path, &[97; 32]).unwrap();
                gate.wait();
                SupervisorTriggerService::new(&store).coalesce(session, &request)
            }));
        }
        threads
            .into_iter()
            .map(|t| t.join().unwrap().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results[0].created, results[1].created);
    assert_eq!(results.iter().filter(|r| !r.duplicate).count(), 1);
    assert_eq!(results[0].created.as_ref().unwrap().evidence.len(), 16);
    for _ in 0..2 {
        SupervisorTriggerService::new(&f.store)
            .coalesce(&f.session, &request(&f))
            .unwrap();
    }
    let service = SupervisorTriggerService::new(&f.store);
    let page = service.list(&req.recipient, 0, 16).unwrap();
    assert_eq!(
        page.entries
            .iter()
            .map(|v| v.trigger.evidence.len())
            .collect::<Vec<_>>(),
        vec![16, 16, 3]
    );
    let all = page
        .entries
        .iter()
        .flat_map(|v| v.trigger.evidence.iter().map(|e| e.sequence))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(all.len(), 35);
    assert_eq!(page.registered_through, 3);
    assert!(service.list(&req.recipient, 0, 17).is_err());
}

#[test]
fn scan_bound_advances_past_ineligible_events_without_inference() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    let mut events = (0..70)
        .map(|_| source("processStarted"))
        .collect::<Vec<_>>();
    events.push(source("requestFailed"));
    f.add_observations(&events);
    let first = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap();
    assert_eq!(first.progress.scanned_through, 64);
    assert!(first.created.is_none());
    assert!(first.progress.has_more);
    let next = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap();
    assert_eq!(next.created.unwrap().evidence[0].sequence, 72);
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
}

#[test]
fn admission_and_trigger_companions_commit_atomically_and_lost_reply_never_remints_permit() {
    let (f, trigger) = setup(2);
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let before_events = f
        .store
        .replay(&f.project.to_string(), 0, 1000)
        .unwrap()
        .len();
    LOSE_REPLY.with(|c| c.set(true));
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    assert!(receipt.duplicate);
    assert!(receipt.permit.is_none());
    let attempt = service.attempt(&trigger.trigger_id, 1).unwrap().unwrap();
    assert_eq!(
        value(&attempt.admitted).unwrap(),
        value(&receipt.record).unwrap()
    );
    assert_eq!(attempt.binding.selected_sequences, vec![2]);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    assert_eq!(f.action(&prepared).dispatch_id, Some(request.dispatch_id));
    assert_eq!(
        service
            .view(&trigger.trigger_id)
            .unwrap()
            .unwrap()
            .unresolved_sequences,
        vec![2, 3]
    );
    assert_eq!(
        f.store
            .replay(&f.project.to_string(), 0, 1000)
            .unwrap()
            .len(),
        before_events + 1
    );
    let repeated = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    assert!(repeated.duplicate);
    assert!(repeated.permit.is_none());
    assert!(f.admission().admit(&f.session, &request, &frame).is_err());
    assert!(service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id()
        )
        .is_err());
}

#[test]
fn companion_collision_rolls_back_admission_execution_and_head() {
    let (f, trigger) = setup(1);
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let before_admission = value(&f.admission().snapshot().unwrap()).unwrap();
    let before_execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let collision = attempt_key(&trigger.trigger_id, 1);
    BEFORE_COMMIT.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |store| {
            store
                .commit(
                    &collision,
                    0,
                    "injected-companion-collision",
                    &serde_json::json!({"injected":true}),
                    &[],
                )
                .unwrap();
        }))
    });
    assert!(f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .is_err());
    assert_eq!(
        value(&f.admission().snapshot().unwrap()).unwrap(),
        before_admission
    );
    assert_eq!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap(),
        before_execution
    );
    assert!(f
        .store
        .load_projection(&attempt_head_key(&trigger.trigger_id))
        .unwrap()
        .is_none());
    assert!(f
        .store
        .load_command_evidence(admission::KEY, &request.command_id)
        .unwrap()
        .is_none());
}

#[test]
fn competing_trigger_selections_cannot_create_two_active_team_reviews() {
    let (f, first) = setup(17);
    let second = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap()
        .created
        .unwrap();
    let service = SupervisorTriggerService::new(&f.store);
    let (a, request_a, frame_a) = prepare(&f, &[2]);
    let selected_a = service
        .select_review(
            &f.session,
            &first.trigger_id,
            a.subject.run_id(),
            a.subject.action_id(),
        )
        .unwrap();
    // A second batch cannot borrow the first batch's sealed evidence.
    assert!(service
        .select_review(
            &f.session,
            &second.trigger_id,
            a.subject.run_id(),
            a.subject.action_id()
        )
        .is_err());
    let admitted = f
        .admission()
        .admit_triggered_review(&f.session, &request_a, &frame_a, &selected_a)
        .unwrap();
    assert!(admitted.permit.is_some());
    assert_new_supervisor_blocked(&f, &a);
    assert!(service
        .latest_attempt(&second.trigger_id)
        .unwrap()
        .is_none());
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn partial_decision_leaves_other_members_pending_for_explicit_fresh_attempt() {
    let (f, trigger) = setup(2);
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    let (prepared, mut command) = finish(
        &f,
        prepared,
        request,
        &frame,
        receipt,
        ObservedOutcome::Succeeded,
    );
    command.kind = SupervisorDecisionKind::NoChange;
    command.instructions.clear();
    f.instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert_eq!(
        service
            .view(&trigger.trigger_id)
            .unwrap()
            .unwrap()
            .unresolved_sequences,
        vec![3]
    );
    assert_new_supervisor_blocked(&f, &prepared);
    f.close_review(&prepared);
    let (fresh, request, frame) = prepare(&f, &[3]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            fresh.subject.run_id(),
            fresh.subject.action_id(),
        )
        .unwrap();
    let mut request = request;
    request.expected_revision = f.revision();
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    assert_eq!(
        receipt.record.supervisor_trigger.as_ref().unwrap().attempt,
        2
    );
    assert_ne!(receipt.record.subject.run_id(), prepared.subject.run_id());
    assert_ne!(
        receipt.record.subject.action_id(),
        prepared.subject.action_id()
    );
    let (fresh, mut command) = finish(
        &f,
        fresh,
        request,
        &frame,
        receipt,
        ObservedOutcome::Succeeded,
    );
    command.kind = SupervisorDecisionKind::NoChange;
    command.instructions.clear();
    f.instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert!(service
        .view(&trigger.trigger_id)
        .unwrap()
        .unwrap()
        .unresolved_sequences
        .is_empty());
    f.close_review(&fresh);
}

#[test]
fn failed_accepted_attempt_retains_evidence_and_retry_requires_new_run_and_directed_ack() {
    let f = fixture(ChargeExposure::Unknown);
    f.add_observations(&[source("requestFailed")]);
    let trigger = SupervisorTriggerService::new(&f.store)
        .coalesce(&f.session, &request(&f))
        .unwrap()
        .created
        .unwrap();
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, mut request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    assert!(f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .is_err());
    assert!(service
        .latest_attempt(&trigger.trigger_id)
        .unwrap()
        .is_none());
    let old_ack = f.acknowledge(&prepared, &mut request, &frame);
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    let (prepared, failed) = finish(
        &f,
        prepared,
        request,
        &frame,
        receipt,
        ObservedOutcome::Failed,
    );
    assert!(f
        .instruction_service()
        .record_decision(&f.session, &failed)
        .is_err());
    TeamContextService::new(&f.store)
        .reconcile_delivery(
            &f.session,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    assert_eq!(
        service
            .view(&trigger.trigger_id)
            .unwrap()
            .unwrap()
            .unresolved_sequences,
        vec![2]
    );
    assert_new_supervisor_blocked(&f, &prepared);
    f.close_review(&prepared);
    let (fresh, mut request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            fresh.subject.run_id(),
            fresh.subject.action_id(),
        )
        .unwrap();
    request.expected_revision = f.revision();
    request.acknowledgment_id = Some(old_ack.id);
    assert!(f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .is_err());
    assert!(service.attempt(&trigger.trigger_id, 2).unwrap().is_none());
    let new_ack = f.acknowledge(&fresh, &mut request, &frame);
    assert_ne!(old_ack.id, new_ack.id);
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    assert!(receipt.permit.is_some());
    assert_eq!(receipt.record.acknowledged_by, Some(new_ack.id));
}

#[test]
fn omitted_or_foreign_subset_cannot_become_a_trigger_selection() {
    let (f, trigger) = setup(2);
    let service = SupervisorTriggerService::new(&f.store);
    let (queue, input) = f.fresh_review_request();
    let entry = TeamInboxService::new(&f.store)
        .context_entry(&trigger.recipient, 2)
        .unwrap();
    let mut options = context_options();
    options
        .excluded_event_ids
        .insert(entry.update.source.event_id.to_string());
    f.instruction_service()
        .compile_pending_review(&f.session, &queue, input, &options, &[2, 3])
        .unwrap();
    assert!(service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            queue.run_id,
            queue.action_id
        )
        .is_err());
    let (f, trigger) = setup(2);
    let service = SupervisorTriggerService::new(&f.store);
    let prepared = f.supervisor_selection(Some(&[1]));
    assert!(service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id()
        )
        .is_err());
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
}

#[test]
fn plan_account_policy_profile_core_and_store_changes_block_admission_without_trigger_claim() {
    for change in 0..6 {
        let (f, trigger) = setup(1);
        let service = SupervisorTriggerService::new(&f.store);
        let (prepared, mut request, frame) = prepare(&f, &[2]);
        let selected = service
            .select_review(
                &f.session,
                &trigger.trigger_id,
                prepared.subject.run_id(),
                prepared.subject.action_id(),
            )
            .unwrap();
        match change {
            0 => {
                let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                policy.revision += 1;
                f.setting(AdmissionSetting::SetProjectPolicy(policy));
                request.expected_revision = f.revision();
            }
            1 => f.disconnect(),
            2 => {
                f.plan(PlanOperation::Stop);
            }
            3 => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: prepared.profile_id,
                });
                request.expected_revision = f.revision();
            }
            4 => {
                ExecutionAuthority::new(&f.store)
                    .begin_core(
                        &id(),
                        ExecutionAuthority::new(&f.store)
                            .snapshot()
                            .unwrap()
                            .revision,
                    )
                    .unwrap();
            }
            5 => {
                let store = Store::open(f.path(), &[97; 32]).unwrap();
                assert!(AdmissionService::new(&store)
                    .admit_triggered_review(&f.session, &request, &frame, &selected)
                    .is_err());
                continue;
            }
            _ => unreachable!(),
        }
        assert!(f
            .admission()
            .admit_triggered_review(&f.session, &request, &frame, &selected)
            .is_err());
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        assert!(service
            .latest_attempt(&trigger.trigger_id)
            .unwrap()
            .is_none());
    }
}

#[test]
fn current_core_change_at_atomic_commit_blocks_both_reservations() {
    let (f, trigger) = setup(1);
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    BEFORE_COMMIT.with(|h| {
        *h.borrow_mut() = Some(Box::new(|store| {
            let authority = ExecutionAuthority::new(store);
            authority
                .begin_core(&id(), authority.snapshot().unwrap().revision)
                .unwrap();
        }))
    });
    assert!(f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .is_err());
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    assert!(service
        .latest_attempt(&trigger.trigger_id)
        .unwrap()
        .is_none());
}

#[test]
fn tampered_trigger_companion_or_removed_binding_cannot_claim_transport() {
    for tamper in 0..3 {
        let (f, trigger) = setup(1);
        let service = SupervisorTriggerService::new(&f.store);
        let (prepared, request, frame) = prepare(&f, &[2]);
        let selected = service
            .select_review(
                &f.session,
                &trigger.trigger_id,
                prepared.subject.run_id(),
                prepared.subject.action_id(),
            )
            .unwrap();
        let receipt = f
            .admission()
            .admit_triggered_review(&f.session, &request, &frame, &selected)
            .unwrap();
        match tamper {
            0 => {
                let key = attempt_key(&trigger.trigger_id, 1);
                let mut saved = f.store.load_projection(&key).unwrap().unwrap();
                saved.value["binding"]["selectedSequences"] = serde_json::json!([3]);
                f.store
                    .commit(&key, saved.revision, &id(), &saved.value, &[])
                    .unwrap();
            }
            1 => {
                let mut saved = f.store.load_projection(admission::KEY).unwrap().unwrap();
                saved.value["attempts"][request.dispatch_id.to_string()]
                    .as_object_mut()
                    .unwrap()
                    .remove("supervisorTrigger");
                saved.value["revision"] = serde_json::json!(saved.revision + 1);
                f.store
                    .commit(admission::KEY, saved.revision, &id(), &saved.value, &[])
                    .unwrap();
            }
            2 => {
                let key = trigger_key(&trigger.trigger_id);
                let mut saved = f.store.load_projection(&key).unwrap().unwrap();
                saved.value["evidence"][0]["reason"] = serde_json::json!("turnCompletionReported");
                f.store
                    .commit(&key, saved.revision, &id(), &saved.value, &[])
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let mut called = false;
        assert!(f
            .admission()
            .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| {
                called = true;
                Ok(())
            })
            .is_err());
        assert!(!called);
    }
}

#[test]
fn encrypted_reopen_preserves_attempt_history_without_resending_or_restoring_selection() {
    let (f, trigger) = setup(1);
    let service = SupervisorTriggerService::new(&f.store);
    let (prepared, request, frame) = prepare(&f, &[2]);
    let selected = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selected)
        .unwrap();
    let reopened = Store::open(f.path(), &[97; 32]).unwrap();
    let execution = ExecutionAuthority::new(&reopened);
    let new_core = execution
        .begin_core(&id(), execution.snapshot().unwrap().revision)
        .unwrap()
        .session;
    // Cold current proof belongs to this database connection. Inspection does
    // not reconstruct the old review selection, permit or live owner.
    {
        let gate = reopened.dispatch_guard().unwrap();
        let mut current = reopened
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                codeswitch_storage::NativeNamespaceSelection::Admission,
            )
            .unwrap()
            .unwrap();
        for _ in 0..4096 {
            if current.progress().complete {
                break;
            }
            reopened
                .advance_native_namespace_current_with_dispatch(&gate, &mut current)
                .unwrap();
        }
        assert!(current.progress().complete);
    }
    let view = SupervisorTriggerService::new(&reopened)
        .view(&trigger.trigger_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.unresolved_sequences, vec![2]);
    assert_eq!(
        view.latest_attempt.unwrap().admitted.dispatch_id,
        receipt.record.dispatch_id
    );
    assert!(AdmissionService::new(&reopened)
        .admit_triggered_review(&new_core, &request, &frame, &selected)
        .is_err());
    let mut called = false;
    assert!(AdmissionService::new(&reopened)
        .submit_once(&new_core, receipt.permit.unwrap(), &frame, |_| {
            called = true;
            Ok(())
        })
        .is_err());
    assert!(!called);
    assert!(SupervisorTriggerService::new(&reopened)
        .select_review(
            &new_core,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id()
        )
        .is_err());
    assert_eq!(
        AdmissionService::new(&reopened)
            .snapshot()
            .unwrap()
            .attempts
            .len(),
        1
    );
}

#[test]
fn manual_admission_keeps_legacy_serialization_and_does_not_claim_a_trigger() {
    let (f, trigger) = setup(1);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let receipt = f.admission().admit(&f.session, &request, &frame).unwrap();
    assert!(value(&receipt.record)
        .unwrap()
        .get("supervisorTrigger")
        .is_none());
    assert!(SupervisorTriggerService::new(&f.store)
        .latest_attempt(&trigger.trigger_id)
        .unwrap()
        .is_none());
    let repeated = f.admission().admit(&f.session, &request, &frame).unwrap();
    assert!(repeated.duplicate);
    assert!(repeated.permit.is_none());
    assert!(receipt.permit.is_some());
}

#[test]
fn authenticated_decision_prefix_revision_change_fences_unsent_transport() {
    let (f, _) = setup(66);
    let service = SupervisorTriggerService::new(&f.store);
    while service.progress(&recipient(&f)).unwrap().has_more {
        service.coalesce(&f.session, &request(&f)).unwrap();
    }
    let trigger = service
        .list(&recipient(&f), 0, 16)
        .unwrap()
        .entries
        .pop()
        .unwrap()
        .trigger;
    // Leave sequence 1 undecided, so authentic later decisions cannot advance
    // the contiguous prefix until that gap is explicitly reviewed.
    for chunk in (2..=66).collect::<Vec<_>>().chunks(16) {
        let (prepared, mut command) =
            f.review_selection(true, true, Some(ObservedOutcome::Succeeded), Some(chunk));
        command.kind = SupervisorDecisionKind::NoChange;
        command.instructions.clear();
        let receipt = f
            .instruction_service()
            .record_decision(&f.session, &command)
            .unwrap();
        assert_eq!(receipt.record.progress.decided_through, 0);
        f.close_review(&prepared);
    }
    let (prepared, mut command) =
        f.review_selection(true, true, Some(ObservedOutcome::Succeeded), Some(&[1]));
    command.kind = SupervisorDecisionKind::NoChange;
    command.instructions.clear();
    let decision = f
        .instruction_service()
        .record_decision(&f.session, &command)
        .unwrap();
    assert_eq!(decision.record.progress.decided_through, 64);
    assert!(decision.record.progress.has_more);
    f.close_review(&prepared);
    let (prepared, request, frame) = prepare(&f, &[67]);
    let selection = service
        .select_review(
            &f.session,
            &trigger.trigger_id,
            prepared.subject.run_id(),
            prepared.subject.action_id(),
        )
        .unwrap();
    let receipt = f
        .admission()
        .admit_triggered_review(&f.session, &request, &frame, &selection)
        .unwrap();
    // Bookkeeping is a real same-core decision revision change and needs no
    // second active supervisor or additional inference.
    let progress = f
        .instruction_service()
        .reconcile_progress(
            &f.session,
            &trigger.recipient,
            decision.record.progress.revision,
        )
        .unwrap();
    assert_eq!(progress.decided_through, 66);
    let mut called = false;
    assert!(f
        .admission()
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| {
            called = true;
            Ok(())
        })
        .is_err());
    assert!(!called);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
    assert_eq!(
        service
            .view(&trigger.trigger_id)
            .unwrap()
            .unwrap()
            .unresolved_sequences,
        vec![67]
    );
    assert_eq!(f.action(&prepared).state, ExecutionActionState::Dispatched);
}

// Actual old producer fixture: absent marker, legacy classifier and exact old
// coverage. Scope restores prior mode on panic; production cannot select it.
thread_local! { static LEGACY_CLASSIFIER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub(super) fn legacy_classifier() -> bool {
    LEGACY_CLASSIFIER.get()
}
pub(crate) fn with_legacy_classifier<T>(f: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            LEGACY_CLASSIFIER.set(self.0);
        }
    }
    let _reset = Reset(LEGACY_CLASSIFIER.replace(true));
    f()
}

thread_local! {
    static SCAN_COMMIT_FAULT: std::cell::Cell<Option<codeswitch_storage::CommitBoundary>> = const { std::cell::Cell::new(None) };
}
pub(super) fn scan_commit_boundary(
    boundary: codeswitch_storage::CommitBoundary,
) -> codeswitch_storage::Result<()> {
    if SCAN_COMMIT_FAULT.get() == Some(boundary) {
        SCAN_COMMIT_FAULT.set(None);
        return Err(std::io::Error::other("synthetic scan commit boundary").into());
    }
    Ok(())
}
pub(crate) fn with_scan_commit_fault<T>(
    boundary: codeswitch_storage::CommitBoundary,
    f: impl FnOnce() -> T,
) -> T {
    struct Reset(Option<codeswitch_storage::CommitBoundary>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SCAN_COMMIT_FAULT.set(self.0);
        }
    }
    let _reset = Reset(SCAN_COMMIT_FAULT.replace(Some(boundary)));
    f()
}

#[test]
fn legacy_native_trigger_and_original_scan_receipt_survive_dependency_classifier_upgrade() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    f.add_observations(&[source("requestFailed")]);
    let req = request(&f);
    let service = SupervisorTriggerService::new(&f.store);
    let original = with_legacy_classifier(|| service.coalesce(&f.session, &req)).unwrap();
    let trigger = original.created.clone().unwrap();
    assert_eq!(trigger.coverage, LEGACY_COVERAGE);
    let key = scan_key(&req.recipient).unwrap();
    let evidence = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert!(evidence.projection.get("dependencyBackfill").is_none());
    let original_bytes = serde_json::to_vec(&(&evidence.projection, &evidence.events)).unwrap();
    let upgraded = service.coalesce(&f.session, &request(&f)).unwrap();
    assert_eq!(
        upgraded.progress.scanned_through,
        original.progress.scanned_through
    );
    assert_eq!(upgraded.progress.trigger_count, 1);
    assert!(!upgraded.progress.has_more);
    assert!(upgraded.created.is_none());
    assert_eq!(
        service.trigger(&trigger.trigger_id).unwrap().unwrap(),
        trigger
    );
    let retry = service.coalesce(&f.session, &req).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.progress, original.progress);
    assert_eq!(retry.coverage, original.coverage);
    assert_eq!(retry.created, original.created);
    let replayed = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(replayed, evidence);
    assert_eq!(
        serde_json::to_vec(&(&replayed.projection, &replayed.events)).unwrap(),
        original_bytes
    );
    assert_eq!(
        service.list(&req.recipient, 0, 16).unwrap().entries.len(),
        1
    );
}

#[test]
fn authenticated_scan_rejects_malformed_backfill_shape_bounds_and_false_completion() {
    for marker in [
        serde_json::json!({"through":2,"upper":1,"next":"fresh"}),
        serde_json::json!({"through":0,"upper":2,"next":"fresh"}),
        serde_json::json!({"through":0,"upper":1,"next":"fresh"}),
        serde_json::json!({"through":1,"upper":1,"next":"other"}),
        serde_json::json!({"through":1,"upper":1,"next":"fresh","extra":false}),
        serde_json::json!({"through":1,"upper":1}),
    ] {
        let f = fixture(ChargeExposure::SubscriptionOnly);
        let req = request(&f);
        let head = ScanHead {
            command_id: req.command_id.clone(),
            request_digest: "a".repeat(64),
            recipient: req.recipient.clone(),
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
            progress: SupervisorTriggerScanProgress {
                revision: 1,
                scanned_through: 1,
                observed_queue_bound: 1,
                trigger_count: 0,
                has_more: false,
            },
            created: None,
            dependency_backfill: None,
            check_coverage: None,
            input_coverage: None,
        };
        let mut payload = value(&head).unwrap();
        payload["dependencyBackfill"] = marker;
        f.store
            .commit(
                &scan_key(&req.recipient).unwrap(),
                0,
                &req.command_id,
                &payload,
                &[NewEvent::new(
                    req.recipient.project_id.to_string(),
                    "supervisorTriggerScanAdvanced",
                    payload.clone(),
                )],
            )
            .unwrap();
        // This is a real immutable receipt with a matching event. The oracle is
        // marker validation, not a missing source or a projection/event mismatch.
        assert!(SupervisorTriggerService::new(&f.store)
            .original_scan(&req.recipient, &req.command_id)
            .is_err());
        assert!(SupervisorTriggerService::new(&f.store)
            .progress(&req.recipient)
            .is_err());
    }
}

// The immediately prior dependency-aware producer remains available only as a
// scoped fixture, so its omitted check marker and exact receipts are testable.
thread_local! { static DEPENDENCY_ONLY_CLASSIFIER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub(super) fn dependency_only_classifier() -> bool {
    DEPENDENCY_ONLY_CLASSIFIER.get()
}
pub(crate) fn with_dependency_only_classifier<T>(f: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            DEPENDENCY_ONLY_CLASSIFIER.set(self.0);
        }
    }
    let _reset = Reset(DEPENDENCY_ONLY_CLASSIFIER.replace(true));
    f()
}
#[test]
fn dependency_coverage_head_and_original_ack_keep_omitted_check_marker() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    // One actual original worker supplies both immutable observations. The old
    // bounded scan leaves the second queued event for the upgraded producer.
    f.add_observations(&[source("requestFailed"), source("requestFailed")]);
    let service = SupervisorTriggerService::new(&f.store);
    let mut req = request(&f);
    req.max_scan = 2;
    let original = with_dependency_only_classifier(|| service.coalesce(&f.session, &req)).unwrap();
    assert_eq!(original.coverage, COVERAGE);
    let trigger = original.created.as_ref().unwrap();
    let key = scan_key(&req.recipient).unwrap();
    let before = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert!(before.projection.get("dependencyBackfill").is_some());
    assert!(before.projection.get("checkCoverage").is_none());
    let raw = serde_json::to_vec(&(&before.projection, &before.events)).unwrap();
    assert_eq!(original.progress.scanned_through, 2);
    assert_eq!(original.progress.observed_queue_bound, 3);
    assert!(original.progress.has_more);
    // The remaining real event forces a genuine upgraded scan commit without
    // attempting to acquire a second overlapping worker reservation.
    let upgraded = service.coalesce(&f.session, &request(&f)).unwrap();
    assert_eq!(upgraded.progress.scanned_through, 3);
    assert!(!upgraded.progress.has_more);
    assert_eq!(upgraded.coverage, INPUT_COVERAGE);
    let current = f.store.load_projection(&key).unwrap().unwrap();
    assert_eq!(current.value["checkCoverage"], "commandObservationV1");
    let retry = service.coalesce(&f.session, &req).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.progress, original.progress);
    assert_eq!(retry.coverage, COVERAGE);
    assert_eq!(retry.created, original.created);
    assert_eq!(
        service.trigger(&trigger.trigger_id).unwrap().as_ref(),
        Some(trigger)
    );
    let after = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&(&after.projection, &after.events)).unwrap(),
        raw
    );
}

#[test]
fn present_malformed_check_coverage_cannot_be_read_as_an_omitted_legacy_marker() {
    for marker in [
        serde_json::Value::Null,
        serde_json::json!("allChecksPassed"),
        serde_json::json!({"version":1}),
    ] {
        let f = fixture(ChargeExposure::SubscriptionOnly);
        let req = request(&f);
        let head = ScanHead {
            command_id: req.command_id.clone(),
            request_digest: "a".repeat(64),
            recipient: req.recipient.clone(),
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
            progress: SupervisorTriggerScanProgress {
                revision: 1,
                scanned_through: 1,
                observed_queue_bound: 1,
                trigger_count: 0,
                has_more: false,
            },
            created: None,
            dependency_backfill: Some(DependencyBackfill {
                through: 0,
                upper: 0,
                next: ScanLane::Fresh,
            }),
            check_coverage: None,
            input_coverage: None,
        };
        let mut payload = value(&head).unwrap();
        payload["checkCoverage"] = marker;
        f.store
            .commit(
                &scan_key(&req.recipient).unwrap(),
                0,
                &req.command_id,
                &payload,
                &[NewEvent::new(
                    req.recipient.project_id.to_string(),
                    "supervisorTriggerScanAdvanced",
                    payload.clone(),
                )],
            )
            .unwrap();
        // Matching real immutable command/event; only the present marker is malformed.
        assert!(SupervisorTriggerService::new(&f.store)
            .original_scan(&req.recipient, &req.command_id)
            .is_err());
    }
}

thread_local! { static INPUT_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub(super) fn input_unavailable_classifier() -> bool {
    INPUT_UNAVAILABLE.get()
}

fn with_input_unavailable<T>(f: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            INPUT_UNAVAILABLE.set(self.0);
        }
    }
    let _reset = Reset(INPUT_UNAVAILABLE.replace(true));
    f()
}

#[test]
fn original_check_coverage_ack_preserves_absent_input_marker_after_new_scan() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    f.add_observations(&[source("requestFailed"), source("requestFailed")]);
    let service = SupervisorTriggerService::new(&f.store);
    let mut req = request(&f);
    req.max_scan = 2;
    let original = with_input_unavailable(|| service.coalesce(&f.session, &req)).unwrap();
    assert_eq!(original.coverage, CHECK_COVERAGE);
    let key = scan_key(&req.recipient).unwrap();
    let old = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert!(old.projection.get("inputCoverage").is_none());
    assert_eq!(old.projection["checkCoverage"], "commandObservationV1");
    let original_bytes = serde_json::to_vec(&(&old.projection, &old.events)).unwrap();
    let upgraded = service.coalesce(&f.session, &request(&f)).unwrap();
    assert_eq!(upgraded.coverage, INPUT_COVERAGE);
    assert_eq!(
        f.store.load_projection(&key).unwrap().unwrap().value["inputCoverage"],
        "requestObservationV1"
    );
    let retry = service.coalesce(&f.session, &req).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.progress, original.progress);
    assert_eq!(retry.created, original.created);
    assert_eq!(retry.coverage, original.coverage);
    let after = f
        .store
        .load_command_evidence(&key, &req.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&(&after.projection, &after.events)).unwrap(),
        original_bytes
    );
    assert_eq!(
        service
            .trigger(&original.created.unwrap().trigger_id)
            .unwrap()
            .unwrap()
            .coverage,
        CHECK_COVERAGE
    );
}

#[test]
fn malformed_input_coverage_marker_is_not_legacy_absence() {
    for marker in [
        serde_json::Value::Null,
        serde_json::json!("answersAvailable"),
        serde_json::json!(true),
    ] {
        let f = fixture(ChargeExposure::SubscriptionOnly);
        let req = request(&f);
        let head = ScanHead {
            command_id: req.command_id.clone(),
            request_digest: "a".repeat(64),
            recipient: req.recipient.clone(),
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
            progress: SupervisorTriggerScanProgress {
                revision: 1,
                scanned_through: 1,
                observed_queue_bound: 1,
                trigger_count: 0,
                has_more: false,
            },
            created: None,
            dependency_backfill: Some(DependencyBackfill {
                through: 0,
                upper: 0,
                next: ScanLane::Fresh,
            }),
            check_coverage: Some(CheckCoverage::CommandObservationV1),
            input_coverage: None,
        };
        let mut payload = value(&head).unwrap();
        payload["inputCoverage"] = marker;
        f.store
            .commit(
                &scan_key(&req.recipient).unwrap(),
                0,
                &req.command_id,
                &payload,
                &[NewEvent::new(
                    req.recipient.project_id.to_string(),
                    "supervisorTriggerScanAdvanced",
                    payload.clone(),
                )],
            )
            .unwrap();
        // Real immutable receipt/event agree exactly; only the version marker
        // is invalid. Presence must not decode as historical absence.
        assert!(SupervisorTriggerService::new(&f.store)
            .original_scan(&req.recipient, &req.command_id)
            .is_err());
    }
}

#[test]
fn waiting_user_input_creates_one_scoped_review_trigger_without_answer_or_decision() {
    let f = fixture(ChargeExposure::SubscriptionOnly);
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Identity<'a> {
        request_id: &'a str,
        native_session_id: &'a str,
        native_turn_id: &'a str,
        item_id: &'a str,
    }
    let identity = Identity {
        request_id: "original-question",
        native_session_id: "fixture-session",
        native_turn_id: "fixture-turn",
        item_id: "question-item",
    };
    let detail = serde_json::json!({"version":1,"sourceSequence":4,"requestDigest":"a".repeat(64),"identityDigest":digest(&identity).unwrap(),
        "identity":identity,"questionCount":1,"secretQuestionCount":0,"isBlocking":true,"autoResolutionMs":null,
        "content":"fullSafe","questions":[{"id":"direction","header":"Direction","question":"Which direction?",
            "isOther":true,"isSecret":false,"options":[{"label":"Inspect","description":"Review original evidence"}]}],
        "untrustedData":true,"responseAvailable":false,"answerSent":false});
    f.add_observations(&[("workerInputAwaitingUser".into(), detail)]);
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let admission = value(&f.admission().snapshot().unwrap()).unwrap();
    let service = SupervisorTriggerService::new(&f.store);
    let req = request(&f);
    let result = service.coalesce(&f.session, &req).unwrap();
    let trigger = result.created.as_ref().unwrap();
    assert_eq!(trigger.evidence.len(), 1);
    assert_eq!(
        trigger.evidence[0].reason,
        SupervisorTriggerReason::WorkerInputRequestedObserved
    );
    assert_eq!(trigger.coverage, INPUT_COVERAGE);
    assert!(service.coalesce(&f.session, &req).unwrap().duplicate);
    assert_eq!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap(),
        before
    );
    assert_eq!(
        value(&f.admission().snapshot().unwrap()).unwrap(),
        admission
    );
    assert_eq!(
        f.instruction_service()
            .progress(&req.recipient)
            .unwrap()
            .revision,
        0
    );
    let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
    assert!(service
        .coalesce(&f.session, &request(&f))
        .unwrap()
        .created
        .is_none());
    assert_eq!(
        f.store.replay(&f.project.to_string(), 0, 1000).unwrap(),
        events
    );
}

fn assert_scan_owned(
    store: &Store,
    request: &CoalesceSupervisorTriggers,
    trigger: &SupervisorTriggerRecord,
) {
    let primary = scan_key(&request.recipient).unwrap();
    let owner =
        codeswitch_storage::InventoryOwnership::project(request.recipient.project_id.to_string());
    let original = store
        .authenticated_command_projection(&primary, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(original.ownership, owner);
    let receipt = store
        .load_command_evidence(&primary, &request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.events.len(), 2);
    for event in receipt.events {
        assert_eq!(
            store.event_ownership(event.sequence).unwrap(),
            Some(owner.clone())
        );
    }
    let mut companions = vec![
        trigger_key(&trigger.trigger_id),
        position_key(&request.recipient, trigger.ordinal).unwrap(),
    ];
    companions.extend(
        trigger
            .evidence
            .iter()
            .map(|entry| membership_key(&request.recipient, entry.sequence).unwrap()),
    );
    let gate = store.dispatch_guard().unwrap();
    for key in companions {
        let proof = store
            .authenticated_projection_from_original_primary(
                &gate,
                &primary,
                &request.command_id,
                &key,
            )
            .unwrap();
        assert_eq!(proof.ownership(), &owner);
        assert_eq!(proof.original().projection, original.projection);
        assert_eq!(proof.original().result, original.result);
        assert_eq!(proof.original().ownership, original.ownership);
    }
}
