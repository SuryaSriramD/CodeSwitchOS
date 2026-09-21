//! Scheduling/ownership fixtures only. No Keychain, APFS, provider or runner call.
use super::*;
use std::{collections::VecDeque, sync::atomic::AtomicUsize, time::Instant};

fn evidence(phase: EvidencePhase, revision: u64) -> StageEvidence {
    StageEvidence {
        revision,
        phase,
        command_id: "synthetic-only".into(),
        event_id: Uuid::new_v4().to_string(),
        event_sequence: revision,
        record_digest: "a".repeat(64),
    }
}
struct FakeOwner {
    token: VolumeCancellation,
    calls: Arc<AtomicUsize>,
    outcomes: VecDeque<Step>,
    saved: ExperimentEvidence,
    entered: Option<mpsc::Sender<()>>,
    release: Option<Receiver<()>>,
    drops: Arc<AtomicUsize>,
    panic: bool,
    _application_lock: Option<File>,
}
impl Drop for FakeOwner {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
impl RetainedOwner for FakeOwner {
    fn token(&self) -> VolumeCancellation {
        self.token.clone()
    }
    fn step(&mut self, action: &Action) -> Step {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.entered.take() {
            entered.send(()).unwrap();
        }
        if let Some(release) = self.release.take() {
            release.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        if self.panic {
            self.panic = false;
            panic!("synthetic owner failure");
        }
        let next = self.outcomes.pop_front().unwrap_or(Step::Complete);
        if matches!(next, Step::Continue) {
            // A live error has latched Stop but still needs the original drain.
            self.token.cancel();
            match action {
                Action::Positive(_) => {
                    self.saved.positive = Some(evidence(EvidencePhase::Claimed, 1))
                }
                Action::Restricted(_) => {
                    self.saved.restricted = Some(evidence(EvidencePhase::Claimed, 1))
                }
                Action::Prepare(_) => {}
            }
        }
        if matches!(next, Step::Complete) {
            match action {
                Action::Prepare(_) => {
                    self.saved.preparation = Some(evidence(EvidencePhase::Prepared, 5));
                    self.saved.configuration = Some(evidence(EvidencePhase::Staged, 3));
                    self.saved.intent = Some(evidence(EvidencePhase::Intent, 1));
                }
                Action::Positive(_) => {
                    self.saved.positive = Some(evidence(EvidencePhase::Observed, 2))
                }
                Action::Restricted(_) => {
                    self.saved.restricted = Some(evidence(EvidencePhase::Observed, 2))
                }
            }
        }
        next
    }
    fn evidence(&self) -> Result<ExperimentEvidence, ()> {
        Ok(self.saved.clone())
    }
}
struct Fixture {
    broker: Arc<DesktopExperimentBroker>,
    ids: Identities,
    request: PrepareExperiment,
    controls: Arc<Controls>,
    calls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Fixture {
    fn new(outcomes: Vec<Step>) -> Self {
        Self::with(outcomes, None, None, false)
    }
    fn with(
        outcomes: Vec<Step>,
        entered: Option<mpsc::Sender<()>>,
        release: Option<Receiver<()>>,
        panic: bool,
    ) -> Self {
        let broker = DesktopExperimentBroker::new();
        let ids = Identities::fresh();
        let request = PrepareExperiment {
            command_id: Uuid::new_v4(),
            expected_capacity_revision: 0,
        };
        let (rx, controls) = broker.install(request.clone(), &ids).unwrap().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let owner = FakeOwner {
            token: VolumeCancellation::default(),
            calls: calls.clone(),
            outcomes: outcomes.into(),
            saved: ExperimentEvidence {
                reservation: Some(evidence(EvidencePhase::Reserved, 1)),
                ..Default::default()
            },
            entered,
            release,
            drops: drops.clone(),
            panic,
            _application_lock: None,
        };
        let b = broker.clone();
        let c = controls.clone();
        let first = Action::Prepare(request.clone());
        let id = ids.experiment;
        let thread = thread::spawn(move || drive(&b, id, &c, rx, owner, first));
        Self {
            broker,
            ids,
            request,
            controls,
            calls,
            drops,
            thread: Some(thread),
        }
    }
    fn wait(&self, phase: ExperimentPhase) -> ExperimentView {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let v = self.broker.status().unwrap().unwrap();
            if v.phase == phase {
                return v;
            }
            assert!(
                Instant::now() < deadline,
                "expected {phase:?}, got {:?}",
                v.phase
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn positive(&self) -> ExperimentPositiveControlRequest {
        ExperimentPositiveControlRequest {
            command_id: Uuid::new_v4(),
            expected_intent_revision: 1,
            expected_intent_digest: "a".repeat(64),
        }
    }
    fn restricted(&self) -> ExperimentRestrictedCanaryRequest {
        ExperimentRestrictedCanaryRequest {
            command_id: Uuid::new_v4(),
            expected_intent_revision: 1,
            expected_intent_digest: "a".repeat(64),
            expected_positive_revision: 2,
            expected_positive_digest: "a".repeat(64),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.broker.shutdown();
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

#[test]
fn stages_are_explicit_and_status_does_not_launch_or_repeat_commands() {
    let f = Fixture::new(vec![]);
    let v = f.wait(ExperimentPhase::Prepared);
    assert!(v.owner_retained && !v.execution_available);
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    for _ in 0..10 {
        f.broker.status().unwrap();
        f.broker
            .enqueue(Action::Prepare(f.request.clone()))
            .unwrap();
    }
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let p = f.positive();
    f.broker.positive(p.clone()).unwrap();
    f.wait(ExperimentPhase::PositiveObserved);
    f.broker.positive(p.clone()).unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    let r = f.restricted();
    f.broker.restricted(r.clone()).unwrap();
    let v = f.wait(ExperimentPhase::RestrictedObserved);
    assert_eq!(v.positive_command_id, Some(p.command_id));
    assert_eq!(v.restricted_command_id, Some(r.command_id));
    f.broker.restricted(r).unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        f.broker
            .entry
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .commands
            .len(),
        3
    );
}
#[test]
fn incompatible_revisions_digests_order_and_reused_command_are_rejected() {
    let f = Fixture::new(vec![]);
    f.wait(ExperimentPhase::Prepared);
    assert!(f.broker.restricted(f.restricted()).is_err());
    let mut p = f.positive();
    p.expected_intent_digest = "b".repeat(64);
    assert!(f.broker.positive(p).is_err());
    let mut p = f.positive();
    p.command_id = f.request.command_id;
    assert!(f.broker.positive(p).is_err());
    let mut p = f.positive();
    p.expected_intent_digest = "a".repeat(65);
    assert!(f.broker.positive(p).is_err());
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
}
#[test]
fn pending_ack_requires_explicit_exact_retry_and_retains_owner() {
    let f = Fixture::new(vec![Step::Persistence, Step::Complete]);
    let prior = f.wait(ExperimentPhase::PersistencePending);
    assert!(prior.persistence_pending && prior.owner_retained);
    assert_eq!(f.drops.load(Ordering::SeqCst), 0);
    thread::sleep(Duration::from_millis(60));
    f.broker.status().unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let mut changed = f.request.clone();
    changed.command_id = Uuid::new_v4();
    assert!(f.broker.enqueue(Action::Prepare(changed)).is_err());
    f.broker
        .enqueue(Action::Prepare(f.request.clone()))
        .unwrap();
    f.wait(ExperimentPhase::Prepared);
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    assert_eq!(f.drops.load(Ordering::SeqCst), 0);
}
#[test]
fn stop_reaches_original_token_while_effect_is_blocked_and_reads_stay_responsive() {
    let (entered, wait) = mpsc::channel();
    let (release, rx) = mpsc::channel();
    let f = Fixture::with(vec![], Some(entered), Some(rx), false);
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let before = f.broker.status().unwrap().unwrap();
    assert!(before.owner_retained && before.running);
    f.broker.stop(f.ids.experiment).unwrap();
    assert!(f
        .controls
        .original
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .is_cancelled());
    assert!(f.broker.status().unwrap().unwrap().stop_requested);
    release.send(()).unwrap();
    f.wait(ExperimentPhase::Stopped);
    assert!(f.broker.positive(f.positive()).is_err());
    assert_eq!(f.drops.load(Ordering::SeqCst), 0);
}
#[test]
fn stop_before_owner_binding_is_sticky_and_cannot_target_another_experiment() {
    let b = DesktopExperimentBroker::new();
    let ids = Identities::fresh();
    let r = PrepareExperiment {
        command_id: Uuid::new_v4(),
        expected_capacity_revision: 0,
    };
    let (_receiver, controls) = b.install(r, &ids).unwrap().unwrap();
    assert!(b.stop(Uuid::new_v4()).is_err());
    assert!(!controls.stop.is_cancelled());
    b.stop(ids.experiment).unwrap();
    let original = VolumeCancellation::default();
    controls.bind(original.clone()).unwrap();
    assert!(original.is_cancelled());
    assert!(controls.bind(VolumeCancellation::default()).is_err());
}
#[test]
fn pending_ack_after_stop_can_recover_history_but_cannot_enable_next_stage() {
    let f = Fixture::new(vec![Step::Persistence, Step::Complete]);
    f.wait(ExperimentPhase::PersistencePending);
    f.broker.stop(f.ids.experiment).unwrap();
    f.broker
        .enqueue(Action::Prepare(f.request.clone()))
        .unwrap();
    let v = f.wait(ExperimentPhase::Stopped);
    assert!(v.evidence.intent.is_some());
    assert!(f.broker.positive(f.positive()).is_err());
}
#[test]
fn failure_or_panic_keeps_original_owner_until_explicit_shutdown() {
    for panic in [false, true] {
        let mut f = Fixture::with(vec![Step::Failed], None, None, panic);
        f.wait(ExperimentPhase::ReconciliationRequired);
        assert_eq!(f.drops.load(Ordering::SeqCst), 0);
        assert!(f.controls.cancelled());
        f.broker
            .enqueue(Action::Prepare(f.request.clone()))
            .unwrap();
        assert_eq!(f.calls.load(Ordering::SeqCst), 1);
        f.broker.shutdown();
        f.thread.take().unwrap().join().unwrap();
        assert_eq!(f.drops.load(Ordering::SeqCst), 1);
        assert!(!f.broker.status().unwrap().unwrap().owner_retained);
    }
}
#[test]
fn mailbox_and_status_keep_only_three_original_stage_commands() {
    let (entered, wait) = mpsc::channel();
    let (release, rx) = mpsc::channel();
    let f = Fixture::with(vec![], Some(entered), Some(rx), false);
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..32 {
        f.broker
            .enqueue(Action::Prepare(f.request.clone()))
            .unwrap();
        assert!(f.broker.positive(f.positive()).is_err());
    }
    assert_eq!(
        f.broker
            .entry
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .commands
            .len(),
        1
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();
    f.wait(ExperimentPhase::Prepared);
}
#[test]
fn preflight_failure_and_consumed_uncertainty_are_distinct_and_never_rearm() {
    for (phase, issue) in [
        (
            ExperimentPhase::PreflightUnavailable,
            ExperimentIssue::SigningUnavailable,
        ),
        (
            ExperimentPhase::ReservationUncertain,
            ExperimentIssue::ReservationUncertain,
        ),
    ] {
        let b = DesktopExperimentBroker::new();
        let ids = Identities::fresh();
        let r = PrepareExperiment {
            command_id: Uuid::new_v4(),
            expected_capacity_revision: 0,
        };
        let (_rx, _) = b.install(r.clone(), &ids).unwrap().unwrap();
        b.fail_before_owner(ids.experiment, phase, issue, None);
        let v = b.enqueue(Action::Prepare(r)).unwrap();
        assert_eq!(v.phase, phase);
        assert_eq!(v.issue, Some(issue));
        assert!(!v.owner_retained);
        assert!(b.entry.lock().unwrap().as_ref().unwrap().sender.is_none());
    }
}
#[test]
fn a_new_broker_has_no_owner_and_empty_history_is_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let store = codeswitch_storage::Store::open(temp.path().join("db"), &[37; 32]).unwrap();
    let service = CoordinatorService::new(store);
    let session = service.begin_execution_lifecycle().unwrap();
    let before = service
        .qualification_experiments()
        .snapshot(&session)
        .unwrap();
    let b = DesktopExperimentBroker::new();
    let h = native::history(&service, &session).unwrap();
    assert!(h.experiment_id.is_none());
    assert_eq!(h.read_core, session.instance());
    assert!(!h.execution_available);
    assert_eq!(
        before.revision,
        service
            .qualification_experiments()
            .snapshot(&session)
            .unwrap()
            .revision
    );
    assert!(b.status().unwrap().is_none());
}

#[test]
fn restart_history_keeps_original_identity_without_constructing_an_owner() {
    use codeswitch_orchestrator::{
        codex_qualification_candidate::sidecar_v2::Codex01534SidecarQualificationRecipe,
        native_qualification_experiment::{ReserveExperimentCommand, SyntheticExperimentFixture},
        Actor,
    };
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let mut paths = vec![];
    for name in ["synthetic-runtime", "synthetic-helper"] {
        let path = temp.path().join(name);
        std::fs::write(&path, b"synthetic fixture bytes; never executed").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        paths.push(path.canonicalize().unwrap());
    }
    // The low-level fixture ledger is seeded explicitly, outside the production
    // broker (whose fixed historical hash gate rejects these synthetic files).
    let candidate = Codex01534SidecarQualificationRecipe::fixed()
        .measure_candidate(
            codeswitch_providers::qualification::measure_launch_files(&paths[0], &paths[1])
                .unwrap(),
        )
        .unwrap();
    assert!(!candidate.comparison().matches_historical_sha256);
    let service = CoordinatorService::new(
        codeswitch_storage::Store::open(temp.path().join("db"), &[39; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let request = ReserveExperimentCommand {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        actor: Actor::User,
        experiment_id: Uuid::new_v4(),
        volume_id: Uuid::new_v4(),
        workspace_id: Uuid::new_v4(),
    };
    drop(
        service
            .qualification_experiments()
            .reserve(
                &session,
                &request,
                candidate.candidate(),
                &SyntheticExperimentFixture::boundary_canaries_v1(),
            )
            .unwrap(),
    );
    let original_core = session.instance();
    drop(service);
    let service = CoordinatorService::new(
        codeswitch_storage::Store::open(temp.path().join("db"), &[39; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let broker = DesktopExperimentBroker::new();
    let saved = native::history(&service, &session).unwrap();
    assert_eq!(saved.experiment_id, Some(request.experiment_id));
    assert_eq!(saved.volume_id, Some(request.volume_id));
    assert_eq!(saved.workspace_id, Some(request.workspace_id));
    assert_eq!(saved.originating_core, Some(original_core));
    assert_ne!(saved.originating_core, Some(saved.read_core));
    assert!(saved.evidence.reservation.is_some() && saved.evidence.preparation.is_none());
    assert!(broker.status().unwrap().is_none());
    assert!(broker
        .positive(ExperimentPositiveControlRequest {
            command_id: Uuid::new_v4(),
            expected_intent_revision: 1,
            expected_intent_digest: "a".repeat(64)
        })
        .is_err());
}

#[test]
fn live_failure_continuation_services_original_stage_until_final_without_new_command() {
    let f = Fixture::new(vec![Step::Complete, Step::Continue, Step::Failed]);
    f.wait(ExperimentPhase::Prepared);
    let p = f.positive();
    f.broker.positive(p.clone()).unwrap();
    let done = f.wait(ExperimentPhase::ReconciliationRequired);
    assert!(done.stop_requested && done.owner_retained);
    assert_eq!(done.positive_command_id, Some(p.command_id));
    assert_eq!(f.calls.load(Ordering::SeqCst), 3);
    f.broker.positive(p).unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 3);
    assert_eq!(f.drops.load(Ordering::SeqCst), 0);
}
#[test]
fn failed_lane_retains_real_original_application_lock_until_shutdown() {
    use fs2::FileExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("application.lock");
    let original = File::create(&path).unwrap();
    original.try_lock_exclusive().unwrap();
    let held = original.try_clone().unwrap();
    drop(original);
    let broker = DesktopExperimentBroker::new();
    let ids = Identities::fresh();
    let request = PrepareExperiment {
        command_id: Uuid::new_v4(),
        expected_capacity_revision: 0,
    };
    let (rx, controls) = broker.install(request.clone(), &ids).unwrap().unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let owner = FakeOwner {
        token: VolumeCancellation::default(),
        calls: Arc::new(AtomicUsize::new(0)),
        outcomes: vec![Step::Failed].into(),
        saved: ExperimentEvidence::default(),
        entered: None,
        release: None,
        drops: drops.clone(),
        panic: false,
        _application_lock: Some(held),
    };
    let b = broker.clone();
    let id = ids.experiment;
    let thread =
        thread::spawn(move || drive(&b, id, &controls, rx, owner, Action::Prepare(request)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while broker.status().unwrap().unwrap().phase != ExperimentPhase::ReconciliationRequired {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    let contender = File::open(&path).unwrap();
    assert!(contender.try_lock_exclusive().is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    broker.shutdown();
    thread.join().unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    contender.try_lock_exclusive().unwrap();
}
