use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Weak,
};

type Call = Box<dyn FnOnce(Secret) -> ExperimentKeyCompletion + Send>;
struct FakePrepared(Call);
impl PreparedAdd for FakePrepared {
    fn add(self, secret: Secret) -> ExperimentKeyCompletion {
        (self.0)(secret)
    }
}
struct FakeBoundary<F>(F);
impl<F> NativeBoundary for FakeBoundary<F>
where
    F: FnOnce(&ExperimentKeyBinding) -> Result<FakePrepared, ExperimentKeyCompletion>
        + Send
        + 'static,
{
    type Prepared = FakePrepared;
    fn prepare(
        self,
        binding: &ExperimentKeyBinding,
    ) -> Result<FakePrepared, ExperimentKeyCompletion> {
        (self.0)(binding)
    }
}
fn binding() -> ExperimentKeyBinding {
    ExperimentKeyBinding::new(Uuid::new_v4(), Uuid::new_v4(), &"a".repeat(64)).unwrap()
}
fn start(
    call: impl FnOnce(Secret) -> ExperimentKeyCompletion + Send + 'static,
) -> ExperimentKeyEnrollment {
    ExperimentKeyEnrollment::begin(
        binding(),
        MAX_TIMEOUT,
        FakeBoundary(move |_: &ExperimentKeyBinding| Ok(FakePrepared(Box::new(call)))),
        (),
    )
    .unwrap()
}
fn until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(
            Instant::now() < deadline,
            "bounded worker observation timed out"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn completed(owner: &ExperimentKeyEnrollment) -> ExperimentKeyStatus {
    until(|| owner.poll().worker_finished);
    owner.poll()
}
type BlockedAdd = (
    ExperimentKeyEnrollment,
    mpsc::Receiver<Weak<Zeroizing<[u8; 32]>>>,
    mpsc::Sender<ExperimentKeyCompletion>,
);
fn blocked_add() -> BlockedAdd {
    let (entered, entry) = mpsc::channel();
    let (release, outcome) = mpsc::channel();
    let owner = start(move |key| {
        entered.send(Arc::downgrade(&key)).unwrap();
        outcome.recv_timeout(Duration::from_secs(5)).unwrap()
    });
    (owner, entry, release)
}

#[test]
fn fixed_namespace_and_binding_reject_aliases_empty_ids_and_oversized_digests() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    for (a, b, digest) in [
        (Uuid::nil(), b, "a".repeat(64)),
        (a, Uuid::nil(), "a".repeat(64)),
        (a, a, "a".repeat(64)),
        (a, b, "A".repeat(64)),
        (a, b, "g".repeat(64)),
        (a, b, "a".repeat(65)),
        (a, b, String::new()),
    ] {
        assert_eq!(
            ExperimentKeyBinding::new(a, b, &digest),
            Err(ExperimentKeyError::InvalidBinding)
        );
    }
    let value = ExperimentKeyBinding::new(a, b, &"0".repeat(64)).unwrap();
    assert_eq!(value.account(), format!("experiment-volume-v1:{a}:{b}"));
    assert_eq!(value.experiment_id(), a);
    assert_eq!(value.volume_id(), b);
    assert_eq!(value.reservation_digest(), "0".repeat(64));
    assert_eq!(
        EXPERIMENT_KEY_SERVICE,
        "dev.codeswitchos.desktop.qualification-experiment-volume"
    );
}
#[test]
fn only_exact_app_identifier_is_an_allowed_access_group() {
    assert!(valid_application_group(
        "ABCDE12345.dev.codeswitchos.desktop"
    ));
    for value in [
        "dev.codeswitchos.desktop",
        "ABCDE12345.group.shared",
        "abcde12345.dev.codeswitchos.desktop",
        "ABCDE123456.dev.codeswitchos.desktop",
        "ABCDE12345.dev.codeswitchos.desktop.other",
        "ABCDE12345.dev.codeswitchos.desktop\0",
        "ABCDE1234_.dev.codeswitchos.desktop",
    ] {
        assert!(!valid_application_group(value), "{value}");
    }
}
#[test]
fn invalid_budget_starts_no_worker_or_native_call() {
    for timeout in [Duration::ZERO, MAX_TIMEOUT + Duration::from_nanos(1)] {
        let result = ExperimentKeyEnrollment::begin(
            binding(),
            timeout,
            FakeBoundary(|_: &ExperimentKeyBinding| panic!("invalid budget started preparation")),
            (),
        );
        assert!(matches!(result, Err(ExperimentKeyError::InvalidTimeout)));
    }
}
#[test]
fn successful_original_add_yields_exact_generated_key_once_without_durable_claim() {
    let (seen_tx, seen_rx) = mpsc::channel();
    let mut owner = start(move |key| {
        seen_tx.send(Arc::downgrade(&key)).unwrap();
        ExperimentKeyCompletion::Added
    });
    let weak = seen_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let status = completed(&owner);
    assert!(status.native_call_started);
    assert_eq!(status.completion, Some(ExperimentKeyCompletion::Added));
    assert_eq!(status.abandonment, None);
    assert!(!status.key_taken);
    let key = owner.take_key_once().unwrap();
    assert_eq!(key.binding(), &status.binding);
    key.with_bytes(|bytes| {
        let native = weak.upgrade().unwrap();
        assert_eq!(bytes, &**native);
    });
    assert!(owner.take_key_once().is_none());
    assert!(owner.poll().key_taken);
    drop(key);
    until(|| weak.upgrade().is_none());
}
#[test]
fn collision_and_all_failures_never_supply_or_retain_a_key_or_retry() {
    for completion in [
        ExperimentKeyCompletion::Collision,
        ExperimentKeyCompletion::InteractionUnavailable,
        ExperimentKeyCompletion::SigningUnavailable,
        ExperimentKeyCompletion::Rejected,
        ExperimentKeyCompletion::Unknown,
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let called = calls.clone();
        let (tx, rx) = mpsc::channel();
        let mut owner = start(move |key| {
            called.fetch_add(1, Ordering::SeqCst);
            tx.send(Arc::downgrade(&key)).unwrap();
            completion
        });
        let weak = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(completed(&owner).completion, Some(completion));
        for _ in 0..20 {
            assert!(owner.take_key_once().is_none());
            owner.poll();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        until(|| weak.upgrade().is_none());
    }
}
#[test]
fn signing_preparation_failure_has_no_native_invocation() {
    let mut owner = ExperimentKeyEnrollment::begin(
        binding(),
        MAX_TIMEOUT,
        FakeBoundary(|_: &ExperimentKeyBinding| Err(ExperimentKeyCompletion::SigningUnavailable)),
        (),
    )
    .unwrap();
    let status = completed(&owner);
    assert!(!status.native_call_started);
    assert_eq!(
        status.completion,
        Some(ExperimentKeyCompletion::SigningUnavailable)
    );
    assert!(owner.take_key_once().is_none());
}
#[test]
fn stop_before_add_prevents_call_and_cannot_be_undone() {
    let (entered, entry) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let owner = ExperimentKeyEnrollment::begin(
        binding(),
        MAX_TIMEOUT,
        FakeBoundary(move |_: &ExperimentKeyBinding| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(FakePrepared(Box::new(|_| {
                panic!("Stop allowed native add")
            })))
        }),
        (),
    )
    .unwrap();
    entry.recv_timeout(Duration::from_secs(5)).unwrap();
    owner.abandon(ExperimentKeyAbandonment::Stopped);
    owner.abandon(ExperimentKeyAbandonment::TimedOut);
    release.send(()).unwrap();
    until(|| lock(&owner.state).worker_finished);
    assert_eq!(
        owner.poll().abandonment,
        Some(ExperimentKeyAbandonment::Stopped)
    );
    assert!(!owner.poll().native_call_started);
}
#[test]
fn expiration_after_preparation_prevents_add_even_without_caller_poll() {
    let (entered, entry) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let owner = ExperimentKeyEnrollment::begin(
        binding(),
        MAX_TIMEOUT,
        FakeBoundary(move |_: &ExperimentKeyBinding| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(FakePrepared(Box::new(|_| {
                panic!("expired owner allowed native add")
            })))
        }),
        (),
    )
    .unwrap();
    entry.recv_timeout(Duration::from_secs(5)).unwrap();
    lock(&owner.state).deadline = Instant::now() - Duration::from_secs(1);
    release.send(()).unwrap();
    until(|| lock(&owner.state).worker_finished);
    assert_eq!(
        owner.poll().abandonment,
        Some(ExperimentKeyAbandonment::TimedOut)
    );
    assert!(!owner.poll().native_call_started);
}
#[test]
fn stop_during_native_add_retains_late_success_but_permanently_disarms_key() {
    let (mut owner, entry, release) = blocked_add();
    let weak = entry.recv_timeout(Duration::from_secs(5)).unwrap();
    owner.abandon(ExperimentKeyAbandonment::Stopped);
    let pending = owner.poll();
    assert!(pending.native_call_started);
    assert_eq!(pending.completion, None);
    assert_eq!(pending.abandonment, Some(ExperimentKeyAbandonment::Stopped));
    assert!(
        weak.upgrade().is_some(),
        "native call still owns its input buffer"
    );
    release.send(ExperimentKeyCompletion::Added).unwrap();
    let late = completed(&owner);
    assert_eq!(late.completion, Some(ExperimentKeyCompletion::Added));
    assert_eq!(late.abandonment, pending.abandonment);
    assert_eq!(late.binding, pending.binding);
    assert!(owner.take_key_once().is_none());
    until(|| weak.upgrade().is_none());
}
#[test]
fn timeout_during_native_add_is_not_completion_and_late_result_never_rearms() {
    let (mut owner, entry, release) = blocked_add();
    let weak = entry.recv_timeout(Duration::from_secs(5)).unwrap();
    lock(&owner.state).deadline = Instant::now() - Duration::from_secs(1);
    let status = owner.poll();
    assert_eq!(status.abandonment, Some(ExperimentKeyAbandonment::TimedOut));
    assert_eq!(status.completion, None);
    release.send(ExperimentKeyCompletion::Added).unwrap();
    assert_eq!(
        completed(&owner).completion,
        Some(ExperimentKeyCompletion::Added)
    );
    assert!(owner.take_key_once().is_none());
    until(|| weak.upgrade().is_none());
}
#[test]
fn completion_checks_deadline_without_poll_and_acknowledged_key_can_expire_before_take() {
    let (mut owner, entry, release) = blocked_add();
    entry.recv_timeout(Duration::from_secs(5)).unwrap();
    lock(&owner.state).deadline = Instant::now() - Duration::from_secs(1);
    release.send(ExperimentKeyCompletion::Added).unwrap();
    until(|| lock(&owner.state).worker_finished);
    assert_eq!(
        lock(&owner.state).abandonment,
        Some(ExperimentKeyAbandonment::TimedOut)
    );
    assert!(owner.take_key_once().is_none());

    let mut owner = start(|_| ExperimentKeyCompletion::Added);
    completed(&owner);
    lock(&owner.state).deadline = Instant::now() - Duration::from_secs(1);
    assert!(owner.take_key_once().is_none());
    assert_eq!(
        owner.poll().completion,
        Some(ExperimentKeyCompletion::Added)
    );
    assert_eq!(
        owner.poll().abandonment,
        Some(ExperimentKeyAbandonment::TimedOut)
    );
}
#[test]
fn drop_does_not_wait_or_remove_effect_and_worker_retains_original_completion() {
    let (owner, entry, release) = blocked_add();
    let weak = entry.recv_timeout(Duration::from_secs(5)).unwrap();
    let state = owner.state.clone();
    drop(owner);
    assert_eq!(
        lock(&state).abandonment,
        Some(ExperimentKeyAbandonment::OwnerDropped)
    );
    assert!(weak.upgrade().is_some());
    release.send(ExperimentKeyCompletion::Added).unwrap();
    until(|| lock(&state).worker_finished);
    let state = lock(&state);
    assert_eq!(state.completion, Some(ExperimentKeyCompletion::Added));
    assert!(state.key.is_none());
    drop(state);
    until(|| weak.upgrade().is_none());
}
#[test]
fn worker_panic_is_unknown_with_original_possible_effect_identity() {
    let mut owner = start(|_| panic!("synthetic native-boundary panic"));
    let status = completed(&owner);
    assert!(status.native_call_started);
    assert_eq!(status.completion, Some(ExperimentKeyCompletion::Unknown));
    assert!(owner.take_key_once().is_none());
}
#[test]
fn poisoned_state_preserves_outcome_but_fails_closed_for_consumption() {
    let mut owner = start(|_| ExperimentKeyCompletion::Added);
    completed(&owner);
    let state = owner.state.clone();
    let _ = thread::spawn(move || {
        let _state = state.lock().unwrap();
        panic!("synthetic state poison");
    })
    .join();
    assert!(owner.take_key_once().is_none());
    let status = owner.poll();
    assert_eq!(status.completion, Some(ExperimentKeyCompletion::Added));
    assert_eq!(status.abandonment, Some(ExperimentKeyAbandonment::Stopped));
}

#[test]
fn original_keepalive_survives_caller_and_owner_drop_until_native_completion() {
    struct Keepalive(Arc<AtomicUsize>);
    impl Drop for Keepalive {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let caller_guard = Arc::new(Keepalive(drops.clone()));
    let (entered, entry) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let owner = ExperimentKeyEnrollment::begin(
        binding(),
        MAX_TIMEOUT,
        FakeBoundary(move |_: &ExperimentKeyBinding| {
            Ok(FakePrepared(Box::new(move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                ExperimentKeyCompletion::Added
            })))
        }),
        caller_guard.clone(),
    )
    .unwrap();
    entry.recv_timeout(Duration::from_secs(5)).unwrap();
    let state = owner.state.clone();
    drop(caller_guard);
    drop(owner);
    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "native worker lost the actual caller keepalive"
    );
    release.send(()).unwrap();
    until(|| drops.load(Ordering::SeqCst) == 1);
    let state = lock(&state);
    assert!(state.worker_finished);
    assert_eq!(state.completion, Some(ExperimentKeyCompletion::Added));
    assert_eq!(
        state.abandonment,
        Some(ExperimentKeyAbandonment::OwnerDropped)
    );
    assert!(state.key.is_none());
}
