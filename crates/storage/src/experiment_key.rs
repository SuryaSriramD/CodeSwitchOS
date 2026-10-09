//! Add-only, noninteractive experiment key enrollment. This module authenticates
//! no reservation and grants no execution authority. The caller must first
//! durably admit AllocationStarted and retain the unique experiment owner.
use rand::RngCore;
use std::{
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const EXPERIMENT_KEY_SERVICE: &str = "dev.codeswitchos.desktop.qualification-experiment-volume";
const ACCOUNT_PREFIX: &str = "experiment-volume-v1:";
const APPLICATION_SUFFIX: &str = ".dev.codeswitchos.desktop";
const MAX_TIMEOUT: Duration = Duration::from_secs(30);

#[path = "experiment_signing_preflight.rs"]
mod signing_preflight;
pub use signing_preflight::{
    experiment_signing_preflight, ExperimentSigningPreflight, ExperimentSigningPreflightReason,
    ExperimentSigningPreflightState,
};

/// A bounded address, never an authority or a way to resume a saved enrollment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentKeyBinding {
    experiment_id: Uuid,
    volume_id: Uuid,
    reservation_digest: String,
}
impl ExperimentKeyBinding {
    pub fn new(
        experiment_id: Uuid,
        volume_id: Uuid,
        reservation_digest: &str,
    ) -> Result<Self, ExperimentKeyError> {
        if experiment_id.is_nil()
            || volume_id.is_nil()
            || experiment_id == volume_id
            || reservation_digest.len() != 64
            || !reservation_digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ExperimentKeyError::InvalidBinding);
        }
        Ok(Self {
            experiment_id,
            volume_id,
            reservation_digest: reservation_digest.into(),
        })
    }
    pub fn experiment_id(&self) -> Uuid {
        self.experiment_id
    }
    pub fn volume_id(&self) -> Uuid {
        self.volume_id
    }
    pub fn reservation_digest(&self) -> &str {
        &self.reservation_digest
    }
    pub fn account(&self) -> String {
        format!("{ACCOUNT_PREFIX}{}:{}", self.experiment_id, self.volume_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExperimentKeyError {
    #[error("invalid experiment key identity")]
    InvalidBinding,
    #[error("experiment key wait budget must be greater than zero and at most 30 seconds")]
    InvalidTimeout,
    #[error("experiment key worker is unavailable; no worker was started")]
    WorkerUnavailable,
}

/// Native call observations only: Added is not a durable receipt or qualification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExperimentKeyCompletion {
    Added,
    Collision,
    InteractionUnavailable,
    SigningUnavailable,
    Rejected,
    /// The native call may have had effects; no retry or key adoption is allowed.
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExperimentKeyAbandonment {
    Stopped,
    TimedOut,
    OwnerDropped,
}
/// Separate facts preserve a late Added observation after Stop or timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentKeyStatus {
    pub binding: ExperimentKeyBinding,
    pub native_call_started: bool,
    pub worker_finished: bool,
    pub completion: Option<ExperimentKeyCompletion>,
    pub abandonment: Option<ExperimentKeyAbandonment>,
    pub key_taken: bool,
}

type Secret = Arc<Zeroizing<[u8; 32]>>;
struct State {
    binding: ExperimentKeyBinding,
    deadline: Instant,
    call_started: bool,
    worker_finished: bool,
    completion: Option<ExperimentKeyCompletion>,
    abandonment: Option<ExperimentKeyAbandonment>,
    key: Option<Secret>,
    key_taken: bool,
}
impl State {
    fn expire(&mut self) {
        // The enrollment budget ends when the original caller consumes the key.
        // Subsequent volume operations require their own current Stop/authority gates.
        if !self.key_taken && Instant::now() >= self.deadline {
            self.abandon(ExperimentKeyAbandonment::TimedOut);
        }
    }
    fn abandon(&mut self, reason: ExperimentKeyAbandonment) {
        if self.abandonment.is_none() {
            self.abandonment = Some(reason);
        }
        self.key = None;
    }
    fn snapshot(&self) -> ExperimentKeyStatus {
        ExperimentKeyStatus {
            binding: self.binding.clone(),
            native_call_started: self.call_started,
            worker_finished: self.worker_finished,
            completion: self.completion,
            abandonment: self.abandonment,
            key_taken: self.key_taken,
        }
    }
}

/// The only live enrollment owner. Drop disarms consumption but never waits for
/// SecItemAdd, removes an item, or releases the caller's experiment reservation.
/// At most one worker is created by this owner. There is no retry or reconstruction.
pub struct ExperimentKeyEnrollment {
    state: Arc<Mutex<State>>,
}
impl ExperimentKeyEnrollment {
    /// Trusted Rust call only. Starting this is itself an effect; the caller must
    /// already hold its unique admitted experiment. The opaque keepalive must
    /// retain the actual process-lifetime app lock until this worker completes,
    /// even if the enrollment owner is dropped. Storage cannot authenticate it.
    pub fn begin_fresh<K: Send + 'static>(
        binding: ExperimentKeyBinding,
        timeout: Duration,
        keepalive: K,
    ) -> Result<Self, ExperimentKeyError> {
        Self::begin(binding, timeout, native::NativeKeychain, keepalive)
    }

    fn begin<B: NativeBoundary, K: Send + 'static>(
        binding: ExperimentKeyBinding,
        timeout: Duration,
        boundary: B,
        keepalive: K,
    ) -> Result<Self, ExperimentKeyError> {
        if timeout.is_zero() || timeout > MAX_TIMEOUT {
            return Err(ExperimentKeyError::InvalidTimeout);
        }
        let state = Arc::new(Mutex::new(State {
            binding,
            deadline: Instant::now() + timeout,
            call_started: false,
            worker_finished: false,
            completion: None,
            abandonment: None,
            key: None,
            key_taken: false,
        }));
        let worker = state.clone();
        thread::Builder::new()
            .name("qualification-key-enrollment".into())
            .spawn(move || {
                let _keepalive = keepalive;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    #[cfg(target_os = "macos")]
                    objc2::rc::autoreleasepool(|_| run_worker(&worker, boundary));
                    #[cfg(not(target_os = "macos"))]
                    run_worker(&worker, boundary);
                }));
                if result.is_err() {
                    finish(&worker, ExperimentKeyCompletion::Unknown, None);
                }
                let mut state = lock(&worker);
                state.expire();
                state.worker_finished = true;
            })
            .map_err(|_| ExperimentKeyError::WorkerUnavailable)?;
        // Detaching the JoinHandle does not cancel the worker. Its Arc retains
        // the exact request and completion slot through a blocked native call.
        Ok(Self { state })
    }

    /// Bounded in-memory status only; never invokes Keychain or retries.
    pub fn poll(&self) -> ExperimentKeyStatus {
        let mut state = lock(&self.state);
        state.expire();
        state.snapshot()
    }

    /// Monotone disarm. It makes no claim that an in-flight SecItemAdd stopped.
    pub fn abandon(&self, reason: ExperimentKeyAbandonment) {
        lock(&self.state).abandon(reason);
    }

    /// A successful original native call can supply the newly generated key
    /// exactly once. This is not acknowledgment by the experiment journal.
    pub fn take_key_once(&mut self) -> Option<FreshExperimentKey> {
        let mut state = lock(&self.state);
        state.expire();
        if state.abandonment.is_some()
            || state.completion != Some(ExperimentKeyCompletion::Added)
            || state.key_taken
        {
            return None;
        }
        let secret = state.key.take()?;
        state.key_taken = true;
        Some(FreshExperimentKey {
            binding: state.binding.clone(),
            secret,
        })
    }
}
impl Drop for ExperimentKeyEnrollment {
    fn drop(&mut self) {
        self.abandon(ExperimentKeyAbandonment::OwnerDropped);
    }
}

