use super::*;
use crate::{Actor, Command, Operation};
struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    request: PrepareNativeProcess,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[65; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Native process fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = snapshot.project.unwrap().id.parse().unwrap();
        let resolved = service
            .resolve_working_copy(&session, project, "original")
            .unwrap();
        let request = PrepareNativeProcess {
            request_id: Uuid::new_v4(),
            project_id: project,
            original_project_revision: snapshot.revision,
            binding: resolved.binding,
            kind: NativeProcessKind::PtyShell,
            canonical_cwd: resolved.root.to_str().unwrap().into(),
            program: "/bin/sh".into(),
            args: vec!["-l".into()],
            definition: None,
            native_service_session_id: None,
        };
        Self {
            dir,
            service,
            session,
            request,
        }
    }
    fn prepare(&self) -> NativeProcessBatch {
        self.service
            .prepare_native_process(&self.session, &self.request)
            .unwrap()
    }
    fn input(
        &self,
        receipt: &NativeProcessReceipt,
        data: NativeProcessData,
    ) -> AppendNativeProcessObservation {
        AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: self.request.project_id,
            process_run_id: receipt.process_run_id,
            expected_revision: receipt.revision,
            observed_at_ms: 1234,
            data,
        }
    }
    fn append(&self, r: &NativeProcessReceipt, data: NativeProcessData) -> NativeProcessReceipt {
        let input = self.input(r, data);
        if matches!(input.data, NativeProcessData::LeaderExited { .. }) {
            self.service
                .append_native_waitid_observation(&self.session, &input)
                .unwrap()
        } else {
            self.service
                .append_native_launcher_observation(&self.session, &input)
                .unwrap()
        }
    }
    fn history(&self, r: &NativeProcessReceipt) -> NativeProcessHistory {
        self.service
            .native_process_history(&self.session, r.project_id, r.process_run_id)
            .unwrap()
    }
}
#[test]
fn lost_prepare_ack_reopens_without_replay_and_changed_input_rejects() {
    let f = Fixture::new();
    let batch = f.prepare();
    let run = batch.receipt.process_run_id;
    let duplicate = f.prepare();
    assert!(duplicate.receipt.duplicate);
    assert_eq!(run, duplicate.receipt.process_run_id);
    let mut changed = f.request.clone();
    changed.args.push("new".into());
    assert!(f
        .service
        .prepare_native_process(&f.session, &changed)
        .is_err());
    let Fixture {
        dir,
        service,
        request,
        ..
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[65; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let history = service
        .native_process_history(&session, request.project_id, run)
        .unwrap();
    assert!(!history.live_core_matches);
    assert!(history.observation_pending);
    assert_eq!(history.phase, "unknown");
    assert!(!history.execution_available);
    assert!(history.observations.is_empty());
    let again = service.prepare_native_process(&session, &request).unwrap();
    assert!(again.receipt.duplicate);
    assert_eq!(again.receipt.process_run_id, run);
    let input = AppendNativeProcessObservation {
        event_id: Uuid::new_v4(),
        project_id: request.project_id,
        process_run_id: run,
        expected_revision: 1,
        observed_at_ms: 100,
        data: NativeProcessData::LaunchIssued,
    };
    assert!(service
        .append_native_launcher_observation(&session, &input)
        .is_err());
}
#[test]
fn observed_leader_exit_retained_independently_from_unknown_descendants() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let issued = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
    let spawned = f.append(
        &issued,
        NativeProcessData::SpawnObserved { started_at_ms: 100 },
    );
    let exited = f.append(
        &spawned,
        NativeProcessData::LeaderExited {
            started_at_ms: 100,
            ended_at_ms: 90,
            duration_ms: 7,
            exit_code: Some(0),
            signal: None,
        },
    );
    let unknown = f.append(
        &exited,
        NativeProcessData::ObservationUnknown {
            detail: "Session descendant cleanup is uncertain".into(),
        },
    );
    let history = f.history(&unknown);
    assert_eq!(history.phase, "unknown");
    assert!(!history.execution_available);
    assert!(matches!(
        history.observations[2].data,
        NativeProcessData::LeaderExited {
            exit_code: Some(0),
            duration_ms: 7,
            ..
        }
    ));
    assert!(history
        .observations
        .iter()
        .all(|o| o.descendant_settlement == "unverified" && o.output_coverage == "omitted"));
    let input = f.input(&unknown, NativeProcessData::LaunchIssued);
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .is_err());
}
#[test]
fn append_exact_retry_changed_payload_order_and_source_fences() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let input = f.input(&prepared.receipt, NativeProcessData::LaunchIssued);
    let receipt = f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .unwrap();
    assert!(
        f.service
            .append_native_launcher_observation(&f.session, &input)
            .unwrap()
            .duplicate
    );
    let mut changed = input.clone();
    changed.observed_at_ms += 1;
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &changed)
        .is_err());
    let stale = f.input(
        &prepared.receipt,
        NativeProcessData::SpawnObserved { started_at_ms: 100 },
    );
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &stale)
        .is_err());
    let exit = f.input(
        &receipt,
        NativeProcessData::LeaderExited {
            started_at_ms: 100,
            ended_at_ms: 110,
            duration_ms: 10,
            exit_code: None,
            signal: Some("SIGTERM".into()),
        },
    );
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &exit)
        .is_err());
    assert!(f
        .service
        .append_native_waitid_observation(&f.session, &input)
        .is_err());
    let done = f
        .service
        .append_native_waitid_observation(&f.session, &exit)
        .unwrap();
    assert_eq!(f.history(&done).observations.len(), 2);
    let duplicate = f
        .service
        .append_native_waitid_observation(&f.session, &exit)
        .unwrap();
    assert!(duplicate.duplicate);
}
#[test]
fn original_binding_required_for_launch_but_not_for_retaining_exit_or_reading_history() {
    let f = Fixture::new();
    let first = f.prepare();
    let issued = f.append(&first.receipt, NativeProcessData::LaunchIssued);
    let old = std::path::Path::new(&f.request.canonical_cwd);
    std::fs::rename(old, old.with_extension("moved")).unwrap();
    std::fs::create_dir(old).unwrap();
    let exit = f.append(
        &issued,
        NativeProcessData::LeaderExited {
            started_at_ms: 100,
            ended_at_ms: 101,
            duration_ms: 1,
            exit_code: Some(2),
            signal: None,
        },
    );
    assert_eq!(f.history(&exit).phase, "leaderExited");
    assert!(f.prepare().receipt.duplicate);
    let mut replacement = f.request.clone();
    replacement.request_id = Uuid::new_v4();
    assert!(f
        .service
        .prepare_native_process(&f.session, &replacement)
        .is_err());
}
#[test]
fn copy_replacement_between_prepare_and_launch_has_no_launch_receipt() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let old = std::path::Path::new(&f.request.canonical_cwd);
    std::fs::rename(old, old.with_extension("moved")).unwrap();
    std::fs::create_dir(old).unwrap();
    let input = f.input(&prepared.receipt, NativeProcessData::LaunchIssued);
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .is_err());
    assert!(f.history(&prepared.receipt).observations.is_empty());
}
#[test]
fn explicit_inventory_owns_intent_head_receipts_and_events_and_fences_deletion() {
    let f = Fixture::new();
    let batch = f.prepare();
    let issued = f.append(&batch.receipt, NativeProcessData::LaunchIssued);
    let project = f.request.project_id;
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project.to_string())
        .unwrap();
    for key in [index_key(project), run_key(issued.process_run_id)] {
        assert!(inventory.records.iter().any(|r| r.id == key));
        assert_eq!(
            f.service
                .store
                .projection_revision_with_ownership(&key)
                .unwrap()
                .unwrap()
                .1,
            InventoryOwnership::project(project.to_string())
        );
    }
    let rows = f
        .service
        .store
        .replay(&project.to_string(), 0, 1000)
        .unwrap();
    let rows: Vec<_> = rows.iter().filter(|e| e.kind == EVENT_KIND).collect();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            f.service.store.event_ownership(row.sequence).unwrap(),
            Some(InventoryOwnership::project(project.to_string()))
        );
    }
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(project),
        0,
        "deleting-process-fixture",
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
        &[],
        &[],
        &[],
        &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)
    ).unwrap();
    assert!(f
        .service
        .native_process_history(&f.session, project, issued.process_run_id)
        .is_err());
    assert!(f
        .service
        .prepare_native_process(&f.session, &f.request)
        .is_err());
    assert!(f
        .service
        .append_native_launcher_observation(
            &f.session,
            &f.input(
                &issued,
                NativeProcessData::ObservationUnknown {
                    detail: "Native observation lost".into()
                }
            )
        )
        .is_err());
}
#[test]
fn foreign_project_run_and_event_identity_cannot_rebind_history() {
    let f = Fixture::new();
    let batch = f.prepare();
    assert!(f
        .service
        .native_process_history(&f.session, Uuid::new_v4(), batch.receipt.process_run_id)
        .is_err());
    let mut wrong = f.input(&batch.receipt, NativeProcessData::LaunchIssued);
    wrong.project_id = Uuid::new_v4();
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &wrong)
        .is_err());
    wrong.project_id = f.request.project_id;
    wrong.process_run_id = Uuid::new_v4();
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &wrong)
        .is_err());
    let mut request = f.request.clone();
    request.request_id = Uuid::new_v4();
    let other = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    let input = f.input(&batch.receipt, NativeProcessData::LaunchIssued);
    f.service
        .append_native_launcher_observation(&f.session, &input)
        .unwrap();
    let mut changed = input;
    changed.process_run_id = other.receipt.process_run_id;
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &changed)
        .is_err());
}
#[test]
fn redacted_descriptor_is_labelled_and_raw_environment_is_absent() {
    let mut f = Fixture::new();
    f.request.args = vec!["Authorization: Bearer abcdef12345678901234567890".into()];
    let batch = f.prepare();
    let history = f.history(&batch.receipt);
    assert!(history.intent.descriptor_redacted);
    assert_ne!(
        history.intent.original_descriptor_digest,
        history.intent.retained_descriptor_digest
    );
    assert!(!serde_json::to_string(&history)
        .unwrap()
        .contains("abcdef12345678901234567890"));
    assert!(f.prepare().receipt.duplicate);
    let json = serde_json::to_value(&history.intent).unwrap();
    assert!(json.get("environment").is_none());
    assert!(!history.execution_available);
}
#[test]
fn finite_transitions_reject_false_success_and_do_not_lose_known_start() {
    let f = Fixture::new();
    let batch = f.prepare();
    let invalid = f.input(
        &batch.receipt,
        NativeProcessData::LeaderExited {
            started_at_ms: 1,
            ended_at_ms: 2,
            duration_ms: 1,
            exit_code: Some(0),
            signal: None,
        },
    );
    assert!(f
        .service
        .append_native_waitid_observation(&f.session, &invalid)
        .is_err());
    let issued = f.append(&batch.receipt, NativeProcessData::LaunchIssued);
    let started = f.append(
        &issued,
        NativeProcessData::SpawnObserved { started_at_ms: 100 },
    );
    for (start, exit, signal) in [
        (99, Some(0), None),
        (100, None, None),
        (100, Some(1), Some("SIGTERM".into())),
    ] {
        let input = f.input(
            &started,
            NativeProcessData::LeaderExited {
                started_at_ms: start,
                ended_at_ms: 101,
                duration_ms: 1,
                exit_code: exit,
                signal,
            },
        );
        assert!(f
            .service
            .append_native_waitid_observation(&f.session, &input)
            .is_err());
    }
    let mut input = f.input(
        &started,
        NativeProcessData::ObservationUnknown {
            detail: "Observation unavailable".into(),
        },
    );
    input.expected_revision = MAX_OBSERVATIONS as u64 + 1;
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .is_err());
    let ended = f.append(
        &started,
        NativeProcessData::ObservationUnknown {
            detail: "Native wait unavailable".into(),
        },
    );
    assert!(f
        .service
        .append_native_launcher_observation(
            &f.session,
            &f.input(
                &ended,
                NativeProcessData::SpawnObserved { started_at_ms: 100 }
            )
        )
        .is_err());
}
#[test]
fn paged_project_index_preserves_snapshot_and_original_receipts() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let issued = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
    let first = f
        .service
        .native_process_evidence_page(&f.session, f.request.project_id, None, None, 1)
        .unwrap();
    assert!(first.has_more);
    assert_eq!(first.through_revision, Some(2));
    assert_eq!(
        first.batches[0].receipt.process_run_id,
        prepared.receipt.process_run_id
    );
    f.append(
        &issued,
        NativeProcessData::SpawnFailed {
            detail: "Fixture spawn failed".into(),
        },
    );
    let second = f
        .service
        .native_process_evidence_page(
            &f.session,
            f.request.project_id,
            first.next_revision,
            first.through_revision,
            1,
        )
        .unwrap();
    assert!(!second.has_more);
    assert_eq!(second.batches[0].receipt.revision, 2);
    assert!(!second.execution_available);
    let all = f
        .service
        .native_process_evidence_page(&f.session, f.request.project_id, None, None, 16)
        .unwrap();
    assert_eq!(all.batches.len(), 3);
    assert!(all.batches.iter().all(|b| !b.receipt.execution_available));
}
#[test]
fn forged_unattributed_projection_is_not_historical_authority() {
    let f = Fixture::new();
    let batch = f.prepare();
    let key = run_key(batch.receipt.process_run_id);
    let p = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            p.revision,
            "fixture-unattributed-overwrite",
            &p.value,
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .native_process_history(
            &f.session,
            f.request.project_id,
            batch.receipt.process_run_id
        )
        .is_err());
}

