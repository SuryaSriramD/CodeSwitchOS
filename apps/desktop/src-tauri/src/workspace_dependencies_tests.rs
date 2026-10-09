use super::*;
use serde::ser::{SerializeSeq, Serializer};
use std::sync::atomic::AtomicUsize;

fn job() -> WorkspacePreparationView {
    let mut job = super::super::tests::job();
    job.snapshot_id = "b".repeat(64);
    job
}
fn request() -> PrepareDependencyRequest {
    let j = job();
    PrepareDependencyRequest {
        preparation: j.request.clone(),
        scope: DependencyScope {
            selection: j.request.selection.clone(),
            expected_project_revision: 1,
            expected_team_revision: 3,
            approved_plan_revision: 1,
            approved_plan_hash: "a".repeat(64),
            producer_assignment_id: Uuid::from_u128(9),
            producer_assignment_generation: 1,
            consumer_assignment_id: j.request.assignment_id,
            consumer_assignment_generation: 1,
        },
        selected: DependencySelectionPin {
            edge_id: Uuid::from_u128(10),
            revision: 1,
            command_id: Uuid::from_u128(11),
            artifact: ArtifactCheckPin {
                artifact_id: Uuid::from_u128(12),
                revision: 1,
                snapshot_id: "c".repeat(64),
                capture_digest: "d".repeat(64),
                archive_digest: "e".repeat(64),
                working_tree_digest: "f".repeat(64),
            },
        },
    }
}
fn entry(waiting: bool, terminal: bool) -> (DependencyEntry, Receiver<()>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (
        DependencyEntry {
            request: request(),
            progress: None,
            waiting,
            terminal,
            retry_sender: sender,
            retries: BTreeMap::new(),
            final_job: None,
        },
        receiver,
    )
}
fn install(executor: &WorkspaceExecutor, waiting: bool, terminal: bool) -> Receiver<()> {
    let (dependency, receiver) = entry(waiting, terminal);
    executor.entries.lock().unwrap().insert(
        job().job_id.to_string(),
        Entry {
            view: WorkspaceExecutorView {
                revision: 1,
                job: job(),
                phase: WorkspaceOwnerPhase::Preparing,
                live: true,
                cancellation_requested: false,
                error: None,
            },
            controls: Some(Controls::default()),
            sender: None,
            cancel_commands: BTreeMap::new(),
            launch_started: true,
            queued_at_revision: None,
            dependency: Some(dependency),
            task: None,
        },
    );
    receiver
}
fn retry() -> DependencyRetryRequest {
    DependencyRetryRequest {
        job_id: job().job_id,
        expected_revision: 1,
        command_id: Uuid::from_u128(30),
    }
}

