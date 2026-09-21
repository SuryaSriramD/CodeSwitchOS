use super::*;
use serde_json::json;

fn request() -> IntegrationCandidateRequest {
    serde_json::from_value(json!({
        "commandId":Uuid::new_v4(),
        "selection":{"expectedProjectId":Uuid::new_v4(),"expectedSelectionRevision":1,"expectedTeamId":Uuid::new_v4()},
        "expectedProjectRevision":1,"expectedTeamRevision":1,"approvedPlanRevision":1,"approvedPlanHash":"a".repeat(64),
        "artifacts":[
            {"assignmentId":Uuid::new_v4(),"assignmentGeneration":1,"artifact":pin()},
            {"assignmentId":Uuid::new_v4(),"assignmentGeneration":1,"artifact":pin()}
        ]
    })).unwrap()
}
fn pin() -> serde_json::Value {
    json!({"artifactId":Uuid::new_v4(),"revision":1,"snapshotId":"a".repeat(64),"captureDigest":"b".repeat(64),"archiveDigest":"c".repeat(64),"workingTreeDigest":"d".repeat(64)})
}
fn pending(
    b: &CandidateBroker,
    r: &IntegrationCandidateRequest,
) -> (Receiver<Control>, VolumeCancellation) {
    let (send, receive) = mpsc::sync_channel(1);
    let stop = VolumeCancellation::default();
    b.entries.lock().unwrap().insert(
        r.command_id,
        Entry {
            view: CreationView {
                request: r.clone(),
                revision: 2,
                phase: CreationPhase::PersistencePending,
                in_flight: false,
                owner_retained: true,
                stop_requested: false,
                receipt: None,
                error: Some(PENDING.into()),
                execution_available: false,
            },
            stop: stop.clone(),
            control: send,
        },
    );
    (receive, stop)
}
#[test]
fn metadata_counting_rejects_oversized_and_escaped_input_without_payload_buffer() {
    assert!(bounded(&"x".repeat(8192)).is_err());
    assert!(bounded(&"\u{0000}".repeat(1400)).is_err());
    assert!(bounded(&request()).is_ok());
}
#[test]
fn retry_requires_the_exact_retained_request_and_one_pending_ack() {
    let b = CandidateBroker::default();
    let r = request();
    let (receiver, _) = pending(&b, &r);
    let mut changed = r.clone();
    changed.expected_project_revision += 1;
    assert!(b.control(&changed, false).is_err());
    let first = b.control(&r, false).unwrap();
    assert!(first.in_flight && first.owner_retained);
    assert!(matches!(receiver.try_recv(), Ok(Control::Retry)));
    assert!(b.control(&r, false).is_err());
}
#[test]
fn stop_reaches_original_token_even_when_retry_mailbox_is_full() {
    let b = CandidateBroker::default();
    let r = request();
    let (_receiver, stop) = pending(&b, &r);
    b.control(&r, false).unwrap();
    let stopped = b.control(&r, true).unwrap();
    assert!(stop.is_cancelled() && stopped.stop_requested);
    assert!(b.control(&r, false).is_err());
    assert!(b.view(r.command_id).unwrap().owner_retained);
}
#[test]
fn completed_owner_can_never_be_restarted_by_retry() {
    let b = CandidateBroker::default();
    let r = request();
    let (_receiver, _) = pending(&b, &r);
    b.finish(r.command_id, None, Some(FAILED.into()));
    let v = b.view(r.command_id).unwrap();
    assert_eq!(v.phase, CreationPhase::Failed);
    assert!(!v.in_flight && !v.owner_retained);
    assert!(b.control(&r, false).is_err());
}
#[test]
fn stop_then_finish_is_terminal_without_claiming_saved_result() {
    let b = CandidateBroker::default();
    let r = request();
    let (_receiver, _) = pending(&b, &r);
    b.control(&r, true).unwrap();
    b.finish(r.command_id, None, None);
    let v = b.view(r.command_id).unwrap();
    assert_eq!(v.phase, CreationPhase::Stopped);
    assert!(v.stop_requested && v.receipt.is_none() && !v.owner_retained);
}
#[test]
fn original_request_is_retained_under_originating_project() {
    let b = CandidateBroker::default();
    let r = request();
    let (_receiver, _) = pending(&b, &r);
    let v = b.view(r.command_id).unwrap();
    assert!(same(&v.request, &r).unwrap());
    let mut replacement = r.clone();
    replacement.selection.expected_project_id = Uuid::new_v4();
    assert!(b.control(&replacement, true).is_err());
}
#[test]
fn inspection_cannot_displace_an_unresolved_creation() {
    let b = Arc::new(CandidateBroker::default());
    let r = request();
    let (_receiver, _) = pending(&b, &r);
    assert!(InspectionPermit::acquire(&b, &VolumeCancellation::default()).is_err());
    assert!(b.view(r.command_id).unwrap().owner_retained);
}
#[test]
fn inspection_is_single_flight_and_shutdown_cancels_construction_token() {
    let b = Arc::new(CandidateBroker::default());
    let stop = VolumeCancellation::default();
    let permit = InspectionPermit::acquire(&b, &stop).unwrap();
    assert!(InspectionPermit::acquire(&b, &VolumeCancellation::default()).is_err());
    b.shutdown();
    assert!(stop.is_cancelled());
    drop(permit);
    assert!(InspectionPermit::acquire(&b, &VolumeCancellation::default()).is_err());
}
#[test]
fn read_lane_releases_after_error_without_buffering_requests() {
    let flag = Arc::new(AtomicBool::new(false));
    let first = ReadPermit::acquire(Arc::clone(&flag)).unwrap();
    assert!(ReadPermit::acquire(Arc::clone(&flag)).is_err());
    drop(first);
    assert!(ReadPermit::acquire(flag).is_ok());
}
#[test]
fn shutdown_stops_all_original_tokens_and_does_not_clear_retained_summaries() {
    let b = CandidateBroker::default();
    let r = request();
    let (_receiver, stop) = pending(&b, &r);
    b.shutdown();
    assert!(stop.is_cancelled());
    assert!(b.view(r.command_id).unwrap().owner_retained);
}
#[test]
fn flat_inspection_request_accepts_only_exact_identity_and_page_fields() {
    let identity = json!({"projectId":Uuid::new_v4(),"candidateId":Uuid::new_v4(),"mergeDigest":"a".repeat(64),"inspectionDigest":"b".repeat(64),"after":0,"limit":64});
    let parsed: PageRequest = serde_json::from_value(identity.clone()).unwrap();
    assert!(bounded(&parsed).is_ok());
    let mut extra = identity;
    extra["path"] = json!("/tmp/untrusted");
    assert!(serde_json::from_value::<PageRequest>(extra).is_err());
}
#[test]
fn duplicate_inspection_identity_fields_are_rejected() {
    let id = Uuid::new_v4();
    let source = format!(
        r#"{{"projectId":"{id}","projectId":"{id}","candidateId":"{id}","mergeDigest":"{}","inspectionDigest":"{}","entryId":"{}"}}"#,
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64)
    );
    assert!(serde_json::from_str::<FileRequest>(&source).is_err());
}
#[test]
fn actual_core_request_roundtrips_through_native_ipc_without_relabeling() {
    let raw = include_str!("../../src/__fixtures__/integration-inspection-clean.json");
    let wire: serde_json::Value = serde_json::from_str(raw).unwrap();
    let original = &wire["summary"]["receipt"]["record"]["request"];
    let r: IntegrationCandidateRequest = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(serde_json::to_value(&r).unwrap(), *original);
    assert!(bounded(&r).is_ok());
    let result: IntegrationCandidateRecord =
        serde_json::from_value(wire["summary"]["receipt"]["record"].clone()).unwrap();
    assert_eq!(result.candidate_id, r.command_id);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        wire["summary"]["receipt"]["record"]
    );
}
#[test]
fn native_saved_summary_keeps_actual_core_receipt_and_remains_inert() {
    let wire: serde_json::Value = serde_json::from_str(include_str!(
        "../../src/__fixtures__/integration-inspection-conflict.json"
    ))
    .unwrap();
    let saved = &wire["summary"]["receipt"];
    let receipt = IntegrationCandidateReceipt {
        record: serde_json::from_value(saved["record"].clone()).unwrap(),
        source: serde_json::from_value(saved["source"].clone()).unwrap(),
        duplicate: saved["duplicate"].as_bool().unwrap(),
    };
    let r = receipt.record.request.clone();
    let b = CandidateBroker::default();
    let (_receiver, _) = pending(&b, &r);
    b.finish(r.command_id, Some(receipt), None);
    let v = serde_json::to_value(b.view(r.command_id).unwrap()).unwrap();
    assert_eq!(v["receipt"], *saved);
    assert_eq!(v["phase"], "saved");
    assert_eq!(v["executionAvailable"], false);
    assert_eq!(v["ownerRetained"], false);
    assert!(b.control(&r, false).is_err());
}