#[test]
fn launch_issued_can_record_native_proof_that_spawn_was_not_attempted() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let issued = f.append(&prepared.receipt, NativeProcessData::LaunchIssued);
    let stopped = f.append(
        &issued,
        NativeProcessData::LaunchNotStarted {
            detail: "Final writer verification failed before spawn invocation".into(),
        },
    );
    let history = f.history(&stopped);
    assert_eq!(history.phase, "launchNotStarted");
    assert!(!history.observation_pending);
    let input = f.input(&stopped, NativeProcessData::LaunchIssued);
    assert!(f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .is_err());
}

fn named(f: &Fixture) -> PrepareNativeProcess {
    let mut r = f.request.clone();
    r.kind = NativeProcessKind::NamedTask;
    r.native_service_session_id = Some(Uuid::new_v4());
    r.definition = Some(NativeTaskDefinition {
        task_id: "package:test".into(),
        version: "a".repeat(64),
    });
    r
}
#[test]
fn named_task_native_owner_and_host_source_are_exact_and_duplicates_keep_original_receipts() {
    let f = Fixture::new();
    let request = named(&f);
    let p = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    let issued = f.append(&p.receipt, NativeProcessData::LaunchIssued);
    let input = f.input(
        &issued,
        NativeProcessData::LeaderExited {
            started_at_ms: 10,
            ended_at_ms: 20,
            duration_ms: 10,
            exit_code: Some(3),
            signal: None,
        },
    );
    assert!(f
        .service
        .append_native_waitid_observation(&f.session, &input)
        .is_err());
    assert!(f
        .service
        .append_packaged_task_observation(&f.session, Uuid::new_v4(), &request.binding, &input)
        .is_err());
    let mut foreign = request.binding.clone();
    foreign.root_generation = "foreign".into();
    assert!(f
        .service
        .append_packaged_task_observation(
            &f.session,
            request.native_service_session_id.unwrap(),
            &foreign,
            &input
        )
        .is_err());
    let receipt = f
        .service
        .append_packaged_task_observation(
            &f.session,
            request.native_service_session_id.unwrap(),
            &request.binding,
            &input,
        )
        .unwrap();
    assert!(
        f.service
            .append_packaged_task_observation(
                &f.session,
                request.native_service_session_id.unwrap(),
                &request.binding,
                &input
            )
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.history(&receipt).observations.last().unwrap().source,
        NativeProcessSource::PackagedTaskHost
    );
    let mut next = request.clone();
    next.request_id = Uuid::new_v4();
    assert!(f.service.prepare_native_process(&f.session, &next).is_ok());
}
#[test]
fn named_task_pending_fence_survives_reopen_and_unknown_never_releases_it() {
    let f = Fixture::new();
    let request = named(&f);
    let p = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    let issued = f.append(&p.receipt, NativeProcessData::LaunchIssued);
    let mut next = request.clone();
    next.request_id = Uuid::new_v4();
    next.native_service_session_id = Some(Uuid::new_v4());
    assert!(f.service.prepare_native_process(&f.session, &next).is_err());
    f.append(
        &issued,
        NativeProcessData::ObservationUnknown {
            detail: "Original host control stream closed".into(),
        },
    );
    assert!(f.service.prepare_native_process(&f.session, &next).is_err());
    let Fixture { dir, service, .. } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[65; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    assert!(service.prepare_native_process(&session, &next).is_err());
    let owner = service
        .store
        .projection_revision_with_ownership(&task_blocker_key(&request.binding).unwrap())
        .unwrap()
        .unwrap()
        .1;
    assert_eq!(
        owner,
        InventoryOwnership::project(request.project_id.to_string())
    );
}
#[test]
fn failed_task_evidence_storage_is_not_acknowledged_or_allowed_to_clear_pending_fence() {
    let f = Fixture::new();
    let request = named(&f);
    let p = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    let issued = f.append(&p.receipt, NativeProcessData::LaunchIssued);
    let key = task_blocker_key(&request.binding).unwrap();
    let existing = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            existing.revision,
            "unattributed-task-fence",
            &existing.value,
            &[],
        )
        .unwrap();
    let input = f.input(
        &issued,
        NativeProcessData::LeaderExited {
            started_at_ms: 10,
            ended_at_ms: 20,
            duration_ms: 10,
            exit_code: Some(0),
            signal: None,
        },
    );
    assert!(f
        .service
        .append_packaged_task_observation(
            &f.session,
            request.native_service_session_id.unwrap(),
            &request.binding,
            &input
        )
        .is_err());
    assert_eq!(f.history(&issued).receipt.revision, 2);
    let mut next = request;
    next.request_id = Uuid::new_v4();
    assert!(f.service.prepare_native_process(&f.session, &next).is_err());
}