#[test]
fn metadata_serialization_stops_before_unbounded_escaped_input_is_copied() {
    struct Many<'a>(&'a AtomicUsize);
    impl Serialize for Many<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(10000))?;
            for _ in 0..10000 {
                self.0.fetch_add(1, Ordering::Relaxed);
                seq.serialize_element(&"\n".repeat(500))?;
            }
            seq.end()
        }
    }
    let observed = AtomicUsize::new(0);
    assert!(bounded(&Many(&observed)).is_err());
    assert!(observed.load(Ordering::Relaxed) < 10);
    assert!(bounded(&request()).is_ok());
}
#[test]
fn exact_preparation_identity_includes_scope_and_selected_version() {
    let original = request();
    for n in 0..5 {
        let mut changed = original.clone();
        match n {
            0 => changed.scope.expected_project_revision += 1,
            1 => changed.selected.artifact.archive_digest = "0".repeat(64),
            2 => changed.selected.revision += 1,
            3 => changed.scope.consumer_assignment_generation += 1,
            _ => changed.preparation.command_id.push_str("-changed"),
        }
        assert!(!same(&original, &changed).unwrap());
    }
}
#[test]
fn request_rejects_actor_path_and_unknown_fields() {
    for key in ["actor", "rootPath", "executionAvailable"] {
        let mut value = serde_json::to_value(request()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert(key.into(), serde_json::json!("unexpected"));
        assert!(serde_json::from_value::<PrepareDependencyRequest>(value).is_err());
    }
}
#[test]
fn duplicate_ack_control_never_queues_a_second_advance() {
    let executor = WorkspaceExecutor::default();
    let receiver = install(&executor, true, false);
    let r = retry();
    let first = executor.retry_dependency(r.clone()).unwrap();
    assert!(first.acknowledged);
    assert!(receiver.try_recv().is_ok());
    assert!(executor.retry_dependency(r.clone()).unwrap().acknowledged);
    assert!(receiver.try_recv().is_err());
    let mut changed = r;
    changed.expected_revision += 1;
    assert!(executor.retry_dependency(changed).is_err());
}
#[test]
fn terminal_effect_uncertainty_cannot_queue_any_advance() {
    let executor = WorkspaceExecutor::default();
    let receiver = install(&executor, true, true);
    assert!(executor.retry_dependency(retry()).is_err());
    assert!(receiver.try_recv().is_err());
    let view = executor.dependency_views().unwrap().remove(0);
    assert!(view.terminal_uncertainty && !view.retry_available);
}
#[test]
fn stale_or_ended_owner_does_not_accept_ack_control() {
    let executor = WorkspaceExecutor::default();
    let receiver = install(&executor, true, false);
    let mut stale = retry();
    stale.expected_revision += 1;
    assert!(executor.retry_dependency(stale).is_err());
    executor.finish(&job().job_id.to_string(), true);
    assert!(executor.retry_dependency(retry()).is_err());
    assert!(receiver.try_recv().is_err());
}
#[test]
fn stop_reaches_original_token_while_pending_and_never_claims_quiescence() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, true, false);
    let controls = executor
        .entries
        .lock()
        .unwrap()
        .get(&job().job_id.to_string())
        .unwrap()
        .controls
        .clone()
        .unwrap();
    let ack = executor
        .cancel(WorkspaceCancelInput {
            job_id: job().job_id.to_string(),
            expected_revision: 1,
            command_id: "stop-exact".into(),
        })
        .unwrap();
    assert!(ack.cancellation_requested);
    assert!(controls.helper.is_cancelled());
    assert!(controls.turn.load(Ordering::Acquire));
    assert!(executor.status().unwrap()[0].live);
    assert!(!executor.dependency_views().unwrap()[0].retry_available);
    assert!(executor.retry_dependency(retry()).is_err());
}
#[test]
fn saved_prepared_history_never_creates_dependency_or_live_owner() {
    let executor = WorkspaceExecutor::default();
    let mut saved = job();
    saved.status = WorkspacePreparationStatus::Prepared;
    executor.merge_history(vec![saved]).unwrap();
    assert!(executor.dependency_views().unwrap().is_empty());
    assert!(!executor.status().unwrap()[0].live);
    assert!(executor.retry_dependency(retry()).is_err());
}
#[test]
fn one_pending_control_mailbox_rejects_overlapping_new_commands() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, true, false);
    executor.retry_dependency(retry()).unwrap();
    let mut next = retry();
    next.command_id = Uuid::from_u128(31);
    next.expected_revision = 2;
    assert!(executor.retry_dependency(next).is_err());
}
#[test]
fn dropping_original_mutation_ticket_marks_its_attempt_terminal() {
    let executor = WorkspaceExecutor::new();
    let request = DependencyVersionCommand {
        command_id: Uuid::from_u128(40),
        scope: request().scope,
        expected_revision: 0,
        operation:
            codeswitch_orchestrator::artifact_dependencies::DependencyVersionOperation::Select {
                artifact: request().selected.artifact,
            },
    };
    *executor.dependency_change.lock().unwrap() = Some(DependencyChange {
        request: request.clone(),
        in_flight: true,
    });
    let ticket = ChangeTicket {
        executor: Arc::clone(&executor),
        command_id: request.command_id,
    };
    assert!(
        executor
            .dependency_change
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .in_flight
    );
    drop(ticket);
    assert!(
        !executor
            .dependency_change
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .in_flight
    );
    assert!(same(
        &request,
        &executor
            .dependency_change
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .request
    )
    .unwrap());
}
#[test]
fn duplicate_native_start_keeps_original_callback_and_its_retained_resources() {
    let executor = WorkspaceExecutor::new();
    let entered = Arc::new(AtomicUsize::new(0));
    let held = Arc::new(AtomicUsize::new(0));
    struct Retain(Arc<AtomicUsize>);
    impl Drop for Retain {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let count = Arc::clone(&entered);
    let drop_count = Arc::clone(&held);
    let (dependency, _) = entry(false, false);
    executor
        .launch_kind(job(), Some(dependency), None, move |_, _, controls, _| {
            let _original = Retain(drop_count);
            count.fetch_add(1, Ordering::Relaxed);
            while !controls.turn.load(Ordering::Acquire) {
                thread::sleep(POLL);
            }
            Ok(())
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while entered.load(Ordering::Relaxed) == 0 {
        assert!(Instant::now() < deadline);
        thread::sleep(POLL);
    }
    let (dependency, _) = entry(false, false);
    executor
        .launch_kind(job(), Some(dependency), None, |_, _, _, _| {
            panic!("duplicate owner must never launch")
        })
        .unwrap();
    assert_eq!(entered.load(Ordering::Relaxed), 1);
    assert_eq!(held.load(Ordering::Relaxed), 0);
    executor.cancel_all();
    super::super::tests::wait_ended(&executor);
    assert_eq!(held.load(Ordering::Relaxed), 1);
}
#[test]
fn changed_selection_cannot_replace_existing_owner_request() {
    let executor = WorkspaceExecutor::new();
    let _receiver = install(&executor, false, false);
    let (mut changed, _) = entry(false, false);
    changed.request.selected.artifact.revision = 2;
    assert!(executor
        .launch_kind(job(), Some(changed), None, |_, _, _, _| panic!(
            "no replacement"
        ))
        .is_err());
    assert_eq!(
        executor.dependency_views().unwrap()[0]
            .request
            .selected
            .artifact
            .revision,
        1
    );
}

fn ready_job(executor: &WorkspaceExecutor) -> WorkspacePreparationView {
    let mut entries = executor.entries.lock().unwrap();
    let entry = entries.get_mut(&job().job_id.to_string()).unwrap();
    entry.view.phase = WorkspaceOwnerPhase::Ready;
    entry.view.job.stage =
        codeswitch_orchestrator::workspace_jobs::WorkspacePreparationStage::Prepared;
    entry.view.job.status = WorkspacePreparationStatus::Prepared;
    entry.view.job.revision = 5;
    entry.view.job.clone()
}
#[test]
fn final_job_and_ended_phase_publish_atomically_after_original_scope_returns() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, false, false);
    let mut final_job = ready_job(&executor);
    final_job.revision = 6;
    final_job.status = WorkspacePreparationStatus::OwnerEnded;
    executor
        .retain_final_dependency_job(&final_job.job_id.to_string(), final_job.clone())
        .unwrap();
    let before = executor.dependency_views().unwrap().remove(0);
    assert_eq!(before.owner.phase, WorkspaceOwnerPhase::Ready);
    assert_eq!(
        before.owner.job.status,
        WorkspacePreparationStatus::Prepared
    );
    executor.finish(&final_job.job_id.to_string(), false);
    let after = executor.dependency_views().unwrap().remove(0);
    assert_eq!(after.owner.phase, WorkspaceOwnerPhase::Ended);
    assert_eq!(
        after.owner.job.status,
        WorkspacePreparationStatus::OwnerEnded
    );
    assert!(!after.owner.live);
}
#[test]
fn racing_terminal_history_signals_stop_and_publishes_non_ready_with_job() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, false, false);
    let mut final_job = ready_job(&executor);
    final_job.revision = 6;
    final_job.status = WorkspacePreparationStatus::OwnerEnded;
    let controls = executor
        .entries
        .lock()
        .unwrap()
        .get(&final_job.job_id.to_string())
        .unwrap()
        .controls
        .clone()
        .unwrap();
    executor.merge_history(vec![final_job]).unwrap();
    let after = executor.dependency_views().unwrap().remove(0);
    assert_eq!(
        after.owner.phase,
        WorkspaceOwnerPhase::CancellationRequested
    );
    assert!(after.owner.cancellation_requested && controls.helper.is_cancelled());
    assert_eq!(
        after.owner.job.status,
        WorkspacePreparationStatus::OwnerEnded
    );
    assert!(after.owner.live);
}
#[test]
fn stale_prepared_history_never_signals_stop_or_overwrites_ready_state() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, false, false);
    ready_job(&executor);
    executor.merge_history(vec![job()]).unwrap();
    let after = executor.dependency_views().unwrap().remove(0);
    assert_eq!(after.owner.phase, WorkspaceOwnerPhase::Ready);
    assert_eq!(after.owner.job.status, WorkspacePreparationStatus::Prepared);
    assert!(!after.owner.cancellation_requested);
}
#[test]
fn stop_between_final_job_retention_and_finish_cannot_restore_ready() {
    let executor = WorkspaceExecutor::default();
    let _receiver = install(&executor, false, false);
    let mut final_job = ready_job(&executor);
    final_job.revision = 6;
    final_job.status = WorkspacePreparationStatus::OwnerEnded;
    executor
        .retain_final_dependency_job(&final_job.job_id.to_string(), final_job.clone())
        .unwrap();
    executor
        .cancel(WorkspaceCancelInput {
            job_id: final_job.job_id.to_string(),
            expected_revision: 1,
            command_id: "stop-before-final".into(),
        })
        .unwrap();
    assert_eq!(
        executor.dependency_views().unwrap()[0].owner.phase,
        WorkspaceOwnerPhase::CancellationRequested
    );
    executor.finish(&final_job.job_id.to_string(), false);
    let after = executor.dependency_views().unwrap().remove(0);
    assert_eq!(after.owner.phase, WorkspaceOwnerPhase::Ended);
    assert!(after.owner.cancellation_requested);
    assert!(!after.owner.live);
}

