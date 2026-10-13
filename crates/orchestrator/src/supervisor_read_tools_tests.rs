//! Synthetic admission fixtures only: no native process, provider or credentials.
use super::*;
use crate::{
    connections::{ConnectionCommand, ConnectionOperation},
    plans::PlanOperation,
    service::CoordinatorService,
    supervisor_instructions::tests::{Fixture, Prepared},
    Actor,
};
use codeswitch_providers::ChargeExposure;
use std::cell::Cell;

fn issue<'a>(f: &'a Fixture, prepared: &Prepared) -> LiveSupervisorReads<'a, 'a> {
    let request = f.request(prepared);
    let frame = f.frame(prepared, &request);
    let receipt = f.admission().admit(&f.session, &request, &frame).unwrap();
    f.admission()
        .submit_supervisor_with_reads(&f.session, receipt.permit.unwrap(), &frame, |bytes| {
            assert_eq!(bytes, frame.bytes());
            Ok(())
        })
        .unwrap()
}
fn finish(f: &Fixture, prepared: &Prepared, dispatch: Uuid) {
    f.execution(ExecutionOperation::RecordSupervisorResult {
        proof: SupervisorActionResultProof::observed(
            &f.session,
            SupervisorActionTarget {
                run_id: prepared.subject.run_id(),
                generation: prepared.subject.generation(),
                runner_instance: prepared.runner,
                action_id: prepared.subject.action_id(),
                dispatch_id: Some(dispatch),
            },
            ObservedOutcome::Succeeded,
            Uuid::new_v4(),
        ),
    });
}
fn team(owner: &LiveSupervisorReads<'_, '_>) -> SupervisorTeamRead {
    match owner.read(&SupervisorReadRequest::TeamSnapshot {}).unwrap() {
        SupervisorReadResponse::TeamSnapshot(result) => *result,
        _ => unreachable!(),
    }
}
fn evidence(handle: &SupervisorEvidenceHandle) -> SupervisorReadRequest {
    SupervisorReadRequest::EvidenceRead {
        sequence: handle.sequence,
        update_id: handle.update_id.clone(),
    }
}

#[test]
fn planning_owner_has_metadata_only_and_no_approved_evidence_authority() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let owner = issue(&f, &prepared);
    let result = team(&owner);
    assert!(matches!(
        result.observation.phase,
        SupervisorRunPhase::Planning { .. }
    ));
    assert_eq!(result.roster.len(), 1);
    assert!(result.roster[0].assignment_id.is_none());
    assert!(result.sealed_evidence.is_empty());
    assert!(result.observation.read_only && !result.observation.execution_available);
    assert!(owner
        .read(&SupervisorReadRequest::EvidenceRead {
            sequence: 1,
            update_id: "a".repeat(64)
        })
        .is_err());
    f.approved();
    assert!(owner.read(&SupervisorReadRequest::TeamSnapshot {}).is_err());
}

#[test]
fn exact_review_reads_preserve_source_and_redaction_without_state_movement() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let secret = "sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890";
    let source = codeswitch_storage::redact_value(
        &serde_json::json!({"message": "Observed worker activity", "token": secret}),
    );
    f.add_observations(&[("processStarted".into(), source)]);
    let prepared = f.supervisor_selection(Some(&[1]));
    let owner = issue(&f, &prepared);
    let before = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
    let execution =
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap();
    let recipient = owner.sealed.recipient.as_ref().unwrap();
    let progress = team_context::delivery_progress(&f.store, recipient).unwrap();
    let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
    assert!(
        events.len() < 1000,
        "fixture must fit one complete event page"
    );
    let watermark = events.last().unwrap().sequence;
    let result = team(&owner);
    assert_eq!(result.roster.len(), 3);
    assert_eq!(result.sealed_evidence.len(), 1);
    let SupervisorReadResponse::EvidenceRead(detail) =
        owner.read(&evidence(&result.sealed_evidence[0])).unwrap()
    else {
        panic!("evidence response")
    };
    assert_eq!(detail.source, owner.sealed.entries[0].update.source);
    assert_eq!(detail.handle.event_id, detail.source.event_id);
    assert_eq!(detail.detail_access, TeamEvidenceDetailAccess::Full);
    assert!(detail.detail.text.contains("[REDACTED]"));
    assert!(detail.detail.text.contains("Observed worker activity"));
    assert!(!detail.detail.text.contains(secret));
    assert!(detail.untrusted_data && !detail.observation.execution_available);
    assert_eq!(
        before,
        serde_json::to_value(f.admission().snapshot().unwrap()).unwrap()
    );
    assert_eq!(
        execution,
        serde_json::to_value(ExecutionAuthority::new(&f.store).snapshot().unwrap()).unwrap()
    );
    assert_eq!(
        progress,
        team_context::delivery_progress(&f.store, recipient).unwrap()
    );
    assert!(f
        .store
        .replay(&f.project.to_string(), watermark, 1)
        .unwrap()
        .is_empty());
}

