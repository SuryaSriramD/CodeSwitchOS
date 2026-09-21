//! Read-only metadata screening before a future user-facing reservation path.
//! A compatible description is never Keychain acceptance or native authority.
use serde::Serialize;
use std::collections::BTreeSet;

const MAX_GROUPS: usize = 32;
const MAX_VALUE_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentSigningPreflightState {
    KnownUnavailable,
    MetadataCompatibleUnverified,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExperimentSigningPreflightReason {
    UnsupportedPlatform,
    MetadataReadUnavailable,
    ApplicationIdentifierMissing,
    ApplicationIdentifierMalformed,
    AccessGroupsMissing,
    AccessGroupsMalformed,
    ExactPrivateAccessGroupMissing,
}
/// Presentation facts only. No Deserialize, permit, enrollment or readiness API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentSigningPreflight {
    pub state: ExperimentSigningPreflightState,
    pub reasons: BTreeSet<ExperimentSigningPreflightReason>,
    pub read_only: bool,
    pub keychain_acceptance_observed: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone)]
pub(super) enum MetadataValue<T> {
    Missing,
    Malformed,
    Value(T),
}
pub(super) struct SigningMetadata {
    pub application_identifier: MetadataValue<String>,
    pub access_groups: MetadataValue<Vec<String>>,
}
/// Reads only this process's signed entitlement metadata. It neither invokes
/// SecItem/LAContext nor writes/reads key material. Repeat independently before
/// a future reservation; a saved favorable report must not authorize work.
pub fn experiment_signing_preflight() -> ExperimentSigningPreflight {
    #[cfg(target_os = "macos")]
    {
        classify(super::native::read_signing_metadata())
    }
    #[cfg(not(target_os = "macos"))]
    {
        unavailable(ExperimentSigningPreflightReason::UnsupportedPlatform)
    }
}
fn unavailable(reason: ExperimentSigningPreflightReason) -> ExperimentSigningPreflight {
    ExperimentSigningPreflight {
        state: ExperimentSigningPreflightState::KnownUnavailable,
        reasons: BTreeSet::from([reason]),
        read_only: true,
        keychain_acceptance_observed: false,
        execution_available: false,
    }
}
pub(super) fn classify(metadata: Result<SigningMetadata, ()>) -> ExperimentSigningPreflight {
    use ExperimentSigningPreflightReason::*;
    let Ok(metadata) = metadata else {
        return unavailable(MetadataReadUnavailable);
    };
    let mut reasons = BTreeSet::new();
    let app = match metadata.application_identifier {
        MetadataValue::Missing => {
            reasons.insert(ApplicationIdentifierMissing);
            None
        }
        MetadataValue::Malformed => {
            reasons.insert(ApplicationIdentifierMalformed);
            None
        }
        MetadataValue::Value(value)
            if value.len() <= MAX_VALUE_BYTES && super::valid_application_group(&value) =>
        {
            Some(value)
        }
        MetadataValue::Value(_) => {
            reasons.insert(ApplicationIdentifierMalformed);
            None
        }
    };
    match metadata.access_groups {
        MetadataValue::Missing => {
            reasons.insert(AccessGroupsMissing);
        }
        MetadataValue::Malformed => {
            reasons.insert(AccessGroupsMalformed);
        }
        MetadataValue::Value(groups) => {
            if groups.len() > MAX_GROUPS
                || groups.iter().any(|s| {
                    s.is_empty()
                        || s.len() > MAX_VALUE_BYTES
                        || !s.is_ascii()
                        || s.bytes().any(|b| b.is_ascii_control())
                })
            {
                reasons.insert(AccessGroupsMalformed);
            } else if app
                .as_ref()
                .is_some_and(|app| !groups.iter().any(|group| group == app))
            {
                reasons.insert(ExactPrivateAccessGroupMissing);
            }
        }
    }
    ExperimentSigningPreflight {
        state: if reasons.is_empty() {
            ExperimentSigningPreflightState::MetadataCompatibleUnverified
        } else {
            ExperimentSigningPreflightState::KnownUnavailable
        },
        reasons,
        read_only: true,
        keychain_acceptance_observed: false,
        execution_available: false,
    }
}

#[cfg(test)]
#[path = "experiment_signing_preflight_tests.rs"]
mod tests;