#[test]
fn actual_core_wire_maps_to_exact_path_free_desktop_fixture() {
    use codeswitch_orchestrator::{
        artifact_dependencies::DependencyVersionRecord, worker_artifact::WorkerArtifactRecord,
    };
    use serde::de::DeserializeOwned;
    use serde_json::{json, Value};
    fn parse<T: DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }
    fn receipt(value: &Value) -> DependencyVersionReceipt {
        DependencyVersionReceipt {
            record: parse::<DependencyVersionRecord>(&value["record"]),
            source: parse(&value["source"]),
            duplicate: value["duplicate"].as_bool().unwrap(),
        }
    }
    fn status(value: &Value) -> DependencyVersionView {
        DependencyVersionView {
            receipt: Some(receipt(&value["receipt"])),
            selected_input_current: value["selectedInputCurrent"].as_bool().unwrap(),
            consumption_required: value["consumptionRequired"].as_bool().unwrap(),
            execution_available: value["executionAvailable"].as_bool().unwrap(),
        }
    }
    let original = include_str!("../fixtures/dependency-core-wire.json");
    let core: Value = serde_json::from_str(original).unwrap();
    assert_eq!(core["format"], "codeswitch-dependency-wire-audit-v1");
    assert_eq!(core["nativeQualification"], false);
    assert_eq!(core["providerCalls"], false);
    let scope: DependencyScope = parse(&core["scope"]);
    let initial: WorkspacePreparationView = parse(&core["initialJob"]);
    let prepared: WorkspacePreparationView = parse(&core["preparedJob"]);
    let ended: WorkspacePreparationView = parse(&core["endedJob"]);
    let selected = receipt(&core["selectionReceipt"]);
    let request = PrepareDependencyRequest {
        preparation: initial.request.clone(),
        scope: scope.clone(),
        selected: selected.record.selection.clone(),
    };
    let live_record: ArtifactConsumptionRecord = parse(&core["livePreparedProgress"]["record"]);
    assert_eq!(core["livePreparedProgress"]["historyOnly"], false);
    assert_eq!(core["livePreparedProgress"]["persistencePending"], false);
    assert_eq!(
        core["livePreparedProgress"]["reconciliationRequired"],
        false
    );
    let live = ConsumptionSummary::record(&live_record, false, None);
    let saved: ArtifactConsumptionRecord = parse(&core["consumptionHistory"]["record"]);
    let history = ConsumptionSummary::record(
        &saved,
        true,
        Some(parse(&core["consumptionHistory"]["source"])),
    );
    assert_eq!(
        core["consumptionHistory"],
        core["withdrawnConsumptionHistory"]
    );
    let items: Vec<_> = core["producerArtifactPage"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| {
            let record: WorkerArtifactRecord = parse(&value["record"]);
            DependencyArtifact {
                pin: ArtifactCheckPin::from_record(&record),
                job_id: record.source.job.job_id,
                workspace_id: record.source.job.workspace_id,
                file_count: record.file_count(),
                raw_bytes: record.raw_bytes(),
                lifecycle_settled: value["lifecycleSettled"].as_bool().unwrap(),
            }
        })
        .collect();
    assert_eq!(items.len(), 2);
    assert!(items[0].pin.revision > request.selected.artifact.revision);
    let workspace = items[0].workspace_id;
    let titles: Vec<(Uuid, String)> = parse(&core["assignmentTitles"]);
    let title = |id| {
        titles
            .iter()
            .find(|(assignment, _)| *assignment == id)
            .unwrap()
            .1
            .clone()
    };
    for (_, title) in &titles {
        assert!(
            title.contains('\n')
                && title.contains('\t')
                && title.contains("café")
                && title.contains('雪')
        );
    }
    let overview = |view| DependencyOverview {
        project_id: scope.selection.expected_project_id,
        project_revision: scope.expected_project_revision,
        edges: vec![DependencyEdgeView {
            scope: scope.clone(),
            producer_title: title(scope.producer_assignment_id),
            consumer_title: title(scope.consumer_assignment_id),
            producer_workspace_id: Some(workspace),
            consumer_job_id: Some(ended.job_id),
            capture_selection_revision: initial.request.expected_capture_selection_revision,
            status: status(view),
            consumption: Some(history.clone()),
        }],
        execution_available: false,
    };
    // These are data-only Entry DTOs around actual retained core observations,
    // not reconstruction of a native owner or a claim of desktop execution.
    let (mut entry, _receiver) = entry(false, false);
    entry.request = request.clone();
    entry.progress = Some(live);
    let owner = |job, revision, phase, live, cancellation_requested| WorkspaceExecutorView {
        revision,
        job,
        phase,
        live,
        cancellation_requested,
        error: None,
    };
    let ready = entry.view(&owner(prepared, 8, WorkspaceOwnerPhase::Ready, true, false));
    let finished = entry.view(&owner(
        ended.clone(),
        9,
        WorkspaceOwnerPhase::Ended,
        false,
        true,
    ));
    use sha2::{Digest, Sha256};
    let core_hash = format!("{:x}", Sha256::digest(original.as_bytes()));
    let mapped = json!({
        "format": "codeswitch-dependency-desktop-wire-v1",
        "coreFixtureSha256": core_hash,
        "selectionCommand": selected.record.command,
        "selectionReceipt": selected,
        "withdrawalCommand": receipt(&core["withdrawalReceipt"]).record.command,
        "withdrawalReceipt": receipt(&core["withdrawalReceipt"]),
        "overview": overview(&core["selectionStatus"]),
        "withdrawnOverview": overview(&core["withdrawalStatus"]),
        "artifactRequest": DependencyArtifactsRequest { scope: scope.clone(), before_revision: None },
        "artifacts": DependencyArtifactsView {
            scope: scope.clone(), workspace_id: Some(workspace), items,
            next_before_revision: parse(&core["producerArtifactPage"]["nextBeforeRevision"]), execution_available: false,
        },
        "prepareRequest": request,
        "readyOwner": ready,
        "endedOwner": finished,
        "history": history,
    });
    let expected: Value = serde_json::from_str(include_str!(
        "../../src/fixtures/dependency-native-wire.json"
    ))
    .unwrap();
    assert_eq!(mapped, expected);
    assert!(!serde_json::to_string(&mapped)
        .unwrap()
        .contains("/private/"));
}