#[test]
fn another_routed_but_unsealed_handle_and_forged_update_are_unavailable() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_evidence(2);
    let prepared = f.supervisor_selection(Some(&[1]));
    let owner = issue(&f, &prepared);
    let recipient = owner.sealed.recipient.as_ref().unwrap();
    let other = TeamInboxService::new(&f.store)
        .context_entry(recipient, 2)
        .unwrap();
    assert!(owner
        .read(&SupervisorReadRequest::EvidenceRead {
            sequence: 2,
            update_id: other.update.update_id
        })
        .is_err());
    let handle = &team(&owner).sealed_evidence[0];
    assert!(owner
        .read(&SupervisorReadRequest::EvidenceRead {
            sequence: handle.sequence,
            update_id: "f".repeat(64)
        })
        .is_err());
    assert!(owner.read(&evidence(handle)).is_ok());
}

#[test]
fn previous_action_owner_cannot_read_after_result_or_authorize_a_new_action() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_evidence(2);
    let first = f.supervisor_selection(Some(&[1]));
    let old = issue(&f, &first);
    let old_handle = team(&old).sealed_evidence.remove(0);
    finish(&f, &first, old.dispatch_id);
    assert!(old.read(&evidence(&old_handle)).is_err());
    f.close_review(&first);
    let second = f.supervisor_selection(Some(&[2]));
    let current = issue(&f, &second);
    assert!(old.read(&SupervisorReadRequest::TeamSnapshot {}).is_err());
    assert!(current.read(&evidence(&old_handle)).is_err());
    let result = team(&current);
    assert_eq!(result.observation.action_id, second.subject.action_id());
    assert!(current.read(&evidence(&result.sealed_evidence[0])).is_ok());
}

#[test]
fn failed_submission_returns_no_owner_and_cannot_mint_one_from_duplicate_admission() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
    let calls = Cell::new(0);
    let result = f.admission().submit_supervisor_with_reads(
        &f.session,
        admitted.permit.unwrap(),
        &frame,
        |_| {
            calls.set(calls.get() + 1);
            Err(unavailable())
        },
    );
    assert!(result.is_err());
    assert_eq!(calls.get(), 1);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
    assert!(f
        .admission()
        .admit(&f.session, &request, &frame)
        .unwrap()
        .permit
        .is_none());
}

#[test]
fn a_foreign_action_frame_cannot_claim_the_original_supervisor_permit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
    let other = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let foreign = other.supervisor();
    let foreign_frame = other.frame(&foreign, &other.request(&foreign));
    let called = Cell::new(false);
    assert!(f
        .admission()
        .submit_supervisor_with_reads(&f.session, admitted.permit.unwrap(), &foreign_frame, |_| {
            called.set(true);
            Ok(())
        },)
        .is_err());
    assert!(!called.get());
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn worker_admission_cannot_issue_a_supervisor_read_owner_or_call_transport() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.worker(0);
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
    let called = Cell::new(false);
    assert!(f
        .admission()
        .submit_supervisor_with_reads(&f.session, admitted.permit.unwrap(), &frame, |_| {
            called.set(true);
            Ok(())
        })
        .is_err());
    assert!(!called.get());
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn stop_core_restart_replacement_and_policy_or_profile_changes_fence_reads() {
    for case in 0..6 {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        f.add_evidence(1);
        let prepared = f.supervisor();
        let owner = issue(&f, &prepared);
        match case {
            0 => {
                f.plan(PlanOperation::Stop);
            }
            1 => {
                ExecutionAuthority::new(&f.store)
                    .begin_core(
                        &Uuid::new_v4().to_string(),
                        ExecutionAuthority::new(&f.store)
                            .snapshot()
                            .unwrap()
                            .revision,
                    )
                    .unwrap();
            }
            2 => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: f.supervisor_profile,
                });
            }
            3 => {
                let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                policy.revision += 1;
                f.setting(AdmissionSetting::SetProjectPolicy(policy));
            }
            4 => {
                f.plan(PlanOperation::ReplaceSupervisor {
                    supervisor_id: Uuid::new_v4(),
                    provider: f.connection.provider,
                });
            }
            _ => {
                let store = Store::open(f.directory.path().join("projects.db"), &[97; 32]).unwrap();
                let service = CoordinatorService::new(store);
                crate::connections::current::tests::warm(&service, &f.session);
                let registry = service.connections().unwrap();
                service
                    .update_connection(
                        &ConnectionCommand {
                            command_id: Uuid::new_v4().to_string(),
                            expected_revision: registry.revision,
                            actor: Actor::User,
                            operation: ConnectionOperation::Disconnect {
                                provider: f.connection.provider,
                            },
                        },
                        None,
                    )
                    .unwrap();
            }
        }
        assert!(
            owner.read(&SupervisorReadRequest::TeamSnapshot {}).is_err(),
            "case {case}"
        );
    }
}

