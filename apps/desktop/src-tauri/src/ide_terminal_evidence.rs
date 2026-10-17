//! Bounded native-only process metadata delivery. Pending observations retry with
//! their exact identity when a subsequent native observation arrives, never by
//! re-running the process. The final pending state stays explicit in the view.
use super::*;
use codeswitch_orchestrator::native_process_evidence::{
    AppendNativeProcessObservation, NativeProcessData, NativeProcessReceipt, PrepareNativeProcess,
    MAX_OBSERVATIONS,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalEvidenceView {
    pub request_id: Uuid,
    pub process_run_id: Uuid,
    pub receipt: NativeProcessReceipt,
    pub persistence: &'static str,
    pub pending_observations: usize,
    pub detail: Option<String>,
    pub execution_available: bool,
}
pub(super) struct TerminalEvidence {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    request_id: Uuid,
    receipt: NativeProcessReceipt,
    pending: VecDeque<AppendNativeProcessObservation>,
    detail: Option<String>,
    review: Option<ReviewDelivery>,
}
struct ReviewDelivery {
    backend: Backend,
    registry: Arc<review_enqueue::Registry>,
    resources: Option<Arc<crate::native_activity::resources::Resources>>,
    parent_stop: Arc<AtomicBool>,
}
impl TerminalEvidence {
    pub(super) fn prepare(backend: &Backend, input: &PrepareNativeProcess) -> Result<Self, String> {
        let batch = backend
            .service
            .prepare_native_process(&backend.session, input)
            .map_err(err)?;
        if batch.receipt.duplicate {
            return Err(format!("Terminal request was already retained as process {}. Inspect its history; this request will not launch again.",batch.receipt.process_run_id));
        }
        Ok(Self {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            request_id: input.request_id,
            receipt: batch.receipt,
            pending: VecDeque::new(),
            detail: None,
            review: None,
        })
    }
    pub(super) fn attach_reviews(
        &mut self,
        backend: &Backend,
        registry: Arc<review_enqueue::Registry>,
        original: &OriginalStart,
    ) {
        let resources = match original
            .activity
            .as_ref()
            .map(|owner| owner.resources())
            .transpose()
        {
            Ok(resources) => resources,
            Err(_) => return, // Optional metadata must not fail process persistence.
        };
        let Ok(lock) = backend._lock.try_clone() else {
            return;
        };
        self.review = Some(ReviewDelivery {
            backend: Backend {
                service: Arc::clone(&backend.service),
                session: Arc::clone(&backend.session),
                _lock: lock,
            },
            registry,
            resources,
            parent_stop: Arc::clone(&original.stop),
        });
    }
    pub(super) fn run_id(&self) -> Uuid {
        self.receipt.process_run_id
    }
    pub(super) fn record(&mut self, data: NativeProcessData) -> Result<(), String> {
        if self.pending.len() + self.receipt.revision as usize > MAX_OBSERVATIONS {
            let detail =
                "Process metadata bound reached; inspect retained evidence without replay."
                    .to_string();
            self.detail = Some(detail.clone());
            return Err(detail);
        }
        let observed_at_ms = match terminal_timestamp_ms() {
            Ok(value) => value,
            Err(error) => {
                let detail = format!("Process observation time is unavailable: {error}");
                self.detail = Some(detail.clone());
                return Err(detail);
            }
        };
        self.pending.push_back(AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: self.receipt.project_id,
            process_run_id: self.receipt.process_run_id,
            expected_revision: self.receipt.revision + self.pending.len() as u64,
            observed_at_ms,
            data,
        });
        self.flush_pending()
    }
    pub(super) fn flush_pending(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return self.detail.clone().map_or(Ok(()), Err);
        }
        while let Some(input) = self.pending.front() {
            let result = if matches!(input.data, NativeProcessData::LeaderExited { .. }) {
                self.service
                    .append_native_waitid_observation(&self.session, input)
            } else {
                self.service
                    .append_native_launcher_observation(&self.session, input)
            };
            match result {
                Ok(receipt) => {
                    if matches!(
                        input.data,
                        NativeProcessData::LeaderExited { .. }
                            | NativeProcessData::LaunchNotStarted { .. }
                            | NativeProcessData::SpawnFailed { .. }
                    ) {
                        if let Some(review) = &self.review {
                            // Optional capacity/error cannot delay process evidence publication.
                            let _optional_review = review.registry.submit(
                                &review.backend,
                                review.resources.clone(),
                                Arc::clone(&review.parent_stop),
                                &receipt,
                            );
                        }
                    }
                    self.receipt = receipt;
                    self.pending.pop_front();
                }
                Err(error) => {
                    let detail = format!(
                        "Process observation persistence is pending: {}",
                        codeswitch_storage::redact_text(&error.to_string())
                    );
                    self.detail = Some(detail.clone());
                    return Err(detail);
                }
            }
        }
        self.detail = None;
        Ok(())
    }
    pub(super) fn view(&self) -> TerminalEvidenceView {
        TerminalEvidenceView {
            request_id: self.request_id,
            process_run_id: self.receipt.process_run_id,
            receipt: self.receipt.clone(),
            persistence: if self.pending.is_empty() && self.detail.is_none() {
                "retained"
            } else {
                "pending"
            },
            pending_observations: self.pending.len(),
            detail: self.detail.clone(),
            execution_available: false,
        }
    }
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty() || self.detail.is_some()
    }
}

