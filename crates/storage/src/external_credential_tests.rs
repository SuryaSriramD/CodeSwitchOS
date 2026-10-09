//! Pure native ownership and OS-adapter fixtures. No user Keychain or token UI.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Default)]
struct Calls {
    add: AtomicUsize,
    read: AtomicUsize,
    callback: AtomicUsize,
}
struct Fixture {
    calls: Arc<Calls>,
    result: ExternalCredentialCompletion,
    matches: bool,
    stop_add: bool,
    stop_read: bool,
    panic_add: bool,
}
impl Boundary for Fixture {
    fn add(
        &mut self,
        _: &ExternalCredentialBinding,
        _: Secret,
        stop: &ExternalCredentialStop,
        started: &mut bool,
    ) -> ExternalCredentialCompletion {
        self.calls.add.fetch_add(1, Ordering::SeqCst);
        *started = true;
        if self.stop_add {
            stop.stop();
        }
        assert!(
            !self.panic_add,
            "synthetic original add reply lost by unwind"
        );
        self.result
    }
    fn matches(
        &mut self,
        _: &ExternalCredentialBinding,
        _: &[u8],
        stop: &ExternalCredentialStop,
    ) -> bool {
        self.calls.read.fetch_add(1, Ordering::SeqCst);
        if self.stop_read {
            stop.stop();
        }
        self.matches
    }
}
pub(super) fn binding() -> ExternalCredentialBinding {
    ExternalCredentialBinding {
        connection_id: Uuid::from_u128(1),
        account_id: Uuid::from_u128(2),
        reference_id: Uuid::from_u128(3),
        authorization_generation: 4,
        credential_generation: 5,
        configuration_digest: "a".repeat(64),
    }
}
fn fixture(result: ExternalCredentialCompletion) -> (Owner<Fixture>, Arc<Calls>) {
    let calls = Arc::new(Calls::default());
    let native = Fixture {
        calls: Arc::clone(&calls),
        result,
        matches: true,
        stop_add: false,
        stop_read: false,
        panic_add: false,
    };
    (
        Owner::prepare(
            binding(),
            Zeroizing::new(b"github_synthetic_fixture_token".to_vec()),
            native,
        )
        .unwrap(),
        calls,
    )
}
#[test]
fn native_input_rejects_header_injection_and_invalid_binding_before_any_os_call() {
    for value in [
        b"".as_slice(),
        b" bearer",
        b"bearer ",
        b"a\rb",
        b"a\nb",
        b"a\0b",
        b"a:b",
        b"=a",
        b"a=b",
    ] {
        assert!(matches!(
            NativeExternalCredential::prepare(binding(), Zeroizing::new(value.to_vec())),
            Err(ExternalCredentialError::InvalidToken)
        ));
    }
    assert!(NativeExternalCredential::prepare(
        binding(),
        Zeroizing::new(vec![b'a'; MAX_EXTERNAL_TOKEN_BYTES + 1])
    )
    .is_err());
    assert!(NativeExternalCredential::prepare(
        binding(),
        Zeroizing::new(vec![b'a'; MAX_EXTERNAL_TOKEN_BYTES])
    )
    .is_ok());
    for token in ["github_pat_fixture", "ghp_synthetic", "a-b.c_d~e+f/g=="] {
        let prepared =
            NativeExternalCredential::prepare(binding(), Zeroizing::new(token.as_bytes().to_vec()))
                .unwrap();
        assert_eq!(prepared.status().phase, ExternalCredentialPhase::Prepared);
        assert!(!prepared.status().native_call_started);
    }
    let mut invalid = binding();
    invalid.configuration_digest = "G".repeat(64);
    assert!(matches!(
        NativeExternalCredential::prepare(invalid, Zeroizing::new(b"synthetic".to_vec())),
        Err(ExternalCredentialError::InvalidBinding)
    ));
    let mut invalid = binding();
    invalid.reference_id = Uuid::nil();
    assert!(
        NativeExternalCredential::prepare(invalid, Zeroizing::new(b"synthetic".to_vec())).is_err()
    );
}
#[test]
fn collision_unknown_and_denied_add_never_adopt_or_retry_the_item() {
    for result in [
        ExternalCredentialCompletion::Collision,
        ExternalCredentialCompletion::Unknown,
        ExternalCredentialCompletion::SigningUnavailable,
        ExternalCredentialCompletion::InteractionUnavailable,
        ExternalCredentialCompletion::UnsupportedPlatform,
    ] {
        let (mut owner, calls) = fixture(result);
        assert_eq!(owner.add().unwrap(), result);
        assert_eq!(owner.add(), Err(ExternalCredentialError::AlreadyAttempted));
        assert_eq!(
            owner.with_secret(&binding(), |_| calls
                .callback
                .fetch_add(1, Ordering::SeqCst)),
            Err(ExternalCredentialError::Unavailable)
        );
        assert_eq!(calls.add.load(Ordering::SeqCst), 1);
        assert_eq!(calls.read.load(Ordering::SeqCst), 0);
        assert_eq!(calls.callback.load(Ordering::SeqCst), 0);
        assert!(!owner.status().original_secret_retained);
    }
}
#[test]
fn original_add_is_spent_before_unwind_and_cannot_be_restored_from_its_binding() {
    let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
    owner.boundary.panic_add = true;
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.add())).is_err());
    assert_eq!(owner.status().phase, ExternalCredentialPhase::Attempted);
    assert!(owner.status().native_call_started);
    assert_eq!(owner.add(), Err(ExternalCredentialError::AlreadyAttempted));
    assert!(owner.with_secret(&binding(), |_| ()).is_err());
    assert_eq!(calls.add.load(Ordering::SeqCst), 1);
    assert_eq!(calls.read.load(Ordering::SeqCst), 0);
}
#[test]
fn stop_before_add_prevents_os_entry_and_late_added_result_stays_stopped() {
    for late in [false, true] {
        let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
        if late {
            owner.boundary.stop_add = true;
        } else {
            owner.stop.stop();
        }
        let result = owner.add().unwrap();
        assert_eq!(
            result,
            if late {
                ExternalCredentialCompletion::Added
            } else {
                ExternalCredentialCompletion::StoppedBeforeCall
            }
        );
        assert_eq!(calls.add.load(Ordering::SeqCst), usize::from(late));
        assert_eq!(owner.status().native_call_started, late);
        assert!(owner.status().stopped);
        assert!(!owner.status().original_secret_retained);
        assert!(owner
            .with_secret::<()>(&binding(), |_| panic!("stopped secret must not escape"))
            .is_err());
        assert_eq!(owner.add(), Err(ExternalCredentialError::AlreadyAttempted));
    }
}
#[test]
fn every_use_checks_original_item_and_exact_account_generation_without_ambient_lookup() {
    let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
    assert!(owner.with_secret(&binding(), |_| ()).is_err());
    assert_eq!(calls.read.load(Ordering::SeqCst), 0);
    owner.add().unwrap();
    let mut changed = binding();
    changed.credential_generation += 1;
    assert!(owner.with_secret(&changed, |_| ()).is_err());
    changed = binding();
    changed.account_id = Uuid::from_u128(99);
    assert!(owner.with_secret(&changed, |_| ()).is_err());
    changed = binding();
    changed.reference_id = Uuid::from_u128(99);
    assert!(owner.with_secret(&changed, |_| ()).is_err());
    assert_eq!(calls.read.load(Ordering::SeqCst), 0);
    for expected in 1..=2 {
        let length = owner
            .with_secret(&binding(), |value| {
                calls.callback.fetch_add(1, Ordering::SeqCst);
                value.len()
            })
            .unwrap();
        assert_eq!(length, b"github_synthetic_fixture_token".len());
        assert_eq!(calls.read.load(Ordering::SeqCst), expected);
    }
    assert_eq!(calls.add.load(Ordering::SeqCst), 1);
}
#[test]
fn missing_or_replaced_item_permanently_disarms_original_credential() {
    let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
    owner.add().unwrap();
    owner.boundary.matches = false;
    assert!(owner
        .with_secret::<()>(&binding(), |_| panic!("changed item"))
        .is_err());
    owner.boundary.matches = true;
    assert!(owner
        .with_secret::<()>(&binding(), |_| panic!("cannot revive"))
        .is_err());
    assert_eq!(calls.read.load(Ordering::SeqCst), 1);
    assert!(owner.status().stopped);
    assert!(!owner.status().original_secret_retained);
}
#[test]
fn stop_during_original_read_or_callback_withholds_result_and_future_secret_use() {
    for during_read in [true, false] {
        let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
        owner.add().unwrap();
        owner.boundary.stop_read = during_read;
        let stop = owner.stop.clone();
        assert!(owner
            .with_secret(&binding(), |_| {
                calls.callback.fetch_add(1, Ordering::SeqCst);
                stop.stop();
                7
            })
            .is_err());
        assert_eq!(
            calls.callback.load(Ordering::SeqCst),
            usize::from(!during_read)
        );
        assert!(owner
            .with_secret::<()>(&binding(), |_| panic!("cannot revive"))
            .is_err());
        assert_eq!(calls.read.load(Ordering::SeqCst), 1);
        assert!(!owner.status().original_secret_retained);
    }
}
#[test]
fn callback_unwind_and_original_drop_disarm_retained_negative_control() {
    let (mut owner, calls) = fixture(ExternalCredentialCompletion::Added);
    owner.add().unwrap();
    let stop = owner.stop.clone();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: Result<(), _> = owner.with_secret(&binding(), |_| {
            panic!("synthetic request construction panic")
        });
    }))
    .is_err());
    assert!(stop.is_stopped());
    assert!(owner.with_secret(&binding(), |_| ()).is_err());
    assert_eq!(calls.read.load(Ordering::SeqCst), 1);
    let (owner, _) = fixture(ExternalCredentialCompletion::Added);
    let stop = owner.stop.clone();
    drop(owner);
    assert!(stop.is_stopped());
}
