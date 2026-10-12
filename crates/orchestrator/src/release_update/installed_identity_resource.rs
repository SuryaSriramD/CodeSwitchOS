//! Passive bytes inside the app signature. Parsing is never signature proof,
//! installed-owner custody, rollout identity or replacement authority.
use super::{refusal, BundleCompatibilityObservation, ReleaseChannel, ReleaseVersion};
use crate::Result;
use serde::{Deserialize, Serialize};

pub(super) const RESOURCE: &str =
    "CodeSwitchOS.app/Contents/Resources/resources/release-identity.json";
pub(super) const MAX_BYTES: usize = 4096;
pub(super) const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReleaseIdentityResource {
    pub format: u32,
    pub release_sequence: u64,
    pub channel: ReleaseChannel,
    pub version: ReleaseVersion,
    pub platform: String,
    pub application_build_uuid: String,
    pub helper_build_uuid: String,
}
impl ReleaseIdentityResource {
    /// `actual` comes from independent held app/helper descriptors in the native
    /// owner. This result is still private passive metadata until signature and
    /// original loaded-image/source checks finish on that same retained owner.
    pub(super) fn parse(bytes: &[u8], actual: &BundleCompatibilityObservation) -> Result<Self> {
        let invalid = || {
            refusal("installed release identity is absent, invalid or does not match the original binaries")
        };
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let uuid = |v: &str| {
            v.len() == 32
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && v.bytes().any(|b| b != b'0')
        };
        if value.format != 1
            || !(1..=MAX_SEQUENCE).contains(&value.release_sequence)
            || value.platform != "macos_aarch64"
            || !matches!(actual.format, 1 | 2 | 3 | 4)
            || actual.platform != value.platform
            || !uuid(&value.application_build_uuid)
            || !uuid(&value.helper_build_uuid)
            || value.application_build_uuid != actual.application.build_uuid
            || value.helper_build_uuid != actual.helper.build_uuid
            || value.version != actual.application.version
            || value.version != actual.helper.version
            || actual.application.runner_protocols != actual.helper.runner_protocols
        {
            return Err(invalid());
        }
        Ok(value)
    }
}

#[cfg(test)]
#[path = "installed_identity_resource_tests.rs"]
mod tests;