#[test]
fn new_observations_require_original_project_lifecycle_generation() {
    let f = Fixture::new();
    let prepared = f.prepare();
    assert_eq!(
        prepared
            .intent
            .as_ref()
            .unwrap()
            .project_lifecycle_generation,
        0
    );
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(f.request.project_id),
        0,
        "fixture-next-active-generation",
        &serde_json::json!({"schema_version":1,"project_id":f.request.project_id,"generation":1,"state":"active"}),
        &[],
        &[],
        &[],
        &codeswitch_storage::CommitInventory::project(&f.request.project_id.to_string(), 0)
    ).unwrap();
    assert!(f
        .service
        .append_native_launcher_observation(
            &f.session,
            &f.input(&prepared.receipt, NativeProcessData::LaunchIssued)
        )
        .is_err());
    assert!(f.prepare().receipt.duplicate);
    assert_eq!(f.history(&prepared.receipt).receipt.revision, 1);
    let mut next = f.request.clone();
    next.request_id = Uuid::new_v4();
    assert_eq!(
        f.service
            .prepare_native_process(&f.session, &next)
            .unwrap()
            .intent
            .unwrap()
            .project_lifecycle_generation,
        1
    );
}

#[test]
fn original_request_lookup_is_read_only_across_selection_filesystem_and_lifecycle_changes() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let other = f.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    f.service
        .open_project_fixture(
            &f.session,
            &crate::service::projects::OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: crate::service::projects::ProjectOpenOperation::Register {
                    name: "Other project".into(),
                    root_path: other.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    let root = std::path::Path::new(&f.request.canonical_cwd);
    std::fs::rename(root, root.with_extension("moved")).unwrap();
    let inspect = || {
        f.service
            .inspect_native_process_request(&f.session, f.request.project_id, f.request.request_id)
            .unwrap()
            .unwrap()
    };
    let (history, live) = inspect();
    assert!(live);
    assert_eq!(
        history.intent.process_run_id,
        prepared.receipt.process_run_id
    );
    assert!(history.observations.is_empty());
    assert_eq!(history.receipt.revision, 1);
    assert!(f
        .service
        .inspect_native_process_request(&f.session, f.request.project_id, Uuid::new_v4())
        .unwrap()
        .is_none());
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(f.request.project_id),
        0,
        "original-lookup-next-lifecycle",
        &serde_json::json!({"schema_version":1,"project_id":f.request.project_id,"generation":1,"state":"active"}),
        &[],
        &[],
        &[],
        &codeswitch_storage::CommitInventory::project(&f.request.project_id.to_string(), 0)
    ).unwrap();
    let (same, live) = inspect();
    assert!(!live);
    assert_eq!(same.receipt.revision, 1);
    assert_eq!(same.intent.project_lifecycle_generation, 0);
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(f.request.project_id),
        1,
        "original-lookup-deleting",
        &serde_json::json!({"schema_version":1,"project_id":f.request.project_id,"generation":2,"state":"deleting"}),
        &[],
        &[],
        &[],
        &codeswitch_storage::CommitInventory::project(&f.request.project_id.to_string(), 0)
    ).unwrap();
    assert!(f
        .service
        .inspect_native_process_request(&f.session, f.request.project_id, f.request.request_id)
        .is_err());
}