/// Post-spawn observations have immutable identity before entering the bounded
/// queue. Metadata persistence never runs on the native process-control waiter.
struct QueuedTerminalObservation {
    event_id: Uuid,
    expected_revision: u64,
    observed_at_ms: u64,
    data: NativeProcessData,
}
pub(super) struct TerminalEvidenceSender {
    sender: std::sync::mpsc::SyncSender<QueuedTerminalObservation>,
    owner: Arc<Terminal>,
    next_revision: u64,
    worker: std::thread::JoinHandle<()>,
}
impl TerminalEvidenceSender {
    // There is no child on these paths. Retain the actual failed-start metadata
    // before returning the rejection; Stop still uses only its atomic owner.
    pub(super) fn finish_before_launch(self) -> Result<(), String> {
        let Self { sender, worker, .. } = self;
        drop(sender);
        worker
            .join()
            .map_err(|_| "Native process metadata worker ended unexpectedly".into())
    }
    pub(super) fn observe(&mut self, data: NativeProcessData) -> Result<Uuid, String> {
        if self.next_revision > MAX_OBSERVATIONS as u64 {
            self.owner.metadata_failed.store(true, Ordering::SeqCst);
            return Err("Native process metadata bound reached; observation is incomplete".into());
        }
        let observed_at_ms = match terminal_timestamp_ms() {
            Ok(value) => value,
            Err(error) => {
                self.owner.metadata_failed.store(true, Ordering::SeqCst);
                return Err(error);
            }
        };
        let observation = QueuedTerminalObservation {
            event_id: Uuid::new_v4(),
            expected_revision: self.next_revision,
            observed_at_ms,
            data,
        };
        self.next_revision += 1;
        self.owner.metadata_enqueued.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut output) = self.owner.output.lock() {
            if let Some(evidence) = &mut output.evidence {
                evidence.persistence = "pending";
                evidence.pending_observations = self
                    .owner
                    .metadata_enqueued
                    .load(Ordering::SeqCst)
                    .saturating_sub(self.owner.metadata_retained.load(Ordering::SeqCst));
            }
        }
        let event_id = observation.event_id;
        if self.sender.try_send(observation).is_err() {
            self.owner.metadata_failed.store(true, Ordering::SeqCst);
            return Err(
                "Native process metadata delivery is unavailable; outcome remains incomplete"
                    .into(),
            );
        }
        Ok(event_id)
    }
}
#[cfg(test)]
pub(super) fn start_delivery(
    owner: Arc<Terminal>,
    evidence: TerminalEvidence,
) -> TerminalEvidenceSender {
    try_start_delivery(owner, evidence).expect("fixture metadata worker")
}
pub(super) fn try_start_delivery(
    owner: Arc<Terminal>,
    evidence: TerminalEvidence,
) -> Result<TerminalEvidenceSender, String> {
    let initial_revision = evidence.receipt.revision;
    let retained = Arc::new(Mutex::new(Some(evidence)));
    let delivery = Arc::clone(&retained);
    let (sender, receiver) =
        std::sync::mpsc::sync_channel::<QueuedTerminalObservation>(MAX_OBSERVATIONS);
    let recipient = Arc::clone(&owner);
    let worker = std::thread::Builder::new()
        .name("terminal-evidence".into())
        .spawn(move || {
            let Some(mut evidence) = delivery
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            else {
                return;
            };
            while let Ok(observation) = receiver.recv() {
                let expected = evidence.receipt.revision + evidence.pending.len() as u64;
                if observation.expected_revision != expected
                    || evidence.pending.len() >= MAX_OBSERVATIONS
                {
                    recipient.metadata_failed.store(true, Ordering::SeqCst);
                    evidence.detail =
                        Some("Original native metadata sequence is inconsistent".into());
                } else {
                    evidence.pending.push_back(AppendNativeProcessObservation {
                        event_id: observation.event_id,
                        project_id: evidence.receipt.project_id,
                        process_run_id: evidence.run_id(),
                        expected_revision: observation.expected_revision,
                        observed_at_ms: observation.observed_at_ms,
                        data: observation.data,
                    });
                    let _ = evidence.flush_pending();
                    recipient.metadata_retained.store(
                        evidence.receipt.revision.saturating_sub(initial_revision) as usize,
                        Ordering::SeqCst,
                    );
                }
                recipient.publish_evidence_view(evidence.view());
            }
            retain_delivery_owner(&recipient, evidence);
        });
    let worker = match worker {
        Ok(worker) => worker,
        Err(error) => {
            let evidence = retained
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            *owner
                .pending_evidence
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = evidence;
            return Err(format!(
                "Native process metadata worker could not start: {error}"
            ));
        }
    };
    Ok(TerminalEvidenceSender {
        sender,
        owner,
        next_revision: initial_revision,
        worker,
    })
}