#[test]
fn retained_native_ack_is_visible_without_preparation_retry_or_new_task() {
    let owner = WorkspaceExecutor::new();
    let _receiver = install(&owner, false, false);
    let id = job().job_id.to_string();
    owner.dependency_session_fenced(&id, true).unwrap();
    let view = owner.dependency_views().unwrap().remove(0);
    assert_eq!(
        view.owner.phase,
        WorkspaceOwnerPhase::ReconciliationRequired
    );
    assert!(view.owner.live && view.acknowledgement_pending && view.terminal_uncertainty);
    assert!(!view.retry_available && !view.execution_available);
    assert!(owner
        .retry_dependency(DependencyRetryRequest {
            expected_revision: view.owner.revision,
            ..retry()
        })
        .is_err());
    assert!(owner
        .submit_worker(
            &id,
            Box::new(|_, _, _| panic!("fenced session cannot run again"))
        )
        .is_err());
    owner.dependency_session_fenced(&id, false).unwrap();
    assert!(owner.dependency_views().unwrap()[0].acknowledgement_pending);
}

#[test]
fn dependency_attempt_fence_does_not_clear_or_impersonate_session_stop() {
    let controls = Controls::default();
    controls.attempt.store(true, Ordering::Release);
    assert!(!controls.turn.load(Ordering::Acquire));
    assert!(!controls.helper.is_cancelled());
    controls.cancel();
    assert!(controls.turn.load(Ordering::Acquire));
    assert!(controls.attempt.load(Ordering::Acquire));
    assert!(controls.helper.is_cancelled());
    controls.cancel();
    assert!(controls.turn.load(Ordering::Acquire));
}