fn destination_request() -> IntegrationDestinationRequest {
    IntegrationDestinationRequest {
        project_id: Uuid::new_v4(),
        candidate_id: Uuid::new_v4(),
        expected_revision: 1,
        expected_merge_digest: "a".repeat(64),
    }
}
#[test]
fn destination_stop_bypasses_read_and_sample_locks_and_uses_exact_original_token() {
    let broker = Arc::new(CandidateBroker::default());
    let request = destination_request();
    let stop = VolumeCancellation::default();
    let _operation = DestinationOperation::begin(&broker, &request, &stop).unwrap();
    let _read = ReadPermit::acquire(Arc::clone(&broker.read_busy)).unwrap();
    let _sample_lock = broker.destination.lock().unwrap();
    let mut other = request.clone();
    other.candidate_id = Uuid::new_v4();
    assert!(broker.stop_destination(&other).is_err());
    assert!(!stop.is_cancelled());
    let reply = broker.stop_destination(&request).unwrap();
    assert!(reply.stop_requested && stop.is_cancelled());
    assert!(same(&reply.request, &request).unwrap());
}
#[test]
fn destination_shutdown_reaches_the_original_in_progress_observation() {
    let broker = Arc::new(CandidateBroker::default());
    let request = destination_request();
    let stop = VolumeCancellation::default();
    let operation = DestinationOperation::begin(&broker, &request, &stop).unwrap();
    broker.shutdown();
    assert!(stop.is_cancelled());
    drop(operation);
    assert!(
        DestinationOperation::begin(&broker, &request, &VolumeCancellation::default()).is_err()
    );
}
#[test]
fn destination_cannot_displace_original_creation_or_another_in_progress_read() {
    let broker = Arc::new(CandidateBroker::default());
    let candidate = request();
    let (_receiver, _) = pending(&broker, &candidate);
    assert!(DestinationOperation::begin(
        &broker,
        &destination_request(),
        &VolumeCancellation::default()
    )
    .is_err());
    broker.finish(candidate.command_id, None, None);
    let request = destination_request();
    let stop = VolumeCancellation::default();
    let first = DestinationOperation::begin(&broker, &request, &stop).unwrap();
    assert!(
        DestinationOperation::begin(&broker, &request, &VolumeCancellation::default()).is_err()
    );
    assert!(!stop.is_cancelled());
    drop(first);
    // An explicit new operation replaces the old token; merely finishing the
    // first does not synthesize an observation or make it replayable.
    assert!(broker.destination.lock().unwrap().is_none());
    let next = VolumeCancellation::default();
    let _second = DestinationOperation::begin(&broker, &request, &next).unwrap();
    assert!(stop.is_cancelled() && !next.is_cancelled());
}
#[test]
fn destination_stop_after_terminal_read_does_not_create_a_sample() {
    let broker = Arc::new(CandidateBroker::default());
    let request = destination_request();
    let stop = VolumeCancellation::default();
    drop(DestinationOperation::begin(&broker, &request, &stop).unwrap());
    assert!(broker.stop_destination(&request).unwrap().stop_requested);
    assert!(stop.is_cancelled());
    assert!(broker.destination.lock().unwrap().is_none());
    let fresh = CandidateBroker::default();
    assert!(fresh.stop_destination(&request).is_err());
}
#[test]
fn destination_page_requires_candidate_merge_and_observation_identity() {
    let request = destination_request();
    let mut page = DestinationPageRequest {
        project_id: request.project_id,
        candidate_id: request.candidate_id,
        merge_digest: request.expected_merge_digest.clone(),
        observation_digest: "b".repeat(64),
        after: 0,
        limit: 64,
    };
    assert!(page.matches(&request, &"b".repeat(64)).unwrap());
    assert!(!page.matches(&request, &"c".repeat(64)).unwrap());
    page.project_id = Uuid::new_v4();
    assert!(!page.matches(&request, &"b".repeat(64)).unwrap());
    page.project_id = request.project_id;
    page.merge_digest = "c".repeat(64);
    assert!(!page.matches(&request, &"b".repeat(64)).unwrap());
}
#[test]
fn destination_ipc_never_accepts_a_renderer_path_or_duplicate_identity() {
    let request = destination_request();
    let mut raw = serde_json::to_value(&request).unwrap();
    raw["destination"] = json!("/tmp/caller-controlled");
    assert!(serde_json::from_value::<IntegrationDestinationRequest>(raw).is_err());
    let request = serde_json::to_string(&request).unwrap();
    let duplicate = request.replacen('{', &format!("{{\"projectId\":\"{}\",", Uuid::new_v4()), 1);
    assert!(serde_json::from_str::<IntegrationDestinationRequest>(&duplicate).is_err());
}