#[test]
fn stop_or_restart_between_read_and_reply_discards_the_response() {
    for restart in [false, true] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let prepared = f.supervisor();
        let owner = issue(&f, &prepared);
        assert!(owner
            .read_inner(&SupervisorReadRequest::TeamSnapshot {}, || {
                if restart {
                    ExecutionAuthority::new(&f.store)
                        .begin_core(
                            &Uuid::new_v4().to_string(),
                            ExecutionAuthority::new(&f.store)
                                .snapshot()
                                .unwrap()
                                .revision,
                        )
                        .unwrap();
                } else {
                    f.plan(PlanOperation::Stop);
                }
            })
            .is_err());
    }
}

#[test]
fn model_arguments_cannot_choose_authority_paths_or_other_tools() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let owner = issue(&f, &prepared);
    for value in [
        serde_json::json!({"tool":"shell","command":"echo forbidden"}),
        serde_json::json!({"tool":"team.snapshot","projectId":Uuid::new_v4()}),
        serde_json::json!({"tool":"team.snapshot","actor":"user"}),
        serde_json::json!({"tool":"evidence.read","sequence":1,"updateId":"a".repeat(64),"path":"/etc/passwd"}),
        serde_json::json!({"tool":"evidence.read","sequence":1,"updateId":"a".repeat(64),"actionId":Uuid::new_v4()}),
    ] {
        assert!(owner.read_json(&value.to_string()).is_err());
    }
    assert!(owner.read_json(&" ".repeat(MAX_REQUEST_BYTES + 1)).is_err());
    let response = owner.read_json("{\"tool\":\"team.snapshot\"}").unwrap();
    assert!(response.len() <= MAX_RESPONSE_BYTES);
}

#[test]
fn source_detail_is_bounded_without_claiming_complete_or_trusted_content() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_observations(&[(
        "processStarted".into(),
        serde_json::json!({"message":"界".repeat(4000)}),
    )]);
    let prepared = f.supervisor_selection(Some(&[1]));
    let owner = issue(&f, &prepared);
    let handle = team(&owner).sealed_evidence.remove(0);
    let response = owner.read(&evidence(&handle)).unwrap();
    let SupervisorReadResponse::EvidenceRead(result) = &response else {
        panic!("detail")
    };
    assert!(result.detail.truncated && result.detail.text.len() <= 8192 && result.untrusted_data);
    assert!(serde_json::to_vec(&response).unwrap().len() <= MAX_RESPONSE_BYTES);
    let text = bounded(&"界".repeat(3000), 4096);
    assert!(text.truncated && text.text.len() <= 4096);
}

#[test]
fn overwritten_seal_is_not_replaced_by_current_projection_data() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let owner = issue(&f, &prepared);
    let key = format!(
        "team.context.supervisor.snapshot.v1:{}:{}",
        prepared.subject.run_id(),
        prepared.subject.action_id()
    );
    let saved = f.store.load_projection(&key).unwrap().unwrap();
    f.store
        .commit(&key, saved.revision, "overwrite-seal", &saved.value, &[])
        .unwrap();
    assert!(owner.read(&SupervisorReadRequest::TeamSnapshot {}).is_err());
}

#[test]
fn delivery_gate_rechecks_original_owner_after_successful_read_and_user_stop() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let owner = issue(&f, &prepared);
    let response = owner.read_json("{\"tool\":\"team.snapshot\"}").unwrap();
    assert!(!response.is_empty());
    {
        let guard = f.store.dispatch_guard().unwrap();
        owner.revalidate_for_delivery(&guard).unwrap();
    }
    f.plan(PlanOperation::Stop);
    let guard = f.store.dispatch_guard().unwrap();
    assert!(owner.revalidate_for_delivery(&guard).is_err());
    // Retaining already-read bytes grants no permission for a later reply.
    assert!(!response.is_empty());
}

#[test]
fn latest_team_source_must_be_authentic_even_when_mutable_snapshot_shape_matches() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    let prepared = f.supervisor();
    let owner = issue(&f, &prepared);
    let key = crate::plans::projection_key(f.team);
    let current = f.store.load_projection(&key).unwrap().unwrap();
    // A raw storage write preserves the JSON shape but has no matching original
    // domain event/command provenance. This is not physical SQL corruption.
    f.store
        .commit(
            &key,
            current.revision,
            "unproven-team-head",
            &current.value,
            &[],
        )
        .unwrap();
    assert!(owner.read_json("{\"tool\":\"team.snapshot\"}").is_err());
    let guard = f.store.dispatch_guard().unwrap();
    assert!(owner.revalidate_for_delivery(&guard).is_err());
}
