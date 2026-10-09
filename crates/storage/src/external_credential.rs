//! Native credential custody only. No credential bytes enter Store or serde.
//! The caller durably reserves the exact slot and retains this original owner
//! before add. A slot/receipt is data, never an account or dispatch authority.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub const MAX_EXTERNAL_TOKEN_BYTES: usize = 4096;
pub const EXTERNAL_CREDENTIAL_SERVICE: &str = "dev.codeswitchos.desktop.external-token-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalCredentialBinding {
    pub connection_id: Uuid,
    pub account_id: Uuid,
    pub reference_id: Uuid,
    pub authorization_generation: u64,
    pub credential_generation: u64,
    pub configuration_digest: String,
}
impl ExternalCredentialBinding {
    fn valid(&self) -> bool {
        !self.connection_id.is_nil()
            && !self.account_id.is_nil()
            && !self.reference_id.is_nil()
            && self.authorization_generation > 0
            && self.credential_generation > 0
            && self.configuration_digest.len() == 64
            && self
                .configuration_digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    fn account(&self) -> String {
        format!(
            "external-token-v1:{}:{}:{}:{}:{}:{}",
            self.connection_id,
            self.account_id,
            self.reference_id,
            self.authorization_generation,
            self.credential_generation,
            self.configuration_digest
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExternalCredentialError {
    #[error("The native credential binding is invalid.")]
    InvalidBinding,
    #[error("Enter a token of at most 4096 bytes without whitespace or control characters.")]
    InvalidToken,
    #[error("The original credential attempt was already used.")]
    AlreadyAttempted,
    #[error("The original native credential is unavailable.")]
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalCredentialCompletion {
    Added,
    Collision,
    SigningUnavailable,
    InteractionUnavailable,
    UnsupportedPlatform,
    StoppedBeforeCall,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalCredentialPhase {
    Prepared,
    Attempted,
    Completed(ExternalCredentialCompletion),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalCredentialStatus {
    pub phase: ExternalCredentialPhase,
    pub native_call_started: bool,
    pub stopped: bool,
    pub original_secret_retained: bool,
}
/// Negative control only, including while the original OS call is blocked.
/// Stop does not cancel SecItemAdd or prove that no item was created.
#[derive(Clone)]
pub struct ExternalCredentialStop(Arc<AtomicBool>);
impl ExternalCredentialStop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
type Secret = Arc<Zeroizing<Vec<u8>>>;
trait Boundary {
    fn add(
        &mut self,
        binding: &ExternalCredentialBinding,
        secret: Secret,
        stop: &ExternalCredentialStop,
        native_call_started: &mut bool,
    ) -> ExternalCredentialCompletion;
    fn matches(
        &mut self,
        binding: &ExternalCredentialBinding,
        secret: &[u8],
        stop: &ExternalCredentialStop,
    ) -> bool;
}

/// No Clone, Debug, serde, historical-reference constructor, owned-byte getter,
/// implicit worker or Drop cleanup. An enclosing original native worker must
/// retain this value through every OS call and join; cancellation cannot drop
/// that worker's custody. Account/repository access is checked by the broker.
pub struct NativeExternalCredential {
    owner: Owner<native::Keychain>,
}
struct Owner<B: Boundary> {
    binding: ExternalCredentialBinding,
    secret: Option<Secret>,
    boundary: B,
    stop: ExternalCredentialStop,
    phase: ExternalCredentialPhase,
    native_call_started: bool,
}
impl NativeExternalCredential {
    /// Trusted native entry only; this function performs no IO or authorization.
    pub fn prepare(
        binding: ExternalCredentialBinding,
        token: Zeroizing<Vec<u8>>,
    ) -> Result<Self, ExternalCredentialError> {
        Ok(Self {
            owner: Owner::prepare(binding, token, native::Keychain::default())?,
        })
    }
    pub fn binding(&self) -> &ExternalCredentialBinding {
        &self.owner.binding
    }
    pub fn stop_handle(&self) -> ExternalCredentialStop {
        self.owner.stop.clone()
    }
    pub fn status(&self) -> ExternalCredentialStatus {
        self.owner.status()
    }
    /// Caller holds the same original durable setup/admission and native slot.
    /// No update, duplicate adoption, retry or secret read occurs on this path.
    pub fn attempt_add(&mut self) -> Result<ExternalCredentialCompletion, ExternalCredentialError> {
        self.owner.add()
    }
    /// Borrow only for native request construction. The caller must surround
    /// this with current grant/repository/copy/Core/lifecycle checks and spend
    /// its original dispatch permit at handoff. Neither success nor this value
    /// is network authority. The callback must not serialize/log the token.
    pub fn with_native_secret<T>(
        &mut self,
        expected: &ExternalCredentialBinding,
        use_token: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ExternalCredentialError> {
        self.owner.with_secret(expected, use_token)
    }
}
impl<B: Boundary> Owner<B> {
    fn prepare(
        binding: ExternalCredentialBinding,
        token: Zeroizing<Vec<u8>>,
        boundary: B,
    ) -> Result<Self, ExternalCredentialError> {
        if !binding.valid() {
            return Err(ExternalCredentialError::InvalidBinding);
        }
        // Bearer b64token grammar, with padding only at the end. Do not trim,
        // normalize, encode or accept injected header/control characters.
        let mut padding = false;
        let valid = !token.is_empty()
            && token.len() <= MAX_EXTERNAL_TOKEN_BYTES
            && token.iter().all(|b| {
                if *b == b'=' {
                    padding = true;
                    true
                } else {
                    !padding && (b.is_ascii_alphanumeric() || b"-._~+/".contains(b))
                }
            })
            && token[0] != b'=';
        if !valid {
            return Err(ExternalCredentialError::InvalidToken);
        }
        Ok(Self {
            binding,
            secret: Some(Arc::new(token)),
            boundary,
            stop: ExternalCredentialStop(Arc::new(AtomicBool::new(false))),
            phase: ExternalCredentialPhase::Prepared,
            native_call_started: false,
        })
    }
    fn status(&self) -> ExternalCredentialStatus {
        ExternalCredentialStatus {
            phase: self.phase,
            native_call_started: self.native_call_started,
            stopped: self.stop.is_stopped(),
            original_secret_retained: self.secret.is_some(),
        }
    }
    fn add(&mut self) -> Result<ExternalCredentialCompletion, ExternalCredentialError> {
        if self.phase != ExternalCredentialPhase::Prepared {
            return Err(ExternalCredentialError::AlreadyAttempted);
        }
        self.phase = ExternalCredentialPhase::Attempted;
        let result = if self.stop.is_stopped() {
            ExternalCredentialCompletion::StoppedBeforeCall
        } else {
            let secret = Arc::clone(
                self.secret
                    .as_ref()
                    .ok_or(ExternalCredentialError::Unavailable)?,
            );
            self.boundary.add(
                &self.binding,
                secret,
                &self.stop,
                &mut self.native_call_started,
            )
        };
        self.phase = ExternalCredentialPhase::Completed(result);
        if result != ExternalCredentialCompletion::Added || self.stop.is_stopped() {
            self.secret = None;
        }
        Ok(result)
    }
    fn with_secret<T>(
        &mut self,
        expected: &ExternalCredentialBinding,
        use_token: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ExternalCredentialError> {
        if self.stop.is_stopped() {
            self.secret = None;
            return Err(ExternalCredentialError::Unavailable);
        }
        if self.phase != ExternalCredentialPhase::Completed(ExternalCredentialCompletion::Added)
            || expected != &self.binding
        {
            return Err(ExternalCredentialError::Unavailable);
        }
        struct OriginalUse {
            stop: ExternalCredentialStop,
            completed: bool,
        }
        impl Drop for OriginalUse {
            fn drop(&mut self) {
                if !self.completed {
                    self.stop.stop();
                }
            }
        }
        let mut original_use = OriginalUse {
            stop: self.stop.clone(),
            completed: false,
        };
        let secret = self
            .secret
            .as_ref()
            .ok_or(ExternalCredentialError::Unavailable)?;
        if !self.boundary.matches(&self.binding, secret, &self.stop) || self.stop.is_stopped() {
            self.stop.stop();
            self.secret = None;
            return Err(ExternalCredentialError::Unavailable);
        }
        let result = use_token(secret);
        if self.stop.is_stopped() {
            self.secret = None;
            return Err(ExternalCredentialError::Unavailable);
        }
        original_use.completed = true;
        Ok(result)
    }
}
impl<B: Boundary> Drop for Owner<B> {
    fn drop(&mut self) {
        self.stop.stop();
    }
}
#[cfg(target_os = "macos")]
#[path = "external_credential_macos.rs"]
mod native;
#[cfg(not(target_os = "macos"))]
mod native {
    use super::*;
    #[derive(Default)]
    pub(super) struct Keychain;
    impl Boundary for Keychain {
        fn add(
            &mut self,
            _: &ExternalCredentialBinding,
            _: Secret,
            _: &ExternalCredentialStop,
            _: &mut bool,
        ) -> ExternalCredentialCompletion {
            ExternalCredentialCompletion::UnsupportedPlatform
        }
        fn matches(
            &mut self,
            _: &ExternalCredentialBinding,
            _: &[u8],
            _: &ExternalCredentialStop,
        ) -> bool {
            false
        }
    }
}
#[cfg(test)]
#[path = "external_credential_tests.rs"]
mod tests;