/// Original generated key, without Debug, Clone, serialization or a direct
/// owned-byte extraction method. Trusted Rust can copy a borrowed array; the
/// adapter must check current authority and Stop before
/// each native use; having this key is not permission to create or attach a volume.
pub struct FreshExperimentKey {
    binding: ExperimentKeyBinding,
    secret: Secret,
}
impl FreshExperimentKey {
    pub fn binding(&self) -> &ExperimentKeyBinding {
        &self.binding
    }
    pub fn with_bytes<T>(&self, use_key: impl FnOnce(&[u8; 32]) -> T) -> T {
        use_key(&self.secret)
    }
}

// Implementations exist only here and in cfg(test); no injected backend is
// accepted by any public constructor or deserialized request.
trait NativeBoundary: Send + 'static {
    type Prepared: PreparedAdd;
    fn prepare(
        self,
        binding: &ExperimentKeyBinding,
    ) -> Result<Self::Prepared, ExperimentKeyCompletion>;
}
trait PreparedAdd {
    fn add(self, key: Secret) -> ExperimentKeyCompletion;
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            // A poisoned state must never expose a key. Recover only to retain
            // bounded historical outcome/abandonment facts.
            let mut state = poisoned.into_inner();
            state.abandon(ExperimentKeyAbandonment::Stopped);
            state
        }
    }
}
fn run_worker<B: NativeBoundary>(state: &Mutex<State>, boundary: B) {
    let binding = {
        let mut state = lock(state);
        state.expire();
        if state.abandonment.is_some() {
            return;
        }
        state.binding.clone()
    };
    let prepared = match boundary.prepare(&binding) {
        Ok(prepared) => prepared,
        Err(outcome) => {
            finish(state, outcome, None);
            return;
        }
    };
    let mut key = Arc::new(Zeroizing::new([0u8; 32]));
    if rand::rngs::OsRng
        .try_fill_bytes(Arc::get_mut(&mut key).expect("unshared fresh key").as_mut())
        .is_err()
    {
        finish(state, ExperimentKeyCompletion::Rejected, None);
        return;
    }
    {
        let mut state = lock(state);
        state.expire();
        if state.abandonment.is_some() {
            return;
        }
        // Conservatively marks possible entry into SecItemAdd. Stop racing this
        // point can disarm consumption, but cannot prove absence of native effects.
        state.call_started = true;
    }
    let outcome = prepared.add(key.clone());
    finish(state, outcome, Some(key));
}
fn finish(state: &Mutex<State>, completion: ExperimentKeyCompletion, key: Option<Secret>) {
    let mut state = lock(state);
    state.expire();
    if state.completion.is_some() {
        state.abandon(ExperimentKeyAbandonment::Stopped);
        return;
    }
    if state.call_started
        && completion == ExperimentKeyCompletion::Added
        && state.abandonment.is_none()
    {
        state.key = key;
    }
    state.completion = Some(completion);
}

fn valid_application_group(value: &str) -> bool {
    value
        .strip_suffix(APPLICATION_SUFFIX)
        .is_some_and(|prefix| {
            prefix.len() == 10
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

#[cfg(target_os = "macos")]
#[path = "experiment_key_macos.rs"]
mod native;
#[cfg(not(target_os = "macos"))]
mod native {
    use super::*;
    pub(super) struct NativeKeychain;
    impl NativeBoundary for NativeKeychain {
        type Prepared = Self;
        fn prepare(self, _: &ExperimentKeyBinding) -> Result<Self, ExperimentKeyCompletion> {
            Err(ExperimentKeyCompletion::SigningUnavailable)
        }
    }
    impl PreparedAdd for NativeKeychain {
        fn add(self, _: Secret) -> ExperimentKeyCompletion {
            ExperimentKeyCompletion::Rejected
        }
    }
}

/// Shared fixed application access-group policy for native external credentials.
/// Reads this process's signed metadata only; it does not access any Keychain item.
#[cfg(target_os = "macos")]
pub(crate) fn native_credential_access_group() -> Option<String> {
    native::application_group().ok()
}

#[cfg(test)]
#[path = "experiment_key_tests.rs"]
mod tests;
