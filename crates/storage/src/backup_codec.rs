//! Bounded, authenticated backup metadata. This module grants no filesystem or
//! execution authority; the owner verifies actual files and the complete chain.
use crate::{
    backup::{BackupError, BackupResult},
    BlobRef,
};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) const PAGE_ROWS: usize = 128;
pub(super) const MAX_BLOBS: u64 = 1_000_000;
pub(super) const MAX_DATABASE_BYTES: u64 = 1 << 40;
pub(super) const MAX_CIPHERTEXT_BYTES: u64 = 64 << 40;
const MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 4096;
// Two valid 4096-byte paths can expand to nearly 48 KiB through JSON escaping.
const MAX_SMALL_PLAINTEXT: usize = 64 * 1024;
const MAX_PAGE_PLAINTEXT: usize = 64 * 1024;
const HEADER: &[u8; 8] = b"CSBKM001";
const OVERHEAD: usize = 8 + 12 + 16;
pub(super) const MAX_SMALL_ENCRYPTED: usize = MAX_SMALL_PLAINTEXT + OVERHEAD;
pub(super) const MAX_PAGE_ENCRYPTED: usize = MAX_PAGE_PLAINTEXT + OVERHEAD;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    pub device: u64,
    pub inode: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct FileRecord {
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct BlobRecord {
    #[serde(deserialize_with = "strict_reference")]
    pub reference: BlobRef,
    pub ciphertext: FileRecord,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum AttemptKind {
    Backup,
    Restore,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Attempt {
    pub version: u32,
    #[serde(with = "uuid_serde")]
    pub request_id: Uuid,
    pub kind: AttemptKind,
    pub source_path: String,
    pub source_identity: Identity,
    pub destination_path: String,
    #[serde(with = "optional_uuid_string")]
    pub source_package: Option<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub version: u32,
    #[serde(with = "uuid_serde")]
    pub request_id: Uuid,
    pub source_identity: Identity,
    pub attempt_sha256: String,
    pub database: FileRecord,
    pub schema_version: u64,
    pub blob_count: u64,
    pub ciphertext_bytes: u64,
    pub page_count: u32,
    pub pages_digest: String,
    pub managed_workspace_contents_included: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<FileRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_roots: Vec<ManagedRootRecord>,
    pub key_recovery_included: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum ManagedRootKind {
    Workspaces,
    PeerIntegrations,
    LearningEvaluations,
}
impl ManagedRootKind {
    pub const ALL: [Self; 3] = [
        Self::Workspaces,
        Self::PeerIntegrations,
        Self::LearningEvaluations,
    ];
    pub fn directory_name(self) -> &'static str {
        match self {
            Self::Workspaces => "workspaces",
            Self::PeerIntegrations => "peer-integrations",
            Self::LearningEvaluations => "learning-evaluations",
        }
    }
    pub(super) fn archive_name(self) -> String {
        format!("{}.enc", self.directory_name())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ManagedRootRecord {
    pub kind: ManagedRootKind,
    pub source_prefix: String,
    pub source_aliases: Vec<String>,
    pub archive: Option<FileRecord>,
    pub entry_count: u64,
    pub plaintext_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    pub version: u32,
    #[serde(with = "uuid_serde")]
    pub request_id: Uuid,
    pub index: u32,
    pub previous_digest: String,
    pub records: Vec<BlobRecord>,
}

fn strict_reference<'de, D: serde::Deserializer<'de>>(de: D) -> Result<BlobRef, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reference {
        hash: String,
        size: u64,
    }
    let value = Reference::deserialize(de)?;
    Ok(BlobRef {
        hash: value.hash,
        size: value.size,
    })
}

// Storage does not enable uuid's optional serde feature. These adapters also
// reject alternate UUID spellings instead of silently normalizing package data.
pub(super) mod uuid_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(value: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Uuid, D::Error> {
        let value = String::deserialize(de)?;
        parse(&value).ok_or_else(|| serde::de::Error::custom("invalid canonical UUID"))
    }
    pub(super) fn parse(value: &str) -> Option<Uuid> {
        if value.len() != 36 {
            return None;
        }
        let id = Uuid::parse_str(value).ok()?;
        (id.to_string() == value).then_some(id)
    }
}
mod optional_uuid_string {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        value: &Option<Uuid>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(id) => serializer.serialize_some(&id.to_string()),
            None => serializer.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Uuid>, D::Error> {
        Option::<String>::deserialize(de)?
            .map(|value| {
                uuid_serde::parse(&value)
                    .ok_or_else(|| serde::de::Error::custom("invalid canonical UUID"))
            })
            .transpose()
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Activation,
    Attempt,
    Page,
    Manifest,
}
impl Kind {
    fn domain(self) -> &'static [u8] {
        match self {
            Self::Activation => b"CodeSwitchOS/offline-backup/activation/aes256gcm/v1",
            Self::Attempt => b"CodeSwitchOS/offline-backup/attempt/aes256gcm/v1",
            Self::Page => b"CodeSwitchOS/offline-backup/page/aes256gcm/v1",
            Self::Manifest => b"CodeSwitchOS/offline-backup/manifest/aes256gcm/v1",
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Page => MAX_PAGE_PLAINTEXT,
            _ => MAX_SMALL_PLAINTEXT,
        }
    }
}
fn cipher(key: &[u8; 32], kind: Kind) -> BackupResult<Aes256Gcm> {
    let mut derived = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, key)
        .expand(kind.domain(), derived.as_mut())
        .map_err(|_| BackupError::InvalidPackage)?;
    Aes256Gcm::new_from_slice(derived.as_ref()).map_err(|_| BackupError::InvalidPackage)
}
fn seal(
    key: &[u8; 32],
    kind: Kind,
    plaintext: &[u8],
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    check()?;
    if plaintext.len() > kind.limit() {
        return Err(BackupError::LimitExceeded);
    }
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| BackupError::InvalidPackage)?;
    let encrypted = cipher(key, kind)?
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: kind.domain(),
            },
        )
        .map_err(|_| BackupError::InvalidPackage)?;
    check()?;
    let mut frame = Vec::with_capacity(plaintext.len() + OVERHEAD);
    frame.extend_from_slice(HEADER);
    frame.extend_from_slice(&nonce);
    frame.extend_from_slice(&encrypted);
    Ok(frame)
}
fn encode<T: Serialize>(
    key: &[u8; 32],
    kind: Kind,
    value: &T,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    let plaintext =
        Zeroizing::new(serde_json::to_vec(value).map_err(|_| BackupError::InvalidPackage)?);
    check()?;
    seal(key, kind, &plaintext, check)
}
fn decode<T: DeserializeOwned>(
    key: &[u8; 32],
    kind: Kind,
    bytes: &[u8],
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<T> {
    check()?;
    if bytes.len() > kind.limit() + OVERHEAD {
        return Err(BackupError::LimitExceeded);
    }
    if bytes.len() < OVERHEAD || &bytes[..HEADER.len()] != HEADER {
        return Err(BackupError::InvalidPackage);
    }
    let plaintext = Zeroizing::new(
        cipher(key, kind)?
            .decrypt(
                Nonce::from_slice(&bytes[8..20]),
                Payload {
                    msg: &bytes[20..],
                    aad: kind.domain(),
                },
            )
            .map_err(|_| BackupError::InvalidPackage)?,
    );
    check()?;
    let value = serde_json::from_slice(&plaintext).map_err(|_| BackupError::InvalidPackage)?;
    check()?;
    Ok(value)
}
pub(super) fn empty_digest() -> String {
    hex::encode(Sha256::digest([]))
}
fn hash_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn path_valid(value: &str) -> BackupResult<()> {
    if value.len() > MAX_PATH_BYTES {
        return Err(BackupError::LimitExceeded);
    }
    if !value.starts_with('/') || value.contains('\0') {
        return Err(BackupError::InvalidPackage);
    }
    Ok(())
}
fn attempt_valid(value: &Attempt) -> BackupResult<()> {
    if value.version != 1
        || value.request_id.is_nil()
        || !matches!(
            (&value.kind, value.source_package),
            (AttemptKind::Backup, None) | (AttemptKind::Restore, Some(_))
        )
        || value.source_package.is_some_and(|id| id.is_nil())
    {
        return Err(BackupError::InvalidPackage);
    }
    path_valid(&value.source_path)?;
    path_valid(&value.destination_path)
}
fn page_valid(value: &Page) -> BackupResult<()> {
    if value.records.len() > PAGE_ROWS
        || u64::from(value.index) >= MAX_BLOBS.div_ceil(PAGE_ROWS as u64)
    {
        return Err(BackupError::LimitExceeded);
    }
    if value.version != 1
        || value.request_id.is_nil()
        || value.records.is_empty()
        || !hash_valid(&value.previous_digest)
        || (value.index == 0 && value.previous_digest != empty_digest())
    {
        return Err(BackupError::InvalidPackage);
    }
    let mut prior: Option<&str> = None;
    for row in &value.records {
        if row.reference.size > MAX_BLOB_BYTES {
            return Err(BackupError::LimitExceeded);
        }
        if !hash_valid(&row.reference.hash)
            || !hash_valid(&row.ciphertext.sha256)
            || row.ciphertext.bytes != row.reference.size + 36
            || prior.is_some_and(|hash| hash >= row.reference.hash.as_str())
        {
            return Err(BackupError::InvalidPackage);
        }
        prior = Some(&row.reference.hash);
    }
    Ok(())
}
fn manifest_valid(value: &Manifest) -> BackupResult<()> {
    if value.database.bytes > MAX_DATABASE_BYTES
        || value.blob_count > MAX_BLOBS
        || value.ciphertext_bytes > MAX_CIPHERTEXT_BYTES
    {
        return Err(BackupError::LimitExceeded);
    }
    if !matches!(value.version, 1 | 2 | 3)
        || (value.version == 1 && value.workspaces.is_some())
        || (value.version < 3 && !value.managed_roots.is_empty())
        || (value.version == 3 && value.workspaces.is_some())
        || value.managed_workspace_contents_included
            != (value.workspaces.is_some()
                || value.managed_roots.iter().any(|r| r.archive.is_some()))
        || value
            .workspaces
            .as_ref()
            .is_some_and(|w| w.bytes < 53 || w.bytes > (32 << 30) || !hash_valid(&w.sha256))
        || value.request_id.is_nil()
        || value.database.bytes == 0
        || !hash_valid(&value.database.sha256)
        || !hash_valid(&value.attempt_sha256)
        || !hash_valid(&value.pages_digest)
        || !(1..=crate::SCHEMA_VERSION as u64).contains(&value.schema_version)
        || u64::from(value.page_count) != value.blob_count.div_ceil(PAGE_ROWS as u64)
        || value.key_recovery_included
        || value.execution_available
        || value.ciphertext_bytes < value.blob_count * 36
        || value.ciphertext_bytes > value.blob_count * (MAX_BLOB_BYTES + 36)
        || (value.page_count == 0 && value.pages_digest != empty_digest())
    {
        return Err(BackupError::InvalidPackage);
    }
    if value.version == 3 {
        if value.managed_roots.len() != 3 {
            return Err(BackupError::InvalidPackage);
        }
        let mut kinds = std::collections::BTreeSet::new();
        let mut prefixes = std::collections::BTreeSet::new();
        let (mut count, mut plain, mut archived) = (0u64, 0u64, 0u64);
        for root in &value.managed_roots {
            if !kinds.insert(root.kind) {
                return Err(BackupError::InvalidPackage);
            }
            if root.source_aliases.len() > 64 {
                return Err(BackupError::LimitExceeded);
            }
            for prefix in std::iter::once(&root.source_prefix).chain(&root.source_aliases) {
                path_valid(prefix)?;
                let path = std::path::Path::new(prefix);
                if path.file_name().and_then(|s| s.to_str()) != Some(root.kind.directory_name())
                    || path.components().any(|p| {
                        !matches!(
                            p,
                            std::path::Component::RootDir | std::path::Component::Normal(_)
                        )
                    })
                    || !prefixes.insert(prefix.clone())
                {
                    return Err(BackupError::InvalidPackage);
                }
            }
            if let Some(archive) = &root.archive {
                if archive.bytes < 53 || !hash_valid(&archive.sha256) {
                    return Err(BackupError::InvalidPackage);
                }
                archived = archived
                    .checked_add(archive.bytes)
                    .ok_or(BackupError::LimitExceeded)?;
            } else if root.entry_count != 0 || root.plaintext_bytes != 0 {
                return Err(BackupError::InvalidPackage);
            }
            count = count
                .checked_add(root.entry_count)
                .ok_or(BackupError::LimitExceeded)?;
            plain = plain
                .checked_add(root.plaintext_bytes)
                .ok_or(BackupError::LimitExceeded)?;
        }
        if count > 100_000 || plain > (32 << 30) || archived > (32 << 30) {
            return Err(BackupError::LimitExceeded);
        }
        let paths = prefixes
            .iter()
            .map(std::path::Path::new)
            .collect::<Vec<_>>();
        if paths.iter().enumerate().any(|(i, p)| {
            paths
                .iter()
                .skip(i + 1)
                .any(|q| p.starts_with(q) || q.starts_with(p))
        }) {
            return Err(BackupError::InvalidPackage);
        }
    }
    Ok(())
}

pub(super) fn encode_attempt(
    key: &[u8; 32],
    value: &Attempt,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    check()?;
    attempt_valid(value)?;
    encode(key, Kind::Attempt, value, check)
}
pub(super) fn decode_attempt(
    key: &[u8; 32],
    bytes: &[u8],
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Attempt> {
    let value = decode(key, Kind::Attempt, bytes, check)?;
    attempt_valid(&value)?;
    check()?;
    Ok(value)
}
pub(super) fn encode_manifest(
    key: &[u8; 32],
    value: &Manifest,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    check()?;
    manifest_valid(value)?;
    encode(key, Kind::Manifest, value, check)
}
pub(super) fn decode_manifest(
    key: &[u8; 32],
    bytes: &[u8],
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Manifest> {
    let value = decode(key, Kind::Manifest, bytes, check)?;
    manifest_valid(&value)?;
    check()?;
    Ok(value)
}
pub(super) fn encode_page(
    key: &[u8; 32],
    value: &Page,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    check()?;
    page_valid(value)?;
    encode(key, Kind::Page, value, check)
}
pub(super) fn decode_page(
    key: &[u8; 32],
    bytes: &[u8],
    request: Uuid,
    index: u32,
    previous_digest: &str,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Page> {
    let value: Page = decode(key, Kind::Page, bytes, check)?;
    page_valid(&value)?;
    if value.request_id != request
        || value.index != index
        || value.previous_digest != previous_digest
    {
        return Err(BackupError::InvalidPackage);
    }
    check()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    const KEY: [u8; 32] = [0x4b; 32];
    fn id() -> Uuid {
        Uuid::from_u128(0xaabbccdd_eeff_4123_8123_123456789abc)
    }
    fn identity() -> Identity {
        Identity {
            device: 4,
            inode: 27,
        }
    }
    fn file(bytes: u64) -> FileRecord {
        FileRecord {
            bytes,
            sha256: "a".repeat(64),
        }
    }
    fn attempt() -> Attempt {
        Attempt {
            version: 1,
            request_id: id(),
            kind: AttemptKind::Backup,
            source_path: "/private/source".into(),
            source_identity: identity(),
            destination_path: "/private/backup".into(),
            source_package: None,
        }
    }
    fn page() -> Page {
        Page {
            version: 1,
            request_id: id(),
            index: 0,
            previous_digest: empty_digest(),
            records: vec![BlobRecord {
                reference: BlobRef {
                    hash: "b".repeat(64),
                    size: 7,
                },
                ciphertext: file(43),
            }],
        }
    }
    fn manifest() -> Manifest {
        Manifest {
            version: 1,
            request_id: id(),
            source_identity: identity(),
            attempt_sha256: "c".repeat(64),
            database: file(8192),
            schema_version: crate::SCHEMA_VERSION as u64,
            blob_count: 1,
            ciphertext_bytes: 43,
            page_count: 1,
            pages_digest: "d".repeat(64),
            managed_workspace_contents_included: false,
            workspaces: None,
            managed_roots: vec![],
            key_recovery_included: false,
            execution_available: false,
        }
    }
    fn raw(kind: Kind, value: &Value) -> Vec<u8> {
        seal(&KEY, kind, &serde_json::to_vec(value).unwrap(), &mut || {
            Ok(())
        })
        .unwrap()
    }
    fn decode_test_page(bytes: &[u8]) -> BackupResult<Page> {
        decode_page(&KEY, bytes, id(), 0, &empty_digest(), &mut || Ok(()))
    }

    #[test]
    fn metadata_roundtrip_preserves_exact_typed_values_and_encrypts_paths() {
        let a = attempt();
        let encoded = encode_attempt(&KEY, &a, &mut || Ok(())).unwrap();
        assert_eq!(decode_attempt(&KEY, &encoded, &mut || Ok(())).unwrap(), a);
        assert!(!encoded
            .windows(a.source_path.len())
            .any(|v| v == a.source_path.as_bytes()));
        let p = page();
        assert_eq!(
            decode_test_page(&encode_page(&KEY, &p, &mut || Ok(())).unwrap()).unwrap(),
            p
        );
        let m = manifest();
        assert_eq!(
            decode_manifest(
                &KEY,
                &encode_manifest(&KEY, &m, &mut || Ok(())).unwrap(),
                &mut || Ok(())
            )
            .unwrap(),
            m
        );
    }
    #[test]
    fn metadata_domains_and_wrong_keys_cannot_be_substituted() {
        let bytes = encode_attempt(&KEY, &attempt(), &mut || Ok(())).unwrap();
        assert!(matches!(
            decode_manifest(&KEY, &bytes, &mut || Ok(())),
            Err(BackupError::InvalidPackage)
        ));
        assert!(matches!(
            decode_test_page(&bytes),
            Err(BackupError::InvalidPackage)
        ));
        assert!(matches!(
            decode_attempt(&[0; 32], &bytes, &mut || Ok(())),
            Err(BackupError::InvalidPackage)
        ));
        let page = encode_page(&KEY, &page(), &mut || Ok(())).unwrap();
        assert!(decode_attempt(&KEY, &page, &mut || Ok(())).is_err());
    }
    #[test]
    fn every_frame_region_and_trailing_bytes_are_authenticated() {
        let bytes = encode_manifest(&KEY, &manifest(), &mut || Ok(())).unwrap();
        for index in [0, 8, 19, 20, bytes.len() - 1] {
            let mut changed = bytes.clone();
            changed[index] ^= 1;
            assert!(decode_manifest(&KEY, &changed, &mut || Ok(())).is_err());
        }
        for end in [0, 8, 20, 35, bytes.len() - 1] {
            assert!(decode_manifest(&KEY, &bytes[..end], &mut || Ok(())).is_err());
        }
        let mut extra = bytes;
        extra.push(0);
        assert!(decode_manifest(&KEY, &extra, &mut || Ok(())).is_err());
    }
    #[test]
    fn pages_bind_original_request_index_and_previous_ciphertext_digest() {
        let first = encode_page(&KEY, &page(), &mut || Ok(())).unwrap();
        let first_hash = hex::encode(Sha256::digest(&first));
        let mut second = page();
        second.index = 1;
        second.previous_digest = first_hash.clone();
        let second = encode_page(&KEY, &second, &mut || Ok(())).unwrap();
        assert!(decode_page(&KEY, &second, id(), 1, &first_hash, &mut || Ok(())).is_ok());
        assert!(decode_page(
            &KEY,
            &second,
            Uuid::from_u128(7),
            1,
            &first_hash,
            &mut || Ok(())
        )
        .is_err());
        assert!(decode_page(&KEY, &second, id(), 0, &first_hash, &mut || Ok(())).is_err());
        assert!(decode_page(&KEY, &second, id(), 1, &empty_digest(), &mut || Ok(())).is_err());
        let mut invalid = page();
        invalid.previous_digest = first_hash;
        assert!(encode_page(&KEY, &invalid, &mut || Ok(())).is_err());
    }
    #[test]
    fn strict_nested_reference_and_identity_reject_unknown_and_duplicate_fields() {
        let mut p = serde_json::to_value(page()).unwrap();
        p["records"][0]["reference"]["extra"] = json!(true);
        assert!(decode_test_page(&raw(Kind::Page, &p)).is_err());
        let mut a = serde_json::to_value(attempt()).unwrap();
        a["source_identity"]["extra"] = json!(0);
        assert!(decode_attempt(&KEY, &raw(Kind::Attempt, &a), &mut || Ok(())).is_err());
        let bytes = serde_json::to_string(&page()).unwrap();
        let duplicate = bytes.replacen("\"size\":7", "\"size\":7,\"si\\u007ae\":7", 1);
        assert_ne!(duplicate, bytes);
        assert!(decode_test_page(
            &seal(&KEY, Kind::Page, duplicate.as_bytes(), &mut || Ok(())).unwrap()
        )
        .is_err());
    }
    #[test]
    fn strict_root_rejects_duplicates_unknown_missing_and_trailing_json() {
        let encoded = serde_json::to_string(&manifest()).unwrap();
        for text in [
            encoded.replacen("\"version\":1", "\"version\":1,\"version\":1", 1),
            format!("{encoded}{{}}"),
            encoded.replacen("\"version\":1,", "", 1),
        ] {
            assert!(decode_manifest(
                &KEY,
                &seal(&KEY, Kind::Manifest, text.as_bytes(), &mut || Ok(())).unwrap(),
                &mut || Ok(())
            )
            .is_err());
        }
        let mut value = serde_json::to_value(manifest()).unwrap();
        value["extra"] = json!(false);
        assert!(decode_manifest(&KEY, &raw(Kind::Manifest, &value), &mut || Ok(())).is_err());
        let mut omitted = serde_json::to_value(attempt()).unwrap();
        assert_eq!(omitted["source_package"], Value::Null);
        assert!(omitted
            .as_object_mut()
            .unwrap()
            .remove("source_package")
            .is_some());
        assert!(decode_attempt(&KEY, &raw(Kind::Attempt, &omitted), &mut || Ok(())).is_err());
        // Explicit null is the required representation for an original backup.
        omitted["source_package"] = Value::Null;
        assert_eq!(
            decode_attempt(&KEY, &raw(Kind::Attempt, &omitted), &mut || Ok(())).unwrap(),
            attempt()
        );
    }
    #[test]
    fn uuid_adapters_require_canonical_non_nil_original_identity() {
        let original = serde_json::to_value(attempt()).unwrap();
        for uuid in [
            id().to_string().to_uppercase(),
            id().simple().to_string(),
            Uuid::nil().to_string(),
            "not-a-uuid".into(),
        ] {
            let mut value = original.clone();
            value["request_id"] = json!(uuid);
            assert!(decode_attempt(&KEY, &raw(Kind::Attempt, &value), &mut || Ok(())).is_err());
        }
        let mut restore = attempt();
        restore.kind = AttemptKind::Restore;
        restore.source_package = Some(id());
        assert_eq!(
            decode_attempt(
                &KEY,
                &encode_attempt(&KEY, &restore, &mut || Ok(())).unwrap(),
                &mut || Ok(())
            )
            .unwrap(),
            restore
        );
        restore.source_package = Some(Uuid::nil());
        assert!(encode_attempt(&KEY, &restore, &mut || Ok(())).is_err());
    }
    #[test]
    fn attempt_paths_kinds_and_versions_are_bounded() {
        for path in [
            "relative".to_owned(),
            String::new(),
            "/bad\0path".into(),
            format!("/{}", "a".repeat(MAX_PATH_BYTES)),
        ] {
            let mut value = attempt();
            value.source_path = path;
            assert!(encode_attempt(&KEY, &value, &mut || Ok(())).is_err());
        }
        let mut value = attempt();
        value.kind = AttemptKind::Restore;
        assert!(encode_attempt(&KEY, &value, &mut || Ok(())).is_err());
        value.kind = AttemptKind::Backup;
        value.source_package = Some(id());
        assert!(encode_attempt(&KEY, &value, &mut || Ok(())).is_err());
        value.source_package = None;
        value.version = 2;
        assert!(encode_attempt(&KEY, &value, &mut || Ok(())).is_err());
    }
    #[test]
    fn control_heavy_utf8_paths_roundtrip_with_bounded_json_expansion() {
        let path = |control: char| {
            let mut value = String::from("/");
            for _ in 0..63 {
                value.push_str(&control.to_string().repeat(63));
                value.push('/');
            }
            value.push('é');
            value.push_str(&control.to_string().repeat(61));
            assert_eq!(value.len(), MAX_PATH_BYTES);
            value
        };
        let mut value = attempt();
        value.source_path = path('\u{1}');
        value.destination_path = path('\u{2}');
        let plaintext = serde_json::to_vec(&value).unwrap();
        assert!(plaintext.len() > 16 * 1024);
        assert!(plaintext.len() <= MAX_SMALL_PLAINTEXT);
        let encrypted = encode_attempt(&KEY, &value, &mut || Ok(())).unwrap();
        assert_eq!(encrypted.len(), plaintext.len() + OVERHEAD);
        assert!(encrypted.len() <= MAX_SMALL_ENCRYPTED);
        assert_eq!(
            decode_attempt(&KEY, &encrypted, &mut || Ok(())).unwrap(),
            value
        );
        value.destination_path.push('x');
        assert!(matches!(
            encode_attempt(&KEY, &value, &mut || Ok(())),
            Err(BackupError::LimitExceeded)
        ));
        assert!(matches!(
            seal(
                &KEY,
                Kind::Attempt,
                &vec![b' '; MAX_SMALL_PLAINTEXT + 1],
                &mut || Ok(())
            ),
            Err(BackupError::LimitExceeded)
        ));
        assert!(matches!(
            decode_attempt(&KEY, &vec![0; MAX_SMALL_ENCRYPTED + 1], &mut || Ok(())),
            Err(BackupError::LimitExceeded)
        ));
    }
    #[test]
    fn page_requires_nonempty_strictly_sorted_unique_bounded_rows() {
        let mut p = page();
        p.records.clear();
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_err());
        p = page();
        p.records.push(p.records[0].clone());
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_err());
        p.records[1].reference.hash = "a".repeat(64);
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_err());
        p = page();
        p.records = (0..PAGE_ROWS)
            .map(|n| {
                let mut row = p.records[0].clone();
                row.reference.hash = format!("{n:064x}");
                row
            })
            .collect();
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_ok());
        let mut extra = p.records[0].clone();
        extra.reference.hash = "f".repeat(64);
        p.records.push(extra);
        assert!(matches!(
            encode_page(&KEY, &p, &mut || Ok(())),
            Err(BackupError::LimitExceeded)
        ));
    }
    #[test]
    fn blob_rows_require_exact_cipher_envelope_and_lowercase_digests() {
        let original = serde_json::to_value(page()).unwrap();
        for (key, value) in [
            ("size", json!(MAX_BLOB_BYTES + 1)),
            ("hash", json!("B".repeat(64))),
            ("hash", json!("z".repeat(64))),
        ] {
            let mut p = original.clone();
            p["records"][0]["reference"][key] = value;
            assert!(decode_test_page(&raw(Kind::Page, &p)).is_err());
        }
        let mut p = page();
        p.records[0].ciphertext.bytes += 1;
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_err());
        p = page();
        p.records[0].ciphertext.sha256 = "A".repeat(64);
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_err());
        p = page();
        p.records[0].reference.size = MAX_BLOB_BYTES;
        p.records[0].ciphertext.bytes = MAX_BLOB_BYTES + 36;
        assert!(encode_page(&KEY, &p, &mut || Ok(())).is_ok());
    }
    #[test]
    fn manifest_rejects_inconsistent_counts_scope_claims_and_database_bounds() {
        let original = serde_json::to_value(manifest()).unwrap();
        for (key, value) in [
            ("blob_count", json!(MAX_BLOBS + 1)),
            ("page_count", json!(2)),
            ("ciphertext_bytes", json!(35)),
            ("ciphertext_bytes", json!(MAX_BLOB_BYTES + 37)),
            ("schema_version", json!(0)),
            ("schema_version", json!(crate::SCHEMA_VERSION + 1)),
            ("execution_available", json!(true)),
            ("key_recovery_included", json!(true)),
            ("managed_workspace_contents_included", json!(true)),
        ] {
            let mut m = original.clone();
            m[key] = value;
            assert!(decode_manifest(&KEY, &raw(Kind::Manifest, &m), &mut || Ok(())).is_err());
        }
        for bytes in [0, MAX_DATABASE_BYTES + 1] {
            let mut m = manifest();
            m.database.bytes = bytes;
            assert!(encode_manifest(&KEY, &m, &mut || Ok(())).is_err());
        }
    }
    #[test]
    fn empty_and_maximum_manifest_counts_have_exact_page_arithmetic() {
        let mut m = manifest();
        m.blob_count = 0;
        m.ciphertext_bytes = 0;
        m.page_count = 0;
        m.pages_digest = empty_digest();
        assert!(encode_manifest(&KEY, &m, &mut || Ok(())).is_ok());
        m.ciphertext_bytes = 36;
        assert!(encode_manifest(&KEY, &m, &mut || Ok(())).is_err());
        m = manifest();
        m.blob_count = MAX_BLOBS;
        m.page_count = MAX_BLOBS.div_ceil(PAGE_ROWS as u64) as u32;
        m.ciphertext_bytes = MAX_BLOBS * (MAX_BLOB_BYTES + 36);
        m.database.bytes = MAX_DATABASE_BYTES;
        assert!(m.ciphertext_bytes <= MAX_CIPHERTEXT_BYTES);
        assert!(encode_manifest(&KEY, &m, &mut || Ok(())).is_ok());
        m.page_count -= 1;
        assert!(encode_manifest(&KEY, &m, &mut || Ok(())).is_err());
    }
    #[test]
    fn input_caps_apply_before_decryption_and_json_keeps_recursion_limit() {
        assert!(matches!(
            decode_attempt(&KEY, &vec![0; MAX_SMALL_ENCRYPTED + 1], &mut || Ok(())),
            Err(BackupError::LimitExceeded)
        ));
        assert!(matches!(
            decode_test_page(&vec![0; MAX_PAGE_ENCRYPTED + 1]),
            Err(BackupError::LimitExceeded)
        ));
        let nested = format!("{}0{}", "[".repeat(140), "]".repeat(140));
        let encrypted = seal(&KEY, Kind::Page, nested.as_bytes(), &mut || Ok(())).unwrap();
        // Exercise the real bounded parser's recursion limit, independently of
        // the Page struct rejecting an array immediately on its shape alone.
        assert!(decode::<Value>(&KEY, Kind::Page, &encrypted, &mut || Ok(())).is_err());
    }
    #[test]
    fn original_interruption_is_propagated_at_each_success_path_checkpoint() {
        let mut checkpoints = 0;
        let bytes = encode_manifest(&KEY, &manifest(), &mut || {
            checkpoints += 1;
            Ok(())
        })
        .unwrap();
        for target in 1..=checkpoints {
            let mut calls = 0;
            let result = encode_manifest(&KEY, &manifest(), &mut || {
                calls += 1;
                if calls == target {
                    Err(BackupError::Interrupted)
                } else {
                    Ok(())
                }
            });
            assert!(matches!(result, Err(BackupError::Interrupted)));
        }
        checkpoints = 0;
        decode_manifest(&KEY, &bytes, &mut || {
            checkpoints += 1;
            Ok(())
        })
        .unwrap();
        for target in 1..=checkpoints {
            let mut calls = 0;
            let result = decode_manifest(&KEY, &bytes, &mut || {
                calls += 1;
                if calls == target {
                    Err(BackupError::Interrupted)
                } else {
                    Ok(())
                }
            });
            assert!(matches!(result, Err(BackupError::Interrupted)));
        }
    }
    #[test]
    fn independent_encodings_use_fresh_nonces_without_changing_identity() {
        let a = encode_attempt(&KEY, &attempt(), &mut || Ok(())).unwrap();
        let b = encode_attempt(&KEY, &attempt(), &mut || Ok(())).unwrap();
        assert_ne!(&a[8..20], &b[8..20]);
        assert_eq!(
            decode_attempt(&KEY, &a, &mut || Ok(())).unwrap(),
            decode_attempt(&KEY, &b, &mut || Ok(())).unwrap()
        );
    }
}

pub(super) fn encode_activation<T: Serialize>(
    key: &[u8; 32],
    value: &T,
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<Vec<u8>> {
    encode(key, Kind::Activation, value, check)
}
pub(super) fn decode_activation<T: DeserializeOwned>(
    key: &[u8; 32],
    value: &[u8],
    check: &mut dyn FnMut() -> BackupResult<()>,
) -> BackupResult<T> {
    decode(key, Kind::Activation, value, check)
}