fn retain_delivery_owner(owner: &Terminal, evidence: TerminalEvidence) {
    owner.publish_evidence_view(evidence.view());
    // A completed async delivery still belongs to the original request until
    // its unknown/pending view is explicitly recovered. Polling is read-only.
    if evidence.pending() || owner.awaiting_original_metadata_recovery() {
        if let Ok(mut pending) = owner.pending_evidence.lock() {
            *pending = Some(evidence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;

    fn prepared(f: &Fixture) -> TerminalEvidence {
        let resolved = f.backend.resolve(&f.scope).unwrap();
        let mut evidence = TerminalEvidence::prepare(
            &f.backend,
            &PrepareNativeProcess {
                request_id: Uuid::new_v4(),
                project_id: f.scope.expected_project_id,
                original_project_revision: f.scope.expected_project_revision,
                binding: resolved.binding,
                kind: NativeProcessKind::PtyShell,
                canonical_cwd: resolved.root.to_str().unwrap().into(),
                program: "/bin/sh".into(),
                args: vec!["-l".into()],
                definition: None,
                native_service_session_id: None,
            },
        )
        .unwrap();
        evidence.record(NativeProcessData::LaunchIssued).unwrap();
        evidence
            .record(NativeProcessData::SpawnObserved {
                started_at_ms: terminal_timestamp_ms().unwrap(),
            })
            .unwrap();
        evidence
    }
    fn final_observation(evidence: &TerminalEvidence) -> TerminalObservation {
        let history = evidence
            .service
            .native_process_history(
                &evidence.session,
                evidence.receipt.project_id,
                evidence.run_id(),
            )
            .unwrap();
        let started_at_ms = history
            .observations
            .iter()
            .find_map(|observation| match observation.data {
                NativeProcessData::SpawnObserved { started_at_ms } => Some(started_at_ms),
                _ => None,
            })
            .unwrap();
        let now = terminal_timestamp_ms().unwrap();
        TerminalObservation {
            started_at_ms,
            ended_at_ms: Some(now),
            duration_ms: Some(0),
            exit_code: Some(0),
            signal: None,
            command_coverage: "unstructured",
            output_coverage: "partial",
        }
    }
    fn final_input(
        evidence: &TerminalEvidence,
        observation: &TerminalObservation,
    ) -> AppendNativeProcessObservation {
        AppendNativeProcessObservation {
            event_id: Uuid::new_v4(),
            project_id: evidence.receipt.project_id,
            process_run_id: evidence.run_id(),
            expected_revision: evidence.receipt.revision,
            observed_at_ms: terminal_timestamp_ms().unwrap(),
            data: NativeProcessData::LeaderExited {
                started_at_ms: observation.started_at_ms,
                ended_at_ms: observation.ended_at_ms.unwrap(),
                duration_ms: observation.duration_ms.unwrap(),
                exit_code: observation.exit_code,
                signal: observation.signal.clone(),
            },
        }
    }
    fn retained_owner(
        f: &Fixture,
        evidence: TerminalEvidence,
        observation: TerminalObservation,
        settled: bool,
    ) -> Arc<Terminal> {
        let pair = native_pty_system().openpty(size(24, 80).unwrap()).unwrap();
        let input = pair.master.take_writer().unwrap();
        drop(pair.slave);
        let view = evidence.view();
        Arc::new(Terminal {
            activity: None,
            metadata_enqueued: AtomicUsize::new(1),
            metadata_retained: AtomicUsize::new(0),
            metadata_failed: AtomicBool::new(false),
            pending_evidence: Mutex::new(Some(evidence)),
            settlement_confirmed: AtomicBool::new(settled),
            original_scope: f.scope.clone(),
            original_rows: 24,
            original_cols: 80,
            core_instance: f.backend.session.instance(),
            core_generation: f.backend.session.generation(),
            project_id: f.scope.expected_project_id,
            request_id: view.request_id,
            binding: f.backend.resolve(&f.scope).unwrap().binding,
            id: view.process_run_id,
            root: f.root.clone(),
            output: Mutex::new(TerminalOutput {
                chunks: VecDeque::new(),
                bytes: 0,
                sequence: 0,
                phase: "unknown".into(),
                message: None,
                observation,
                evidence: Some(view),
            }),
            input: Mutex::new(input),
            pty: Mutex::new(pair.master),
            stop: Arc::new(AtomicBool::new(false)),
            done: AtomicBool::new(true),
        })
    }
    fn register(broker: &IdeWorkspaceBroker, owner: &Arc<Terminal>) {
        broker
            .sessions
            .lock()
            .unwrap()
            .insert(owner.id, Arc::clone(owner));
        broker
            .observed
            .lock()
            .unwrap()
            .insert((owner.project_id, owner.request_id), Arc::downgrade(owner));
    }

    #[test]
    fn exact_original_retry_drains_retained_final_event_without_replay_or_settlement_invention() {
        for (already_committed, native_settled) in [(false, true), (true, true), (true, false)] {
            let f = Fixture::new();
            let broker = IdeWorkspaceBroker::default();
            let mut evidence = prepared(&f);
            let observation = final_observation(&evidence);
            let input = final_input(&evidence, &observation);
            if already_committed {
                f.backend
                    .service
                    .append_native_waitid_observation(&f.backend.session, &input)
                    .unwrap();
            }
            let old_revision = evidence.receipt.revision;
            evidence.pending.push_back(input.clone());
            evidence.detail = Some("Original final observation delivery was interrupted".into());
            let owner = retained_owner(&f, evidence, observation.clone(), native_settled);
            register(&broker, &owner);
            let before = broker
                .inspect_request(
                    &f.backend,
                    TerminalRequestInspectInput {
                        project_id: owner.project_id,
                        request_id: owner.request_id,
                    },
                )
                .unwrap();
            assert_eq!(
                before.terminal.unwrap().evidence.unwrap().receipt.revision,
                old_revision
            );
            assert_eq!(
                owner
                    .pending_evidence
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .pending
                    .front()
                    .unwrap()
                    .event_id,
                input.event_id
            );
            let mut changed = TerminalStart {
                request_id: owner.request_id,
                scope: f.scope.clone(),
                rows: 30,
                cols: 80,
            };
            assert!(broker
                .start(f.backend(), changed)
                .unwrap_err()
                .contains("dimensions"));
            changed = TerminalStart {
                request_id: owner.request_id,
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            };
            let recovered = broker.start(f.backend(), changed).unwrap();
            assert_eq!(recovered.session_id, owner.id);
            assert_eq!(
                recovered.phase,
                if native_settled { "exited" } else { "unknown" }
            );
            assert_eq!(recovered.observation.ended_at_ms, observation.ended_at_ms);
            assert_eq!(recovered.observation.exit_code, observation.exit_code);
            assert_eq!(
                recovered.evidence.as_ref().unwrap().receipt.revision,
                old_revision + 1
            );
            assert_eq!(recovered.evidence.unwrap().persistence, "retained");
            assert!(owner.pending_evidence.lock().unwrap().is_none());
            let history = f
                .backend
                .service
                .native_process_history(&f.backend.session, owner.project_id, owner.id)
                .unwrap();
            assert_eq!(history.observations.len(), 3);
            assert_eq!(
                history.observations.last().unwrap().event_id,
                input.event_id
            );
            owner.flush_original_metadata().unwrap();
            assert_eq!(
                f.backend
                    .service
                    .native_process_history(&f.backend.session, owner.project_id, owner.id)
                    .unwrap()
                    .receipt
                    .revision,
                old_revision + 1
            );
        }
    }

    #[test]
    fn final_pending_metadata_keeps_its_copy_owner_and_rejects_new_request_without_launch() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let mut evidence = prepared(&f);
        let observation = final_observation(&evidence);
        evidence
            .pending
            .push_back(final_input(&evidence, &observation));
        let owner = retained_owner(&f, evidence, observation, true);
        register(&broker, &owner);
        let rejected_request = Uuid::new_v4();
        let retry = || TerminalStart {
            request_id: rejected_request,
            scope: f.scope.clone(),
            rows: 24,
            cols: 80,
        };
        let command = || {
            let mut command = CommandBuilder::new("/bin/sh");
            command.args(["-c", "printf wrong > unexpected-launch"]);
            command
        };
        assert!(broker
            .start_command(f.backend(), retry(), command())
            .is_err());
        assert!(broker.sessions.lock().unwrap().contains_key(&owner.id));
        assert!(owner.pending_evidence.lock().unwrap().is_some());
        owner.flush_original_metadata().unwrap();
        assert!(broker
            .start_command(f.backend(), retry(), command())
            .unwrap_err()
            .contains("will not launch again"));
        let rejected = f
            .backend
            .service
            .inspect_native_process_request(&f.backend.session, owner.project_id, rejected_request)
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(rejected.phase, "launchNotStarted");
        assert_eq!(rejected.observations.len(), 1);
        assert!(!f.root.join("unexpected-launch").exists());
    }

    #[test]
    fn original_stop_uses_only_live_owner_even_when_output_metadata_and_start_are_locked() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let evidence = prepared(&f);
        let observation = final_observation(&evidence);
        let owner = retained_owner(&f, evidence, observation, false);
        owner.done.store(false, Ordering::SeqCst);
        register(&broker, &owner);
        let _start = broker.sessions.lock().unwrap();
        let _metadata = owner.pending_evidence.lock().unwrap();
        let _output = owner.output.lock().unwrap();
        let stopped = broker
            .stop_original(TerminalRequestInspectInput {
                project_id: owner.project_id,
                request_id: owner.request_id,
            })
            .unwrap();
        assert!(stopped.found && stopped.stop_requested);
        assert!(!stopped.execution_available);
        assert!(owner.stop.load(Ordering::SeqCst));
        let absent = broker
            .stop_original(TerminalRequestInspectInput {
                project_id: owner.project_id,
                request_id: Uuid::new_v4(),
            })
            .unwrap();
        assert!(!absent.found && !absent.stop_requested && !absent.execution_available);
        owner.done.store(true, Ordering::SeqCst);
    }

    #[test]
    fn actual_channel_waits_for_store_without_blocking_original_stop_and_recovers_exact_event() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let evidence = prepared(&f);
        let observation = final_observation(&evidence);
        let pending_revision = evidence.receipt.revision;
        let owner = retained_owner(&f, evidence, observation.clone(), true);
        owner.metadata_enqueued.store(0, Ordering::SeqCst);
        owner.done.store(false, Ordering::SeqCst);
        register(&broker, &owner);
        let evidence = owner.pending_evidence.lock().unwrap().take().unwrap();
        // A second real Store handle shares the database's dispatch gate.
        let held_store =
            codeswitch_storage::Store::open(f.root.parent().unwrap().join("state.db"), &[71; 32])
                .unwrap();
        let gate = held_store.dispatch_guard().unwrap();
        let mut delivery = start_delivery(Arc::clone(&owner), evidence);
        let queued_event = delivery
            .observe(NativeProcessData::LeaderExited {
                started_at_ms: observation.started_at_ms,
                ended_at_ms: observation.ended_at_ms.unwrap(),
                duration_ms: observation.duration_ms.unwrap(),
                exit_code: observation.exit_code,
                signal: observation.signal.clone(),
            })
            .unwrap();
        let before = owner.view(0).unwrap();
        assert_eq!(before.evidence.as_ref().unwrap().persistence, "pending");
        assert_eq!(before.evidence.unwrap().receipt.revision, pending_revision);
        let started = Instant::now();
        let stopped = broker
            .stop_original(TerminalRequestInspectInput {
                project_id: owner.project_id,
                request_id: owner.request_id,
            })
            .unwrap();
        assert!(stopped.found && stopped.stop_requested && !stopped.execution_available);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(owner.stop.load(Ordering::SeqCst));
        assert_eq!(owner.metadata_retained.load(Ordering::SeqCst), 0);
        owner.done.store(true, Ordering::SeqCst);
        drop(delivery);
        drop(gate);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if owner.pending_evidence.lock().unwrap().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Original async evidence owner was not retained"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let history = f
            .backend
            .service
            .native_process_history(&f.backend.session, owner.project_id, owner.id)
            .unwrap();
        assert_eq!(history.receipt.revision, pending_revision + 1);
        assert_eq!(history.observations.last().unwrap().event_id, queued_event);
        assert_eq!(
            owner.view(0).unwrap().evidence.unwrap().receipt.revision,
            pending_revision
        );
        let recovered = broker
            .start(
                f.backend(),
                TerminalStart {
                    request_id: owner.request_id,
                    scope: f.scope.clone(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        assert_eq!(recovered.phase, "exited");
        assert_eq!(recovered.evidence.as_ref().unwrap().persistence, "retained");
        assert_eq!(
            recovered.evidence.unwrap().receipt.revision,
            pending_revision + 1
        );
        assert_eq!(recovered.observation.ended_at_ms, observation.ended_at_ms);
        let unchanged = f
            .backend
            .service
            .native_process_history(&f.backend.session, owner.project_id, owner.id)
            .unwrap();
        assert_eq!(
            unchanged.observations.last().unwrap().event_id,
            queued_event
        );
        assert_eq!(unchanged.observations.len(), history.observations.len());
    }

    #[test]
    fn late_success_after_native_exit_keeps_pending_receipt_until_exact_original_retry() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let mut evidence = prepared(&f);
        let observation = final_observation(&evidence);
        let input = final_input(&evidence, &observation);
        let pending_revision = evidence.receipt.revision;
        evidence.pending.push_back(input.clone());
        let owner = retained_owner(&f, evidence, observation.clone(), true);
        register(&broker, &owner);
        let mut evidence = owner.pending_evidence.lock().unwrap().take().unwrap();
        evidence.flush_pending().unwrap();
        owner.metadata_retained.store(1, Ordering::SeqCst);
        retain_delivery_owner(&owner, evidence);
        for _ in 0..2 {
            let view = owner.view(0).unwrap();
            assert_eq!(view.phase, "unknown");
            assert_eq!(view.evidence.as_ref().unwrap().persistence, "pending");
            assert_eq!(view.evidence.unwrap().receipt.revision, pending_revision);
            let inspected = broker
                .inspect_request(
                    &f.backend,
                    TerminalRequestInspectInput {
                        project_id: owner.project_id,
                        request_id: owner.request_id,
                    },
                )
                .unwrap();
            assert_eq!(
                inspected.history.unwrap().receipt.revision,
                pending_revision + 1
            );
            let live = inspected.terminal.unwrap();
            assert_eq!(live.phase, "unknown");
            assert_eq!(live.evidence.unwrap().receipt.revision, pending_revision);
        }
        assert!(owner.pending_evidence.lock().unwrap().is_some());
        assert!(owner.evidence_pending());
        let recovered = broker
            .start(
                f.backend(),
                TerminalStart {
                    request_id: owner.request_id,
                    scope: f.scope.clone(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        assert_eq!(recovered.phase, "exited");
        assert_eq!(recovered.observation.ended_at_ms, observation.ended_at_ms);
        assert_eq!(recovered.observation.exit_code, observation.exit_code);
        assert_eq!(
            recovered.evidence.as_ref().unwrap().receipt.revision,
            pending_revision + 1
        );
        assert_eq!(recovered.evidence.unwrap().persistence, "retained");
        assert!(owner.pending_evidence.lock().unwrap().is_none());
        assert!(!owner.evidence_pending());
        let history = f
            .backend
            .service
            .native_process_history(&f.backend.session, owner.project_id, owner.id)
            .unwrap();
        assert_eq!(history.observations.len(), 3);
        assert_eq!(
            history.observations.last().unwrap().event_id,
            input.event_id
        );
    }

    #[test]
    fn partial_late_delivery_does_not_advance_published_receipt_or_hide_missing_observations() {
        let f = Fixture::new();
        let mut evidence = prepared(&f);
        let observation = final_observation(&evidence);
        let input = final_input(&evidence, &observation);
        let pending_revision = evidence.receipt.revision;
        evidence.pending.push_back(input);
        let owner = retained_owner(&f, evidence, observation, false);
        let mut evidence = owner.pending_evidence.lock().unwrap().take().unwrap();
        evidence.flush_pending().unwrap();
        // A later cleanup observation is still queued even though leader evidence arrived.
        owner.metadata_enqueued.store(2, Ordering::SeqCst);
        owner.metadata_retained.store(1, Ordering::SeqCst);
        owner.publish_evidence_view(evidence.view());
        assert_eq!(
            owner.view(0).unwrap().evidence.unwrap().receipt.revision,
            pending_revision
        );
        owner.update_evidence_view(evidence.view(), true);
        assert_eq!(
            owner.view(0).unwrap().evidence.unwrap().receipt.revision,
            pending_revision
        );
        owner.metadata_failed.store(true, Ordering::SeqCst);
        owner.metadata_retained.store(2, Ordering::SeqCst);
        owner.update_evidence_view(evidence.view(), true);
        owner.flush_original_metadata().unwrap();
        let omitted = owner.view(0).unwrap();
        assert_eq!(omitted.phase, "unknown");
        assert_eq!(omitted.evidence.unwrap().persistence, "pending");
        evidence.detail = Some("An observation could not be captured".into());
        assert!(evidence.flush_pending().is_err());
        assert_eq!(evidence.view().persistence, "pending");
    }
    #[test]
    fn durable_failed_start_requires_real_writer_release_and_survives_owner_retirement() {
        let f = Fixture::new();
        let broker = IdeWorkspaceBroker::default();
        let request = TerminalStart {
            request_id: Uuid::new_v4(),
            scope: f.scope.clone(),
            rows: 24,
            cols: 80,
        };
        let resolved = f.backend.resolve(&request.scope).unwrap();
        let (original, _) = broker.register_start(&request, None).unwrap();
        original.bind(&resolved.binding);
        let mut evidence = TerminalEvidence::prepare(
            &f.backend,
            &PrepareNativeProcess {
                request_id: request.request_id,
                project_id: request.scope.expected_project_id,
                original_project_revision: request.scope.expected_project_revision,
                binding: resolved.binding.clone(),
                kind: NativeProcessKind::PtyShell,
                canonical_cwd: resolved.root.to_str().unwrap().into(),
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "printf wrong > unexpected-launch".into()],
                definition: None,
                native_service_session_id: None,
            },
        )
        .unwrap();
        let writer = f
            .backend
            .service
            .reserve_human_working_copy_writer(
                &f.backend.session,
                &resolved.binding,
                evidence.run_id(),
            )
            .unwrap();
        evidence.record(NativeProcessData::LaunchIssued).unwrap();
        evidence
            .record(NativeProcessData::LaunchNotStarted {
                detail: "No OS spawn; native writer release pending".into(),
            })
            .unwrap();
        original.retain_failure(FailedStart {
            backend: f.backend(),
            evidence: Some(evidence),
            writer: Some(writer),
            child: None,
            no_child_proven: true,
            detail: "Original setup failure".into(),
        });
        let inspect = || {
            broker
                .inspect_request(
                    &f.backend,
                    TerminalRequestInspectInput {
                        project_id: request.scope.expected_project_id,
                        request_id: request.request_id,
                    },
                )
                .unwrap()
        };
        let before = inspect();
        assert!(!before.failed_start_settled);
        assert_eq!(before.history.as_ref().unwrap().phase, "launchNotStarted");
        assert!(!before.history.as_ref().unwrap().observation_pending);
        assert!(original
            .retained
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .writer
            .is_some());
        assert!(f
            .backend
            .service
            .reserve_working_copy_writer(
                &f.backend.session,
                &f.backend.resolve(&f.scope).unwrap().binding,
                Uuid::new_v4()
            )
            .is_err());
        let recovered = broker.recover_request(&f.backend, request.clone()).unwrap();
        assert!(recovered.failed_start_settled && recovered.terminal.is_none());
        assert!(original
            .retained
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .writer
            .is_none());
        let prior_history = serde_json::to_value(before.history.unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(recovered.history.unwrap()).unwrap(),
            prior_history
        );
        let next = TerminalStart {
            request_id: Uuid::new_v4(),
            ..request.clone()
        };
        broker.register_start(&next, None).unwrap();
        assert!(!broker
            .starts
            .lock()
            .unwrap()
            .contains_key(&(request.scope.expected_project_id, request.request_id)));
        assert!(inspect().failed_start_settled);
        assert!(
            broker
                .recover_request(&f.backend, request.clone())
                .unwrap()
                .failed_start_settled
        );
        assert_eq!(
            serde_json::to_value(inspect().history.unwrap()).unwrap(),
            prior_history
        );
        let mut changed = request.clone();
        changed.rows += 1;
        assert!(broker
            .recover_request(&f.backend, changed.clone())
            .err()
            .unwrap()
            .contains("dimensions"));
        assert!(broker.register_start(&changed, None).is_err());
        assert!(broker.register_start(&request, None).is_err());
        assert!(!f.root.join("unexpected-launch").exists());
        let writer = f
            .backend
            .service
            .reserve_working_copy_writer(&f.backend.session, &resolved.binding, Uuid::new_v4())
            .unwrap();
        f.backend.finish(&writer, true).unwrap();
        let reopened = IdeWorkspaceBroker::default();
        let historical = reopened.recover_request(&f.backend, request).unwrap();
        assert!(!historical.failed_start_settled && historical.terminal.is_none());
    }

    #[test]
    fn failed_start_preserves_exact_pending_observations_and_copy_barrier_until_recovery() {
        for launch_ack_lost in [false, true] {
            let f = Fixture::new();
            let broker = IdeWorkspaceBroker::default();
            let request = TerminalStart {
                request_id: Uuid::new_v4(),
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            };
            let resolved = f.backend.resolve(&request.scope).unwrap();
            let (original, _) = broker.register_start(&request, None).unwrap();
            original.bind(&resolved.binding);
            let mut evidence = TerminalEvidence::prepare(
                &f.backend,
                &PrepareNativeProcess {
                    request_id: request.request_id,
                    project_id: request.scope.expected_project_id,
                    original_project_revision: request.scope.expected_project_revision,
                    binding: resolved.binding.clone(),
                    kind: NativeProcessKind::PtyShell,
                    canonical_cwd: resolved.root.to_str().unwrap().into(),
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), "printf wrong > unexpected-launch".into()],
                    definition: None,
                    native_service_session_id: None,
                },
            )
            .unwrap();
            let writer = f
                .backend
                .service
                .reserve_human_working_copy_writer(
                    &f.backend.session,
                    &resolved.binding,
                    evidence.run_id(),
                )
                .unwrap();
            let issued = AppendNativeProcessObservation {
                event_id: Uuid::new_v4(),
                project_id: request.scope.expected_project_id,
                process_run_id: evidence.run_id(),
                expected_revision: evidence.receipt.revision,
                observed_at_ms: terminal_timestamp_ms().unwrap(),
                data: NativeProcessData::LaunchIssued,
            };
            if launch_ack_lost {
                f.backend
                    .service
                    .append_native_launcher_observation(&f.backend.session, &issued)
                    .unwrap();
            }
            let not_started = AppendNativeProcessObservation {
                event_id: Uuid::new_v4(), expected_revision: issued.expected_revision + 1,
                data: NativeProcessData::LaunchNotStarted { detail: "Native setup stopped before any OS spawn; original metadata delivery was interrupted".into() },
                ..issued.clone()
            };
            evidence.pending.push_back(issued.clone());
            evidence.pending.push_back(not_started.clone());
            evidence.detail = Some("Original setup failure metadata was not acknowledged".into());
            // Actual native owner never invoked spawn in this fixture. Its writer
            // token and the immutable observations survive the failed reply.
            original.retain_failure(FailedStart {
                backend: f.backend(),
                evidence: Some(evidence),
                writer: Some(writer),
                child: None,
                no_child_proven: true,
                detail: "Original setup failure".into(),
            });
            let next = TerminalStart {
                request_id: Uuid::new_v4(),
                ..request.clone()
            };
            let (next_original, next_fresh) = broker.register_start(&next, None).unwrap();
            assert!(next_fresh);
            assert!(broker
                .pending_start_in_copy(&next, &resolved.binding)
                .unwrap());
            let mut command = CommandBuilder::new("/bin/sh");
            command.args(["-c", "printf wrong > unexpected-launch"]);
            assert!(broker
                .start_registered(
                    f.backend(),
                    next.clone(),
                    next_original,
                    next_fresh,
                    Some(command)
                )
                .unwrap_err()
                .contains("still requires recovery"));
            assert!(!f.root.join("unexpected-launch").exists());
            let recovered = broker.recover_request(&f.backend, request.clone()).unwrap();
            assert!(recovered.terminal.is_none());
            let history = recovered.history.unwrap();
            assert_eq!(history.phase, "launchNotStarted");
            assert_eq!(
                history
                    .observations
                    .iter()
                    .map(|o| o.event_id)
                    .collect::<Vec<_>>(),
                vec![issued.event_id, not_started.event_id]
            );
            assert!(!broker
                .pending_start_in_copy(&next, &resolved.binding)
                .unwrap());
            let again = broker
                .recover_request(&f.backend, request)
                .unwrap()
                .history
                .unwrap();
            assert_eq!(again.receipt.revision, history.receipt.revision);
            assert_eq!(again.observations.len(), 2);
            assert!(!f.root.join("unexpected-launch").exists());
            let writer = f
                .backend
                .service
                .reserve_working_copy_writer(&f.backend.session, &resolved.binding, Uuid::new_v4())
                .unwrap();
            f.backend.finish(&writer, true).unwrap();
        }
    }
}
