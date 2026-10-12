//! Passive capabilities, independently matched to both signed binary identities.
//! These serializable observations are never installation or rollback authority.
use super::{persist, refusal, ReleaseVersion};
use crate::Result;
use codeswitch_runner::build_compatibility::{
    CANONICAL_EVIDENCE_MAGIC, LEGACY_MAGIC, MAGIC, REQUEST_CLAIM_MAGIC, STAMP_BYTES,
};
use serde::{Deserialize, Serialize};
use std::{fs::File, os::unix::fs::FileExt};

pub(super) const RESOURCE: &str =
    "CodeSwitchOS.app/Contents/Resources/resources/release-compatibility.json";
pub(super) const MAX_RESOURCE: u64 = 16 * 1024;
const MAX_COMMANDS: usize = 1024;
const MAX_COMMAND_BYTES: usize = 1024 * 1024;

/// The application embeds this at compile time using its own package version.
/// This function performs no application or storage initialization.
pub const fn compiled_application_capabilities(version: &str) -> [u8; STAMP_BYTES] {
    codeswitch_runner::build_compatibility::application_stamp(
        version,
        codeswitch_runner::build_compatibility::DataFormats {
            schema_max: codeswitch_storage::supported_schema_version() as u32,
            indexed_record_format: codeswitch_storage::ordinary_archive::INDEXED_RECORD_FORMAT,
            journal_default: codeswitch_storage::DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT as u32,
            journal_activated: codeswitch_storage::DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT as u32,
            journal_readers: codeswitch_storage::SUPPORTED_DIRECT_CHAT_JOURNAL_FORMATS,
            request_claim_readers: codeswitch_storage::SUPPORTED_REQUEST_CLAIM_ARCHIVE_FORMATS,
            canonical_chat_evidence_readers:
                codeswitch_storage::SUPPORTED_CANONICAL_CHAT_EVIDENCE_FORMATS,
            conversation_admission_readers:
                codeswitch_storage::SUPPORTED_CONVERSATION_ADMISSION_FORMATS,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BinaryCompatibilityObservation {
    pub build_uuid: String,
    pub version: ReleaseVersion,
    pub schema_min: u32,
    pub schema_max: u32,
    pub indexed_record_format: u32,
    pub default_journal_format: u32,
    pub activated_journal_format: u32,
    pub recognized_journal_formats: Vec<u32>,
    /// Absent in legacy stamps. Schema compatibility never fills this in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognized_request_claim_archive_formats: Option<Vec<u32>>,
    /// Absent before V3. Schema or other evidence readers never imply support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognized_canonical_chat_evidence_formats: Option<Vec<u32>>,
    /// Absent before V4. Reader bits independently cover memory and provider-current admission combinations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognized_conversation_admission_formats: Option<Vec<u32>>,
    pub ordinary_activation_supported: bool,
    pub runner_protocols: Vec<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BundleCompatibilityObservation {
    pub format: u32,
    pub platform: String,
    pub application: BinaryCompatibilityObservation,
    pub helper: BinaryCompatibilityObservation,
}
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Application,
    Helper,
}
impl Kind {
    fn number(self) -> u8 {
        match self {
            Self::Application => 1,
            Self::Helper => 2,
        }
    }
    fn section(self) -> &'static [u8] {
        match self {
            Self::Application => b"__csapp",
            Self::Helper => b"__csrun",
        }
    }
}
fn bad() -> crate::Error {
    refusal("compiled compatibility metadata is missing, invalid or unsupported")
}
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("bounded field"))
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("bounded field"))
}
fn name(bytes: &[u8], expected: &[u8]) -> bool {
    bytes.starts_with(expected) && bytes[expected.len()..].iter().all(|v| *v == 0)
}
fn version(bytes: &[u8]) -> Result<ReleaseVersion> {
    let value = std::str::from_utf8(bytes).map_err(|_| bad())?;
    let parts = value.split('.').collect::<Vec<_>>();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || p.len() > 10
                || (p.len() > 1 && p.starts_with('0'))
                || !p.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return Err(bad());
    }
    Ok(ReleaseVersion {
        major: parts[0].parse().map_err(|_| bad())?,
        minor: parts[1].parse().map_err(|_| bad())?,
        patch: parts[2].parse().map_err(|_| bad())?,
    })
}
fn decode_stamp(
    bytes: &[u8; STAMP_BYTES],
    kind: Kind,
    uuid: String,
) -> Result<BinaryCompatibilityObservation> {
    let count = usize::from(bytes[40]);
    let current = &bytes[..16] == MAGIC && bytes[18] == 4;
    let canonical_evidence = &bytes[..16] == CANONICAL_EVIDENCE_MAGIC && bytes[18] == 3;
    let request_claims = &bytes[..16] == REQUEST_CLAIM_MAGIC && bytes[18] == 2;
    let legacy = &bytes[..16] == LEGACY_MAGIC && bytes[18] == 1;
    if (!current && !canonical_evidence && !request_claims && !legacy)
        || bytes[16] != kind.number()
        || bytes[17] > 1
        || bytes[19] != 0
        || !(1..=32).contains(&count)
        || bytes[41 + count..73].iter().any(|v| *v != 0)
        || bytes[if current {
            113
        } else if canonical_evidence {
            105
        } else if request_claims {
            97
        } else {
            89
        }..]
            .iter()
            .any(|v| *v != 0)
    {
        return Err(bad());
    }
    let min = u32_at(bytes, 20);
    let max = u32_at(bytes, 24);
    let indexed = u32_at(bytes, 28);
    let mask = u64_at(bytes, 32);
    let default = u32_at(bytes, 73);
    let activated = u32_at(bytes, 77);
    let readers = u64_at(bytes, 81);
    let claims = if current || canonical_evidence || request_claims {
        u64_at(bytes, 89)
    } else {
        0
    };
    let canonical = if current || canonical_evidence {
        u64_at(bytes, 97)
    } else {
        0
    };
    let admission = if current { u64_at(bytes, 105) } else { 0 };
    // The current format recognizes only these native protocol versions. Future
    // protocols or an activated ordinary format require a deliberate reader update.
    if mask != codeswitch_runner::build_compatibility::protocol_mask()
        || bytes[17] != 0
        || match kind {
            Kind::Application => {
                min != 1
                    || max < min
                    || indexed == 0
                    || default != 2
                    || activated != 3
                    || readers != 12
                    || ((current || canonical_evidence || request_claims)
                        && (claims & 2 == 0 || claims & !6 != 0))
                    || ((current || canonical_evidence)
                        && (canonical & 2 == 0 || canonical & !6 != 0))
                    || (current && (admission & 2 == 0 || admission & !30 != 0))
            }
            Kind::Helper => {
                min != 0
                    || max != 0
                    || indexed != 0
                    || default != 0
                    || activated != 0
                    || readers != 0
                    || claims != 0
                    || canonical != 0
                    || admission != 0
            }
        }
    {
        return Err(bad());
    }
    Ok(BinaryCompatibilityObservation {
        build_uuid: uuid,
        version: version(&bytes[41..41 + count])?,
        schema_min: min,
        schema_max: max,
        indexed_record_format: indexed,
        default_journal_format: default,
        activated_journal_format: activated,
        recognized_journal_formats: (0..64).filter(|bit| readers & (1u64 << bit) != 0).collect(),
        recognized_request_claim_archive_formats: (current || canonical_evidence || request_claims)
            .then(|| (0..64).filter(|bit| claims & (1u64 << bit) != 0).collect()),
        recognized_canonical_chat_evidence_formats: (current || canonical_evidence).then(|| {
            (0..64)
                .filter(|bit| canonical & (1u64 << bit) != 0)
                .collect()
        }),
        recognized_conversation_admission_formats: current.then(|| {
            (0..64)
                .filter(|bit| admission & (1u64 << bit) != 0)
                .collect()
        }),
        ordinary_activation_supported: false,
        runner_protocols: (0..64).filter(|bit| mask & (1u64 << bit) != 0).collect(),
    })
}

