//! Negative-only original cancellation. This private constructor is used by the
//! actual native Send owner; saved IDs/receipts cannot recreate the live signal.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

struct Signal {
    identity: RequestIdentity,
    provider: ArchiveProvider,
    requested: AtomicBool,
}
/// Cloning only shares the same one-way cancellation signal. There is no reset,
/// dispatch, settlement, writer/run accessor, deserializer or receipt constructor.
#[derive(Clone)]
pub struct NativeOrdinarySendControl {
    signal: Arc<Signal>,
}
impl NativeOrdinarySendControl {
    pub(super) fn new(identity: RequestIdentity, provider: ArchiveProvider) -> Self {
        Self {
            signal: Arc::new(Signal {
                identity,
                provider,
                requested: AtomicBool::new(false),
            }),
        }
    }
    pub fn identity(&self) -> &RequestIdentity {
        &self.signal.identity
    }
    pub fn provider(&self) -> ArchiveProvider {
        self.signal.provider
    }
    pub fn requested(&self) -> bool {
        self.signal.requested.load(Ordering::Acquire)
    }
    /// No current access, account, body, Store lock, or new Core is required to
    /// cancel this exact retained original. Requested does not mean stopped.
    pub fn request_stop(&self) {
        self.signal.requested.store(true, Ordering::Release);
    }
    pub fn is_same_original(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.signal, &other.signal)
    }
    pub(super) fn require_not_cancelled(&self) -> Result<()> {
        if self.requested() {
            Err(invalid(
                "Stop was requested for this original send. No next native stage was started.",
            ))
        } else {
            Ok(())
        }
    }
}
