//! Passive compile-time capabilities. Reading the Mach-O section executes no
//! app/helper code and grants no process, signing or installation authority.
use crate::protocol::*;
pub const STAMP_BYTES: usize = 128;
pub const LEGACY_MAGIC: &[u8; 16] = b"CSWBUILD-CAPS-V1";
pub const REQUEST_CLAIM_MAGIC: &[u8; 16] = b"CSWBUILD-CAPS-V2";
pub const CANONICAL_EVIDENCE_MAGIC: &[u8; 16] = b"CSWBUILD-CAPS-V3";
pub const MAGIC: &[u8; 16] = b"CSWBUILD-CAPS-V4";
pub const fn protocol_mask() -> u64 {
    (1u64 << PROTOCOL_VERSION)
        | (1u64 << RUNTIME_PROBE_PROTOCOL_VERSION)
        | (1u64 << QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION)
        | (1u64 << RELEASE_DOWNLOAD_PROTOCOL_VERSION)
        | (1u64 << RELEASE_PREPARATION_PROTOCOL_VERSION)
        | (1u64 << RELEASE_PRESERVATION_PROTOCOL_VERSION)
        | (1u64 << RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION)
        | (1u64 << LEARNING_REVIEW_PROTOCOL_VERSION)
        | (1u64 << EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION)
}
pub struct DataFormats {
    pub schema_max: u32,
    pub indexed_record_format: u32,
    pub journal_default: u32,
    pub journal_activated: u32,
    pub journal_readers: u64,
    pub request_claim_readers: u64,
    pub canonical_chat_evidence_readers: u64,
    pub conversation_admission_readers: u64,
}
const fn stamp(kind: u8, version: &str, data: Option<DataFormats>) -> [u8; STAMP_BYTES] {
    assert!(!version.is_empty() && version.len() <= 32);
    let mut out = [0; STAMP_BYTES];
    let mut n = 0;
    while n < MAGIC.len() {
        out[n] = MAGIC[n];
        n += 1;
    }
    out[16] = kind;
    out[18] = 4;
    if let Some(data) = data {
        let fields = [
            (20, 1),
            (24, data.schema_max),
            (28, data.indexed_record_format),
            (73, data.journal_default),
            (77, data.journal_activated),
        ];
        let mut f = 0;
        while f < fields.len() {
            let bytes = fields[f].1.to_le_bytes();
            let mut b = 0;
            while b < 4 {
                out[fields[f].0 + b] = bytes[b];
                b += 1;
            }
            f += 1;
        }
        let readers = data.journal_readers.to_le_bytes();
        n = 0;
        while n < 8 {
            out[81 + n] = readers[n];
            n += 1;
        }
        let claims = data.request_claim_readers.to_le_bytes();
        n = 0;
        while n < 8 {
            out[89 + n] = claims[n];
            n += 1;
        }
        let canonical = data.canonical_chat_evidence_readers.to_le_bytes();
        n = 0;
        while n < 8 {
            out[97 + n] = canonical[n];
            n += 1;
        }
        let admission = data.conversation_admission_readers.to_le_bytes();
        n = 0;
        while n < 8 {
            out[105 + n] = admission[n];
            n += 1;
        }
    }
    let mask = protocol_mask().to_le_bytes();
    n = 0;
    while n < 8 {
        out[32 + n] = mask[n];
        n += 1;
    }
    out[40] = version.len() as u8;
    n = 0;
    while n < version.len() {
        out[41 + n] = version.as_bytes()[n];
        n += 1;
    }
    out
}
pub const fn application_stamp(version: &str, data: DataFormats) -> [u8; STAMP_BYTES] {
    assert!(
        data.schema_max > 0
            && data.indexed_record_format > 0
            && data.journal_default > 0
            && data.journal_activated > 0
            && data.request_claim_readers & 1 == 0
            && data.request_claim_readers & (1 << 1) != 0
            && data.canonical_chat_evidence_readers & !6 == 0
            && data.canonical_chat_evidence_readers & (1 << 1) != 0
            && data.conversation_admission_readers & !30 == 0
            && data.conversation_admission_readers & (1 << 1) != 0
    );
    // The ordinary-history consumer cutover is not yet qualified. Presence of
    // a dormant record parser is not support for activated indexed operation.
    stamp(1, version, Some(data))
}
#[used]
#[cfg_attr(target_os = "macos", link_section = "__DATA_CONST,__csrun")]
pub static RUNNER_CAPABILITIES: [u8; STAMP_BYTES] = stamp(2, env!("CARGO_PKG_VERSION"), None);
pub fn retain() {
    std::hint::black_box(&RUNNER_CAPABILITIES);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passive_stamp_binds_actual_protocols_and_never_claims_ordinary_activation() {
        assert_eq!(&RUNNER_CAPABILITIES[..16], MAGIC);
        assert_eq!(RUNNER_CAPABILITIES[16], 2);
        assert_eq!(RUNNER_CAPABILITIES[17], 0);
        assert_eq!(
            u64::from_le_bytes(RUNNER_CAPABILITIES[32..40].try_into().unwrap()),
            protocol_mask()
        );
        let app = application_stamp(
            "1.2.3",
            DataFormats {
                schema_max: 7,
                indexed_record_format: 2,
                journal_default: 2,
                journal_activated: 3,
                journal_readers: 12,
                request_claim_readers: 1 << 1,
                canonical_chat_evidence_readers: (1 << 1) | (1 << 2),
                conversation_admission_readers: (1 << 1) | (1 << 2),
            },
        );
        assert_eq!(app[16], 1);
        assert_eq!(app[17], 0);
        assert_eq!(u32::from_le_bytes(app[24..28].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(app[28..32].try_into().unwrap()), 2);
        assert_eq!(u64::from_le_bytes(app[81..89].try_into().unwrap()), 12);
        assert_eq!(u64::from_le_bytes(app[89..97].try_into().unwrap()), 2);
        assert_eq!(u64::from_le_bytes(app[97..105].try_into().unwrap()), 6);
        assert_eq!(u64::from_le_bytes(app[105..113].try_into().unwrap()), 6);
        assert!(app[113..].iter().all(|b| *b == 0));
        assert!(RUNNER_CAPABILITIES[105..113].iter().all(|b| *b == 0));
        assert!(RUNNER_CAPABILITIES[97..105].iter().all(|b| *b == 0));
    }
}