#[test]
fn retained_session_wait_keeps_lock_and_status_available_until_exact_stop() {
    use fs2::FileExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("retained.lock");
    let lock = File::create(&path).unwrap();
    lock.try_lock_exclusive().unwrap();
    let contender = File::options().read(true).write(true).open(&path).unwrap();
    let owner = WorkspaceExecutor::new();
    let initial = job();
    let id = initial.job_id.to_string();
    let (dependency, _retry) = entry(false, false);
    let (entered, reached) = mpsc::channel();
    owner
        .launch_kind(
            initial,
            Some(dependency),
            None,
            move |executor, id, controls, _receiver| {
                let _original_lock = lock;
                controls.attempt.store(true, Ordering::Release);
                executor.dependency_session_fenced(&id, false)?;
                entered.send(()).unwrap();
                wait_for_session_stop(&controls);
                Err(RECONCILE.into())
            },
        )
        .unwrap();
    reached.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(contender.try_lock_exclusive().is_err());
    let view = owner.dependency_views().unwrap().remove(0);
    assert!(view.owner.live && !view.owner.cancellation_requested);
    assert_eq!(
        view.owner.phase,
        WorkspaceOwnerPhase::ReconciliationRequired
    );
    let request = WorkspaceCancelInput {
        job_id: id,
        expected_revision: 1,
        command_id: "retained-stop".into(),
    };
    assert!(
        owner
            .cancel(request.clone())
            .unwrap()
            .cancellation_requested
    );
    assert!(owner.cancel(request).unwrap().cancellation_requested);
    let ended = super::super::tests::wait_ended(&owner);
    assert!(!ended.live && ended.cancellation_requested);
    contender.try_lock_exclusive().unwrap();
}