#[test]
fn original_request_lookup_after_restart_is_history_only_and_does_not_create_receipts() {
    let f = Fixture::new();
    let prepared = f.prepare();
    let Fixture {
        dir,
        service,
        request,
        ..
    } = f;
    drop(service);
    let service =
        CoordinatorService::new(Store::open(dir.path().join("store.db"), &[65; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let (history, live) = service
        .inspect_native_process_request(&session, request.project_id, request.request_id)
        .unwrap()
        .unwrap();
    assert!(!live);
    assert!(!history.live_core_matches);
    assert_eq!(history.phase, "unknown");
    assert_eq!(
        history.receipt.process_run_id,
        prepared.receipt.process_run_id
    );
    assert_eq!(history.receipt.revision, 1);
    assert!(history.observations.is_empty());
}

#[test]
fn optional_review_preparation_is_independent_of_original_native_process_evidence() {
    use crate::learning::LearningScope;
    use crate::learning_review::{ReviewQueueRequest, ReviewSettingsRequest};
    let f = Fixture::new();
    let project = f.request.project_id;
    f.service
        .set_learning_review_settings(
            &f.session,
            &ReviewSettingsRequest {
                scope: LearningScope {
                    expected_project_id: project,
                    expected_project_revision: f.request.original_project_revision,
                },
                command_id: Uuid::new_v4(),
                expected_revision: 1,
                enabled: true,
            },
        )
        .unwrap();
    // Even genuine current opt-in and lifecycle proofs do not put optional
    // review work on the process persistence/acknowledgement call stack.
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let mut lifecycle = f
            .service
            .store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
            .unwrap();
        for _ in 0..1000 {
            if lifecycle.progress().complete {
                break;
            }
            f.service
                .store
                .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut lifecycle)
                .unwrap();
        }
        assert!(lifecycle.progress().complete);
        let mut setting = f
            .service
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                codeswitch_storage::NativeNamespaceSelection::LearningReviewSettings { project },
            )
            .unwrap()
            .unwrap();
        for _ in 0..1000 {
            if setting.progress().complete {
                break;
            }
            f.service
                .store
                .advance_native_namespace_current_with_dispatch(&gate, &mut setting)
                .unwrap();
        }
        assert!(setting.progress().complete);
    }
    let batch = f.prepare();
    let input = f.input(
        &batch.receipt,
        NativeProcessData::LaunchNotStarted {
            detail: "Original launch was never entered".into(),
        },
    );
    let receipt = f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .unwrap();
    assert_eq!(receipt.revision, 2);
    let original = f
        .service
        .append_native_launcher_observation(&f.session, &input)
        .unwrap();
    assert!(original.duplicate);
    assert_eq!(original.command_id, receipt.command_id);
    let history = f.history(&receipt);
    assert_eq!(history.observations.len(), 1);
    assert_eq!(history.observations[0].event_id, input.event_id);
    assert_eq!(history.observations[0].descendant_settlement, "unverified");
    let queue = f
        .service
        .learning_review_queue(
            &f.session,
            &ReviewQueueRequest {
                project,
                after: 0,
                upper_bound: None,
                limit: 1,
            },
        )
        .unwrap();
    assert!(queue.jobs.is_empty());
    assert_eq!(queue.quota_remaining, Some(3));
    assert!(!queue.execution_available);
}