#[test]
fn destination_stop_is_registered_before_background_work_can_begin() {
    let broker = Arc::new(CandidateBroker::default());
    let request = destination_request();
    let read_permit = ReadPermit::acquire(Arc::clone(&broker.read_busy)).unwrap();
    let stop = VolumeCancellation::default();
    let operation = DestinationOperation::begin(&broker, &request, &stop).unwrap();
    broker.stop_destination(&request).unwrap();
    let original = stop.clone();
    let worker = std::thread::spawn(move || {
        let _operation = operation;
        let _read = read_permit;
        // Simulate the worker being scheduled only after Stop. No core/Store/
        // filesystem observer is invoked by this controller regression.
        assert!(original.is_cancelled());
    });
    worker.join().unwrap();
    assert!(broker.destination.lock().unwrap().is_none());
}

#[test]
fn abandoned_destination_await_keeps_actual_worker_reservations_until_exit() {
    use std::time::Duration;
    for shutdown in [false, true] {
        let broker = Arc::new(CandidateBroker::default());
        let request = destination_request();
        let stop = VolumeCancellation::default();
        let read = ReadPermit::acquire(Arc::clone(&broker.read_busy)).unwrap();
        let operation = DestinationOperation::begin(&broker, &request, &stop).unwrap();
        let (entered, entry) = mpsc::sync_channel(1);
        let (release, wait) = mpsc::sync_channel(1);
        let (ended, exit) = mpsc::sync_channel(1);
        let worker = tauri::async_runtime::spawn_blocking(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(read);
            drop(operation);
            ended.send(()).unwrap();
        });
        entry.recv_timeout(Duration::from_secs(5)).unwrap();
        // Drop the real async join handle while its blocking worker is alive.
        // Neither creation admission nor another read may now replace it.
        drop(worker);
        assert!(broker
            .require_creation_available(&broker.entries.lock().unwrap())
            .is_err());
        assert!(ReadPermit::acquire(Arc::clone(&broker.read_busy)).is_err());
        assert!(
            DestinationOperation::begin(&broker, &request, &VolumeCancellation::default()).is_err()
        );
        if shutdown {
            broker.shutdown();
        } else {
            broker.stop_destination(&request).unwrap();
        }
        assert!(stop.is_cancelled());
        assert!(broker
            .inspection_stop
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .is_cancelled());
        assert!(broker.inspection_busy.load(Ordering::Acquire));
        release.send(()).unwrap();
        exit.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!broker.inspection_busy.load(Ordering::Acquire));
        assert!(broker.inspection_stop.lock().unwrap().is_none());
        assert!(ReadPermit::acquire(Arc::clone(&broker.read_busy)).is_ok());
        assert_eq!(
            broker
                .require_creation_available(&broker.entries.lock().unwrap())
                .is_ok(),
            !shutdown
        );
        assert!(broker.destination.lock().unwrap().is_none());
    }
}

