//! Read-only host prerequisites for the conditional continuity isolation design.
//! No guest, configuration, provider, account or permission is created here.
//! Deserialized copies are historical observations, never launch authority.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Platform {
    Macos,
    Unsupported,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Support {
    Supported,
    Unsupported,
    ApiUnavailable,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Entitlement {
    Present,
    Absent,
    Disabled,
    InvalidType,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Scope {
    CurrentProcess,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Provisioning {
    NativeGuestOwnerUnavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Execution {
    Unavailable,
}

/// A finite, secret-free report. There is intentionally no accepting state or
/// conversion into a native profile, prepared message or retained launch owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinuityIsolationObservation {
    scope: Scope,
    platform: Platform,
    virtualization: Support,
    entitlement: Entitlement,
    provisioning: Provisioning,
    execution: Execution,
}
impl ContinuityIsolationObservation {
    pub fn is_consistent(&self) -> bool {
        self.platform == Platform::Macos
            || (self.virtualization == Support::ApiUnavailable
                && self.entitlement == Entitlement::Unknown)
    }

    /// Negative explanation only. Even both affirmative host observations cannot
    /// supply the absent guest, endpoint-death, account or provider qualification.
    pub fn refusal_message(&self) -> &'static str {
        match (self.platform, self.virtualization, self.entitlement) {
            (Platform::Unsupported, _, _) => "Continuity sending is unavailable on this computer. A supported isolated runtime is required. No message was prepared or submitted.",
            (_, Support::Unsupported | Support::ApiUnavailable, _) => "Continuity sending is unavailable: this computer does not report the required isolation support. No message was prepared or submitted.",
            (_, Support::Supported, Entitlement::Absent | Entitlement::Disabled) => "Continuity sending is unavailable: this app does not have the required permission to run an isolated runtime. No message was prepared or submitted.",
            (_, Support::Supported, Entitlement::Present) => "Continuity sending is unavailable: an isolated runtime is not available. Host support and app permissions alone cannot enable sending. No message was prepared or submitted.",
            _ => "Continuity sending is unavailable: the isolation requirements could not be verified. No message was prepared or submitted.",
        }
    }
}

// Only finite SDK classifications cross FFI. No raw CF object, entitlement value,
// path, signing identity, provider credential, errno or error text escapes.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
#[repr(C)]
struct HostFacts {
    support: u32,
    entitlement_query: u32,
    entitlement_value: u32,
}

#[cfg(any(target_os = "macos", test))]
fn from_sdk(facts: HostFacts) -> ContinuityIsolationObservation {
    let virtualization = match facts.support {
        1 => Support::Supported,
        2 => Support::Unsupported,
        3 => Support::ApiUnavailable,
        _ => Support::Unknown,
    };
    let entitlement = match (facts.entitlement_query, facts.entitlement_value) {
        (1, 0) => Entitlement::Absent,
        (1, 1) => Entitlement::Present,
        (1, 2) => Entitlement::Disabled,
        (1, 3) => Entitlement::InvalidType,
        _ => Entitlement::Unknown,
    };
    ContinuityIsolationObservation {
        scope: Scope::CurrentProcess,
        platform: Platform::Macos,
        virtualization,
        entitlement,
        provisioning: Provisioning::NativeGuestOwnerUnavailable,
        execution: Execution::Unavailable,
    }
}

/// Reads two SDK facts about this host/current app process. Does not instantiate
/// any VM/configuration, inspect guest disks, run a command, or change signing.
pub fn observe_continuity_isolation_host() -> ContinuityIsolationObservation {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn codeswitch_continuity_isolation_host(facts: *mut HostFacts);
        }
        let mut facts = HostFacts::default();
        // The fixed shim writes exactly three u32 values, with unknown defaults.
        unsafe {
            codeswitch_continuity_isolation_host(&mut facts);
        }
        from_sdk(facts)
    }
    #[cfg(not(target_os = "macos"))]
    {
        ContinuityIsolationObservation {
            scope: Scope::CurrentProcess,
            platform: Platform::Unsupported,
            virtualization: Support::ApiUnavailable,
            entitlement: Entitlement::Unknown,
            provisioning: Provisioning::NativeGuestOwnerUnavailable,
            execution: Execution::Unavailable,
        }
    }
}

#[cfg(test)]
#[path = "ordinary_isolation_host_tests.rs"]
mod tests;
