use super::refusal;
use crate::Result;
use serde::{Deserialize, Serialize};

pub(super) const APP: &str = "CodeSwitchOS.app";
pub(super) const APP_ID: &str = "dev.codeswitchos.desktop";
pub(super) const MAIN: &str = "CodeSwitchOS.app/Contents/MacOS/codeswitch-desktop";
pub(super) const HELPER: &str = "CodeSwitchOS.app/Contents/MacOS/codeswitch-runner-sidecar";
pub(super) const INFO: &str = "CodeSwitchOS.app/Contents/Info.plist";
pub(super) const MAX_ENTRIES: usize = 10_000;
pub(super) const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(super) const MAX_FILE: u64 = 1024 * 1024 * 1024;
pub(super) const MAX_PATH_BYTES: usize = 2 * 1024 * 1024;
pub(super) const MAX_TAR_BYTES: u64 = MAX_BYTES + MAX_ENTRIES as u64 * 1024 + 10_240;

/// Native composition only: an IPC/document cannot provide this trust anchor.
/// The helper identifier must be the exact distribution-signing identifier,
/// not inferred from a filename or untrusted `codesign --display` output.
pub struct NativeBundlePublisher {
    pub team: &'static str,
    pub helper_identifier: &'static str,
}
#[derive(Clone, Copy)]
pub struct NativeBundleTrust(Option<&'static NativeBundlePublisher>);
impl NativeBundleTrust {
    pub const fn pinned(publisher: &'static NativeBundlePublisher) -> Self {
        Self(Some(publisher))
    }
    pub const fn unprovisioned() -> Self {
        Self(None)
    }
    pub(super) fn observation(self) -> Result<BundlePublisherObservation> {
        let publisher = self
            .0
            .ok_or_else(|| refusal("no native bundle publisher is provisioned"))?;
        let value = BundlePublisherObservation {
            team: publisher.team.into(),
            helper_identifier: publisher.helper_identifier.into(),
        };
        value.validate()?;
        Ok(value)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundlePublisherObservation {
    pub team: String,
    pub helper_identifier: String,
}
impl BundlePublisherObservation {
    pub(super) fn validate(&self) -> Result<()> {
        if self.team.len() != 10
            || !self
                .team
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || self.helper_identifier.is_empty()
            || self.helper_identifier.len() > 128
            || !self
                .helper_identifier
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err(refusal("native bundle publisher binding is invalid"));
        }
        Ok(())
    }
    pub(super) fn requirement(&self, helper: bool) -> String {
        let identifier = if helper {
            self.helper_identifier.as_str()
        } else {
            APP_ID
        };
        // Requirement evaluation, not display text, proves both Developer ID
        // certificate purpose and exact native team/code identity.
        format!("=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{}\" and identifier \"{}\"", self.team, identifier)
    }
}
pub(super) fn path(raw: &[u8], directory: bool) -> Result<String> {
    if raw.is_empty() || raw.len() > 256 || !raw.is_ascii() {
        return Err(refusal(
            "release archive path exceeds the supported USTAR boundary",
        ));
    }
    let raw = if directory && raw.last() == Some(&b'/') {
        &raw[..raw.len() - 1]
    } else {
        raw
    };
    if raw
        .iter()
        .any(|c| c.is_ascii_control() || b"\\:".contains(c))
    {
        return Err(refusal("release archive path is unsupported"));
    }
    let text = std::str::from_utf8(raw).map_err(|_| refusal("release archive path is invalid"))?;
    let parts: Vec<_> = text.split('/').collect();
    if parts.len() > 32
        || parts[0] != APP
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with("._"))
    {
        return Err(refusal(
            "release archive path escapes its fixed application layout",
        ));
    }
    if text == APP && !directory {
        return Err(refusal("release application root must be a directory"));
    }
    Ok(text.into())
}

pub(super) fn arm64(header: &[u8]) -> Result<()> {
    // Exact thin 64-bit little-endian Mach-O and CPU_TYPE_ARM64. Universal,
    // foreign-architecture and script files are not this release platform.
    if header.len() < 32
        || header[..4] != [0xcf, 0xfa, 0xed, 0xfe]
        || header[4..8] != [0x0c, 0x00, 0x00, 0x01]
        || header[8..12] != [0, 0, 0, 0]
        || header[12..16] != [2, 0, 0, 0]
    {
        return Err(refusal(
            "release executable is not a thin arm64 Mach-O executable",
        ));
    }
    Ok(())
}