#[test]
fn actual_destination_wire_requests_bind_native_pages_to_the_original_candidate() {
    for raw in [
        include_str!("../../src/__fixtures__/integration-destination-candidate.json"),
        include_str!("../../src/__fixtures__/integration-destination-clean.json"),
        include_str!("../../src/__fixtures__/integration-destination-dirty.json"),
        include_str!("../../src/__fixtures__/integration-destination-stopped-plan.json"),
        include_str!("../../src/__fixtures__/integration-destination-pages.json"),
    ] {
        let wire: serde_json::Value = serde_json::from_str(raw).unwrap();
        let summary = &wire["summary"];
        let request: IntegrationDestinationRequest =
            serde_json::from_value(summary["request"].clone()).unwrap();
        let record: IntegrationCandidateRecord =
            serde_json::from_value(wire["receipt"]["record"].clone()).unwrap();
        assert_eq!(
            request.project_id,
            record.request.selection.expected_project_id
        );
        assert_eq!(request.candidate_id, record.candidate_id);
        assert_eq!(request.expected_revision, record.revision);
        assert_eq!(request.expected_merge_digest, record.merge_digest);
        assert_eq!(serde_json::to_value(&request).unwrap(), summary["request"]);
        assert!(bounded(&request).is_ok());
        for original in wire["pages"].as_array().unwrap() {
            let page: DestinationPageRequest = serde_json::from_value(json!({
                "projectId":original["projectId"],"candidateId":original["candidateId"],
                "mergeDigest":original["mergeDigest"],"observationDigest":original["observationDigest"],
                "after":original["after"],"limit":64,
            })).unwrap();
            assert!(page
                .matches(&request, summary["observationDigest"].as_str().unwrap())
                .unwrap());
        }
        assert_eq!(summary["previewOnly"], true);
        assert_eq!(summary["applicationAvailable"], false);
        assert_eq!(summary["executionAvailable"], false);
    }
}
