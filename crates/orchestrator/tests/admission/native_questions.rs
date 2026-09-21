//! Actual original managed owner and synthetic child, encrypted native receipts,
//! production inbox pump and scoped reads. No live provider or qualification.
use super::*;
use codeswitch_orchestrator::{
    supervisor_triggers::{SupervisorTriggerReason, SupervisorTriggerService},
    team_context_preview::{
        TeamContextPreviewService, TeamEvidenceDetailAccess, TeamEvidenceReadRequest,
    },
    team_inbox::{InboxRole, RecipientInboxQuery, TeamInboxService},
    team_inbox_pump::{TeamInboxPump, TeamInboxScan},
};
use native_dispatch::FixtureDispatchFailure;

fn question_events(f: &Fixture) -> Vec<codeswitch_storage::EventRecord> {
    f.store
        .replay(&f.project.to_string(), 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.kind == "nativeDispatchObserved" && e.payload["kind"] == "workerInputRequested"
        })
        .collect()
}

fn assert_routed(f: &Fixture, expected_content: &str) {
    let inbox = TeamInboxService::new(&f.store);
    let recipients = inbox.recipients(&f.session, f.team).unwrap();
    let supervisor = recipients
        .recipients
        .iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap();
    let pump = TeamInboxPump::new(&f.store);
    let mut scan = TeamInboxScan::default();
    for _ in 0..32 {
        let poll = pump.poll(&f.session, &mut scan).unwrap();
        assert!(poll.issues.is_empty(), "{poll:?}");
        if poll.completed_pass && poll.checkpoints.iter().all(|p| !p.has_more) {
            break;
        }
    }
    let triggers = SupervisorTriggerService::new(&f.store);
    let page = triggers.list(supervisor, 0, 16).unwrap();
    let matching: Vec<_> = page
        .entries
        .iter()
        .flat_map(|v| &v.trigger.evidence)
        .filter(|e| e.reason == SupervisorTriggerReason::WorkerInputRequestedObserved)
        .collect();
    assert_eq!(matching.len(), 1, "{page:?}");
    assert!(!page.execution_available);
    let evidence = matching[0];
    let detail = TeamContextPreviewService::new(&f.store)
        .read_evidence(
            &f.session,
            &TeamEvidenceReadRequest {
                recipient: supervisor.clone(),
                expected_team_revision: f.approved().revision,
                sequence: evidence.sequence,
                update_id: evidence.update_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(detail.detail_access, TeamEvidenceDetailAccess::Full);
    assert!(detail.preview_only && !detail.execution_available);
    assert!(!detail.entry.update.detail_truncated);
    let actual: serde_json::Value = serde_json::from_str(&detail.entry.update.detail).unwrap();
    assert_eq!(actual["payload"]["content"], expected_content);
    assert_eq!(actual["payload"]["answerSent"], false);
    assert_eq!(actual["payload"]["responseAvailable"], false);
    // An unrelated worker gets the normalized queue observation, never the
    // parent's full input request, even if it knows the original update ID.
    let author = detail.entry.update.author.clone();
    let mut saw_peer = false;
    for recipient in &recipients.recipients {
        if recipient.role != InboxRole::Worker {
            continue;
        }
        let queue = inbox
            .recipient_page(
                &f.session,
                &RecipientInboxQuery {
                    recipient: recipient.clone(),
                    after: None,
                    limit: 16,
                },
            )
            .unwrap();
        if let Some(entry) = queue
            .entries
            .iter()
            .find(|e| e.update.update_id == evidence.update_id)
        {
            let read = TeamContextPreviewService::new(&f.store)
                .read_evidence(
                    &f.session,
                    &TeamEvidenceReadRequest {
                        recipient: recipient.clone(),
                        expected_team_revision: f.approved().revision,
                        sequence: entry.sequence,
                        update_id: entry.update.update_id.clone(),
                    },
                )
                .unwrap();
            if read.detail_access == TeamEvidenceDetailAccess::Normalized {
                saw_peer = true;
                assert!(!read.entry.update.detail.contains("Which fixture direction"));
                assert!(!read.entry.update.detail.contains("worker-input-87"));
            }
        }
    }
    assert!(
        saw_peer,
        "No unrelated worker received a normalized observation; author={author:?}"
    );
    let before = serde_json::to_value(triggers.list(supervisor, 0, 16).unwrap()).unwrap();
    // New process-local discovery position retries the real durable ingestion
    // and trigger checkpoints. It must not duplicate this request's membership.
    let mut restarted_scan = TeamInboxScan::default();
    for _ in 0..4 {
        pump.poll(&f.session, &mut restarted_scan).unwrap();
    }
    assert_eq!(
        serde_json::to_value(triggers.list(supervisor, 0, 16).unwrap()).unwrap(),
        before
    );
}

fn run_question(scenario: &str, expected_content: &str) {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), scenario);
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let dispatch = request.dispatch_id;
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    let record = until(&mut turn, |r| r.terminal.is_some());
    assert!(
        record.stop_requested && record.fault.is_none(),
        "{record:?}"
    );
    assert_eq!(record.effects, "unknown");
    assert_eq!(
        record.terminal.as_ref().unwrap().reason,
        StopReason::StopRequested
    );
    let terminal = record.terminal.as_ref().unwrap();
    assert!(terminal.output.stdout_base64.is_empty());
    assert!(terminal.output.stderr_base64.is_empty());
    assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&dispatch].state,
        AdmissionState::Claimed
    );
    assert_eq!(marker_count(&marker), 1);
    assert!(!marker.with_extension("input-reply").exists());
    let events = question_events(&f);
    assert_eq!(events.len(), 1);
    let payload = &events[0].payload["payload"];
    assert_eq!(payload["content"], expected_content);
    assert_eq!(payload["identity"]["requestId"], "worker-input-87");
    assert_eq!(payload["identity"]["nativeTurnId"], "native-turn");
    assert_eq!(payload["identity"]["itemId"], "input-item");
    if expected_content == "fullSafe" {
        assert_eq!(payload["questions"][0]["options"][0]["label"], "Inspect");
        assert_eq!(payload["questions"][0]["options"][1]["label"], "Wait");
    } else {
        assert!(payload["questions"].is_null());
    }
    let history =
        serde_json::to_string(&f.store.replay(&f.project.to_string(), 0, 1000).unwrap()).unwrap();
    assert!(!history.contains("fixturequestion0123456789"));
    assert_routed(&f, expected_content);
    let reopened = Store::open(f.directory.path().join("admission.db"), &KEY).unwrap();
    let historical =
        native_dispatch::snapshot(&reopened, p.subject.run_id(), p.subject.action_id())
            .unwrap()
            .unwrap();
    assert_eq!(
        serde_json::to_value(&historical).unwrap(),
        serde_json::to_value(&record).unwrap()
    );
    // Loading history gives no admission/answer handle and leaves the exact
    // original native turn marker and retained claim unchanged.
    assert_eq!(marker_count(&marker), 1);
    assert!(!marker.with_extension("input-reply").exists());
}
#[test]
fn original_question_reaches_pump_trigger_and_scoped_read_without_answer_or_release() {
    run_question("input_request", "fullSafe");
}
#[test]
fn sensitive_question_is_visible_as_unavailable_without_retaining_secret_or_answer() {
    run_question("input_request_sensitive", "unavailableSensitive");
}
#[test]
fn bounded_large_question_reports_full_content_unavailable_instead_of_clipped_options() {
    run_question("input_request_large", "unavailableSize");
}
#[test]
fn question_observation_before_commit_and_lost_ack_retry_same_owner_without_native_replay() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "input_request");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn =
            ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
        turn.fixture_fail_once("workerInputRequested", point)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if turn.tick().is_err() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "original question commit fault not reached"
            );
        }
        let at_failure = question_events(&f);
        assert_eq!(
            at_failure.len(),
            usize::from(point == FixtureDispatchFailure::AfterCommit)
        );
        let committed = at_failure.first().cloned();
        let result = until(&mut turn, |r| r.terminal.is_some());
        assert!(
            result.stop_requested && result.fault.is_none(),
            "{result:?}"
        );
        let final_events = question_events(&f);
        assert_eq!(final_events.len(), 1);
        if let Some(old) = committed {
            assert_eq!(
                serde_json::to_value(old).unwrap(),
                serde_json::to_value(&final_events[0]).unwrap()
            );
        }
        assert_eq!(marker_count(&marker), 1);
        assert!(!marker.with_extension("input-reply").exists());
        assert_routed(&f, "fullSafe");
    }
}
