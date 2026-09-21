//! The original managed owner, actual packaged watchdog/pipe, encrypted records
//! and synthetic child/mount/profile. These cases never qualify a native provider.
use super::super::worker_context_reads::{append_peer_updates, peer_updates, prepared_for_launch};
use super::*;
use codeswitch_orchestrator::{
    native_dispatch::FixtureDispatchFailure, team_context::TeamContextService,
};
use serde_json::Value;

fn original<T>(
    scenario: &str,
    body: impl FnOnce(&Fixture, &Prepared, &Path, &mut ManagedNativeTurn<'_, '_, '_>) -> T,
) -> T {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, mut policy, marker) = synthetic_command(&f, workspace.root(), scenario);
    // The fixture deliberately pauses its child while encrypted peer observations
    // are committed. This is a separately admitted test policy, not a production
    // timeout change or evidence about native containment.
    policy.heartbeat_timeout_ms = 10_000;
    policy.max_runtime_ms = 60_000;
    let profile = f
        .protocol_profile(workspace.root().to_str().unwrap())
        .with_codex_worker_context_reads_v1()
        .unwrap()
        .with_codex_worker_input_answers_v1()
        .unwrap();
    let p = prepared_for_launch(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        profile,
        &command,
        &policy,
    );
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    until(&mut turn, |record| {
        record.input_written && record.provider_accepted
    });
    assert_eq!(marker_count(&marker), 1);
    body(&f, &p, &marker, &mut turn)
}
fn wire(marker: &Path) -> Vec<Value> {
    match fs::read_to_string(marker.with_extension("context-reply")) {
        Ok(bytes) => bytes
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => panic!("cannot read original fixture reply witness: {error}"),
    }
}
fn payload(reply: &Value) -> Value {
    serde_json::from_str(reply["result"]["contentItems"][0]["text"].as_str().unwrap()).unwrap()
}
fn pump_to(
    turn: &mut ManagedNativeTurn<'_, '_, '_>,
    reached: impl Fn(&NativeDispatchRecord) -> bool,
) -> NativeDispatchRecord {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let record = turn.tick().unwrap();
        if reached(&record) {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "original managed read did not settle: {record:?}"
        );
    }
}
fn observations(f: &Fixture, p: &Prepared, kind: &str) -> Vec<codeswitch_storage::EventRecord> {
    f.store
        .replay(&f.project.to_string(), 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|event| {
            event.kind == "nativeDispatchObserved"
                && event.payload["runId"] == p.subject.run_id().to_string()
                && event.payload["kind"] == kind
        })
        .collect()
}
fn unreleased(f: &Fixture, p: &Prepared) {
    let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    assert_ne!(
        execution.runs[&p.subject.run_id()].lease.state,
        LeaseState::Released
    );
    assert_eq!(f.action(p).state, ExecutionActionState::Unknown);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn actual_original_worker_reads_later_peer_detail_old_cursor_and_fresh_head_without_new_turn() {
    original("worker_context_owner_pages", |f, p, marker, turn| {
        let service = TeamContextService::new(&f.store);
        let startup = serde_json::to_value(
            service
                .snapshot(p.subject.run_id(), p.subject.action_id())
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let delivery_before = serde_json::to_value(delivery(f, p).record).unwrap();
        let initial_wire: Value = serde_json::from_str(
            fs::read_to_string(marker.with_extension("input.jsonl"))
                .unwrap()
                .trim(),
        )
        .unwrap();
        let initial_input = initial_wire["params"]["input"][0]["text"].as_str().unwrap();
        let updates = peer_updates(f, 18);
        let latest = updates.last().unwrap();
        assert!(
            !initial_input.contains(&latest.update.update_id),
            "source was published after native StartTurn"
        );
        fs::write(
            marker.with_extension("read-ready"),
            b"later peer sources committed",
        )
        .unwrap();
        pump_to(turn, |_| marker.with_extension("detail-seen").exists());
        let later = append_peer_updates(f, latest, 1);
        fs::write(
            marker.with_extension("read-refresh-ready"),
            b"one newer original peer source committed",
        )
        .unwrap();
        let finished = pump_to(turn, |record| record.terminal.is_some());
        assert!(finished.fault.is_none(), "{finished:?}");
        assert_eq!(finished.provider_status, Some(TurnStatus::Completed));
        let replies = wire(marker);
        assert_eq!(replies.len(), 4);
        assert_eq!(
            replies
                .iter()
                .map(|v| v["id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![9101, 9102, 9103, 9104]
        );
        let snapshot = payload(&replies[0]);
        let detail = payload(&replies[1]);
        let older = payload(&replies[2]);
        let fresh = payload(&replies[3]);
        let entries = snapshot["result"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 16);
        assert_eq!(entries.last().unwrap()["updateId"], latest.update.update_id);
        assert_eq!(
            detail["result"]["snapshotId"],
            snapshot["result"]["snapshotId"]
        );
        assert_eq!(
            detail["result"]["source"],
            serde_json::to_value(&latest.update.source).unwrap()
        );
        assert_eq!(
            older["result"]["capturedQueueHead"],
            snapshot["result"]["capturedQueueHead"]
        );
        assert!(
            older["result"]["queueUpper"].as_u64().unwrap()
                < snapshot["result"]["queueLower"].as_u64().unwrap()
        );
        assert!(
            older["result"]["currentRoutedHead"].as_u64().unwrap()
                > older["result"]["capturedQueueHead"].as_u64().unwrap()
        );
        assert_eq!(
            fresh["result"]["entries"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["updateId"],
            later[0].update.update_id
        );
        assert_eq!(
            fresh["result"]["capturedQueueHead"].as_u64().unwrap(),
            snapshot["result"]["capturedQueueHead"].as_u64().unwrap() + 1
        );
        assert!(!replies
            .iter()
            .any(|v| v.to_string().contains("PRIVATE-PEER")));
        for reply in &replies {
            let value = payload(reply);
            assert_eq!(
                value["result"]["observation"]["artifactConsumptionChanged"],
                false
            );
            assert_eq!(value["result"]["observation"]["executionAvailable"], false);
        }
        assert_eq!(observations(f, p, "workerReadPrepared").len(), 4);
        assert_eq!(observations(f, p, "workerReadQueued").len(), 4);
        assert_eq!(observations(f, p, "workerReadWritten").len(), 4);
        assert_eq!(observations(f, p, "workerReadCompleted").len(), 4);
        assert_eq!(observations(f, p, "workerReadResolved").len(), 4);
        assert_eq!(
            serde_json::to_value(
                service
                    .snapshot(p.subject.run_id(), p.subject.action_id())
                    .unwrap()
                    .unwrap()
            )
            .unwrap(),
            startup
        );
        assert_eq!(
            serde_json::to_value(delivery(f, p).record).unwrap(),
            delivery_before
        );
        assert_eq!(marker_count(marker), 1);
        unreleased(f, p);
    });
}

#[test]
fn uncertain_read_preparation_stops_original_owner_and_retains_exact_history_without_reply() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        original("worker_context_owner", |f, p, marker, turn| {
            peer_updates(f, 1);
            turn.fixture_fail_once("workerReadPrepared", point).unwrap();
            fs::write(
                marker.with_extension("read-ready"),
                b"fixture read requested",
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match turn.tick() {
                    Err(Error::Persistence(_)) => break,
                    Err(error) => panic!("wrong injected boundary: {error:?}"),
                    Ok(record) => assert!(
                        record.terminal.is_none(),
                        "failure hook not reached: {record:?}"
                    ),
                }
                assert!(Instant::now() < deadline, "prepared fault not reached");
            }
            assert!(wire(marker).is_empty());
            let ended = pump_to(turn, |record| record.terminal.is_some());
            assert!(ended.stop_requested);
            assert!(wire(marker).is_empty());
            assert_eq!(observations(f, p, "workerReadPrepared").len(), 1);
            assert!(observations(f, p, "workerReadQueued").is_empty());
            assert!(observations(f, p, "workerReadWritten").is_empty());
            unreleased(f, p);
            let historical =
                native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
                    .unwrap()
                    .unwrap();
            assert_eq!(historical.binding.dispatch_id, ended.binding.dispatch_id);
            assert_eq!(marker_count(marker), 1);
        });
    }
}

#[test]
fn stop_before_original_read_request_never_queues_context_or_releases_writer() {
    original("worker_context_owner", |f, p, marker, turn| {
        peer_updates(f, 1);
        turn.cancel().unwrap();
        fs::write(marker.with_extension("read-ready"), b"late fixture read").unwrap();
        let ended = pump_to(turn, |record| record.terminal.is_some());
        assert!(ended.stop_requested);
        assert!(wire(marker).is_empty());
        assert!(observations(f, p, "workerReadWritten").is_empty());
        assert_eq!(marker_count(marker), 1);
        unreleased(f, p);
    });
}
