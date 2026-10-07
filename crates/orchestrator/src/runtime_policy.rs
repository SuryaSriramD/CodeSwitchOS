//! Signed publisher restrictions narrow new inference; they never enroll a
//! profile, authorize spending, or settle a process. Trust is compiled native
//! configuration, never a field of an IPC request or stored manifest.
mod signature;
pub(crate) mod storage;
pub use signature::{
    NativePolicyKey, NativePolicyTrust, PolicyAuthMode, RuntimePermission, RuntimePolicyPayload,
    SignedRuntimePolicy,
};
pub use storage::{PolicyBinding, PolicyReadiness, PolicyReceipt};

// Deliberately empty until a reviewed release provisions real publisher keys.
// Test keys must never be added here, including in an all-features build.
pub const PRODUCTION_TRUST: NativePolicyTrust = NativePolicyTrust::pinned(&[]);

#[cfg(test)]
pub(crate) mod tests;