pub(super) fn binary(file: &File, kind: Kind) -> Result<BinaryCompatibilityObservation> {
    let length = file.metadata().map_err(persist)?.len();
    parse(length, kind, |offset, bytes| {
        file.read_exact_at(bytes, offset).map_err(|_| bad())
    })
}
fn parse(
    length: u64,
    kind: Kind,
    mut read: impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<BinaryCompatibilityObservation> {
    if !(32..=super::bundle_policy::MAX_FILE).contains(&length) {
        return Err(bad());
    }
    let mut header = [0; 32];
    read(0, &mut header)?;
    if u32_at(&header, 0) != 0xfeedfacf
        || u32_at(&header, 4) != 0x0100000c
        || u32_at(&header, 12) != 2
    {
        return Err(bad());
    }
    let count = u32_at(&header, 16) as usize;
    let size = u32_at(&header, 20) as usize;
    if count == 0
        || count > MAX_COMMANDS
        || !(8..=MAX_COMMAND_BYTES).contains(&size)
        || 32 + size as u64 > length
    {
        return Err(bad());
    }
    let mut commands = vec![0; size];
    read(32, &mut commands)?;
    let mut at = 0;
    let mut uuid = None;
    let mut section = None;
    for _ in 0..count {
        if at + 8 > size {
            return Err(bad());
        }
        let tag = u32_at(&commands, at);
        let width = u32_at(&commands, at + 4) as usize;
        if width < 8 || !width.is_multiple_of(8) || at + width > size {
            return Err(bad());
        }
        let command = &commands[at..at + width];
        if tag == 0x1b {
            if width != 24 || uuid.is_some() || command[8..].iter().all(|v| *v == 0) {
                return Err(bad());
            }
            uuid = Some(
                command[8..]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            );
        } else if tag == 0x19 {
            if width < 72 {
                return Err(bad());
            }
            let sections = u32_at(command, 64) as usize;
            if sections > MAX_COMMANDS || width != 72 + sections * 80 {
                return Err(bad());
            }
            let start = u64_at(command, 40);
            let bytes = u64_at(command, 48);
            let end = start
                .checked_add(bytes)
                .filter(|end| *end <= length)
                .ok_or_else(bad)?;
            for i in 0..sections {
                let s = &command[72 + i * 80..72 + (i + 1) * 80];
                if name(&s[..16], kind.section()) {
                    let offset = u64::from(u32_at(s, 48));
                    if section.is_some()
                        || !name(&command[8..24], b"__DATA_CONST")
                        || !name(&s[16..32], b"__DATA_CONST")
                        || u64_at(s, 40) != STAMP_BYTES as u64
                        // S_REGULAR, optionally S_ATTR_NO_DEAD_STRIP from
                        // #[used]. No zero-fill, instructions or relocations.
                        || u32_at(s, 64) & !0x1000_0000 != 0
                        || offset < 32 + size as u64
                        || offset < start
                        || offset + STAMP_BYTES as u64 > end
                    {
                        return Err(bad());
                    }
                    section = Some(offset);
                }
            }
        }
        at += width;
    }
    if at != size {
        return Err(bad());
    }
    let mut stamp = [0; STAMP_BYTES];
    read(section.ok_or_else(bad)?, &mut stamp)?;
    decode_stamp(&stamp, kind, uuid.ok_or_else(bad)?)
}
pub(super) fn match_resource(
    bytes: &[u8],
    app: &File,
    helper: &File,
    expected: ReleaseVersion,
) -> Result<BundleCompatibilityObservation> {
    if bytes.len() as u64 > MAX_RESOURCE {
        return Err(bad());
    }
    let value: BundleCompatibilityObservation = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let expected_format = if value
        .application
        .recognized_conversation_admission_formats
        .is_some()
        || value
            .helper
            .recognized_conversation_admission_formats
            .is_some()
    {
        4
    } else if value
        .application
        .recognized_canonical_chat_evidence_formats
        .is_some()
        || value
            .helper
            .recognized_canonical_chat_evidence_formats
            .is_some()
    {
        3
    } else if value
        .application
        .recognized_request_claim_archive_formats
        .is_some()
        || value
            .helper
            .recognized_request_claim_archive_formats
            .is_some()
    {
        2
    } else {
        1
    };
    if value.format != expected_format
        || value.platform != "macos_aarch64"
        || value.application != binary(app, Kind::Application)?
        || value.helper != binary(helper, Kind::Helper)?
        || value.application.version != expected
        || value.helper.version != expected
        || value.application.runner_protocols != value.helper.runner_protocols
    {
        return Err(bad());
    }
    Ok(value)
}

#[cfg(test)]
#[path = "compatibility_tests.rs"]
mod tests;