#[test]
fn pre_ready_failure_retains_only_recovery_state_and_cannot_publish_ready() {
    let owner = WorkspaceExecutor::new();
    let _retry = install(&owner, false, false);
    let id = job().job_id.to_string();
    owner.dependency_session_fenced(&id, false).unwrap();
    let view = owner.dependency_views().unwrap().remove(0);
    assert!(view.consumption.is_none());
    assert!(view.terminal_uncertainty && view.owner.live);
    assert!(!view.execution_available && !view.retry_available);
    assert_eq!(
        view.owner.phase,
        WorkspaceOwnerPhase::ReconciliationRequired
    );
}

#[test]
fn only_explicit_worker_task_opts_into_retention_and_separate_attempt_control() {
    let controls = Controls::default();
    let ordinary = QueuedWorkspaceTask::Ordinary(Box::new(|_, _, _| Ok(())));
    assert!(!ordinary.retained_worker());
    assert!(Arc::ptr_eq(
        &ordinary.cancellation(&controls),
        &controls.turn
    ));
    let worker = QueuedWorkspaceTask::Worker(Box::new(|_, _, _| Ok(())));
    assert!(worker.retained_worker());
    assert!(Arc::ptr_eq(
        &worker.cancellation(&controls),
        &controls.attempt
    ));
    assert!(!Arc::ptr_eq(
        &worker.cancellation(&controls),
        &controls.turn
    ));
}
