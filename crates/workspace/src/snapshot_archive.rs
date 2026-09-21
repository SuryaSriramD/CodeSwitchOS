//! Versioned streaming encoding. Encryption and whole-entry credential screening belong to the
//! trusted archive service; this codec neither grants execution authority nor rewrites source bytes.
use super::{validate_limits, Entry, Snapshot, SnapshotLimits};
use crate::{safe_fs, Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const SNAPSHOT_ARCHIVE_VERSION: u32 = 1;
pub const SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"CSSNAP01";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    version: u32,
    id: String,
    source_root: PathBuf,
    source_identity: (u64, u64),
    source_head: Option<String>,
    selected_paths: Vec<String>,
    observed: BTreeMap<String, Option<String>>,
    entries: Vec<FileMetadata>,
    limits: SnapshotLimits,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMetadata {
    path: String,
    executable: bool,
    bytes: u64,
}

struct BoundedMetadata<'a>(Vec<u8>, Option<&'a crate::VolumeCancellation>);
impl Write for BoundedMetadata<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.1.is_some_and(crate::VolumeCancellation::is_cancelled) {
            return Err(std::io::Error::other("worker output capture cancelled"));
        }
        if self.0.len().saturating_add(bytes.len()) > SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES {
            return Err(std::io::Error::other(
                "snapshot archive metadata exceeds limit",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Snapshot {
    /// Exact immutable file bytes and executable modes. These values are data,
    /// not proof of a current source or permission to write a destination.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8], bool)> {
        self.entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.data.as_slice(), entry.executable))
    }
    /// Immutable raw entries for whole-file screening before any archive bytes are published.
    pub fn file_contents(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.data.as_slice()))
    }
    pub fn source_root(&self) -> &Path {
        &self.source_root
    }
    pub fn limits(&self) -> SnapshotLimits {
        self.limits
    }
    pub fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|entry| entry.data.len() as u64)
            .sum()
    }

    /// Exact historical JSON digest, streamed to avoid allocating numeric arrays for file bytes.
    pub fn capture_digest(&self) -> Result<String> {
        self.capture_digest_cancellable(None)
    }
    /// Exact digest with cooperative cancellation; immutable data only.
    pub fn capture_digest_with_cancellation(
        &self,
        cancellation: &crate::VolumeCancellation,
    ) -> Result<String> {
        self.capture_digest_cancellable(Some(cancellation))
    }
    pub(super) fn capture_digest_cancellable(
        &self,
        cancellation: Option<&crate::VolumeCancellation>,
    ) -> Result<String> {
        struct HashWriter<'a>(Sha256, Option<&'a crate::VolumeCancellation>);
        impl Write for HashWriter<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.1.is_some_and(crate::VolumeCancellation::is_cancelled) {
                    return Err(std::io::Error::other("worker output capture cancelled"));
                }
                self.0.update(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        super::check_cancellation(cancellation)?;
        let mut writer = HashWriter(Sha256::new(), cancellation);
        let result = serde_json::to_writer(&mut writer, self);
        super::check_cancellation(cancellation)?;
        result?;
        Ok(hex::encode(writer.0.finalize()))
    }

    /// Encode bounded JSON metadata followed by exact raw file bytes, without a temporary plaintext
    /// file or numeric-array inflation. Caller must screen each whole raw entry before invoking this.
    pub fn write_archive(&self, writer: &mut impl Write) -> Result<()> {
        self.write_archive_cancellable(writer, None)
    }
    /// Stream immutable archive data with cooperative cancellation. A partial
    /// writer is not a published archive; the caller must retain its manifest.
    pub fn write_archive_with_cancellation(
        &self,
        writer: &mut impl Write,
        cancellation: &crate::VolumeCancellation,
    ) -> Result<()> {
        self.write_archive_cancellable(writer, Some(cancellation))
    }
    pub(super) fn write_archive_cancellable(
        &self,
        writer: &mut impl Write,
        cancellation: Option<&crate::VolumeCancellation>,
    ) -> Result<()> {
        self.validate_with_cancellation(cancellation)?;
        let metadata = Metadata {
            version: self.version,
            id: self.id.clone(),
            source_root: self.source_root.clone(),
            source_identity: self.source_identity,
            source_head: self.source_head.clone(),
            selected_paths: self.selected_paths.clone(),
            observed: self.observed.clone(),
            entries: self
                .entries
                .iter()
                .map(|entry| FileMetadata {
                    path: entry.path.clone(),
                    executable: entry.executable,
                    bytes: entry.data.len() as u64,
                })
                .collect(),
            limits: self.limits,
        };
        validate_metadata(&metadata, self.limits)?;
        let mut encoded = BoundedMetadata(Vec::new(), cancellation);
        let encoding = serde_json::to_writer(&mut encoded, &metadata);
        super::check_cancellation(cancellation)?;
        encoding?;
        writer.write_all(MAGIC)?;
        writer.write_all(&(encoded.0.len() as u64).to_le_bytes())?;
        writer.write_all(&encoded.0)?;
        for entry in &self.entries {
            for chunk in entry.data.chunks(64 * 1024) {
                super::check_cancellation(cancellation)?;
                writer.write_all(chunk)?;
            }
        }
        super::check_cancellation(cancellation)?;
        Ok(())
    }

    /// Decode one complete archive under caller limits. No source repository is accessed.
    pub fn read_archive(reader: &mut impl Read, limits: SnapshotLimits) -> Result<Self> {
        Self::read_archive_cancellable(reader, limits, None)
    }
    /// Authenticate/decode immutable archive data with cooperative cancellation.
    pub fn read_archive_with_cancellation(
        reader: &mut impl Read,
        limits: SnapshotLimits,
        cancellation: &crate::VolumeCancellation,
    ) -> Result<Self> {
        Self::read_archive_cancellable(reader, limits, Some(cancellation))
    }
    fn read_archive_cancellable(
        reader: &mut impl Read,
        limits: SnapshotLimits,
        cancellation: Option<&crate::VolumeCancellation>,
    ) -> Result<Self> {
        super::check_cancellation(cancellation)?;
        validate_limits(limits)?;
        let mut magic = [0; 8];
        reader.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(Error::Integrity);
        }
        let mut length = [0; 8];
        reader.read_exact(&mut length)?;
        let length = u64::from_le_bytes(length);
        if length == 0 || length > SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 {
            return Err(Error::SizeLimit);
        }
        let mut encoded = vec![0; length as usize];
        read_exact_cancellable(reader, &mut encoded, cancellation)?;
        let metadata: Metadata = serde_json::from_slice(&encoded)?;
        validate_metadata(&metadata, limits)?;
        let mut entries = Vec::with_capacity(metadata.entries.len());
        for entry in metadata.entries {
            super::check_cancellation(cancellation)?;
            let size = usize::try_from(entry.bytes).map_err(|_| Error::SizeLimit)?;
            let mut data = Vec::new();
            data.try_reserve_exact(size).map_err(|_| Error::SizeLimit)?;
            data.resize(size, 0);
            read_exact_cancellable(reader, &mut data, cancellation)?;
            entries.push(Entry {
                path: entry.path,
                executable: entry.executable,
                data,
            });
        }
        let mut trailing = [0];
        if reader.read(&mut trailing)? != 0 {
            return Err(Error::Integrity);
        }
        let snapshot = Self {
            version: metadata.version,
            id: metadata.id,
            source_root: metadata.source_root,
            source_identity: metadata.source_identity,
            source_head: metadata.source_head,
            selected_paths: metadata.selected_paths,
            observed: metadata.observed,
            entries,
            limits: metadata.limits,
        };
        snapshot.validate_with_cancellation(cancellation)?;
        super::check_cancellation(cancellation)?;
        Ok(snapshot)
    }
}

fn read_exact_cancellable(
    reader: &mut impl Read,
    bytes: &mut [u8],
    cancellation: Option<&crate::VolumeCancellation>,
) -> Result<()> {
    if cancellation.is_none() {
        reader.read_exact(bytes)?;
    } else {
        for chunk in bytes.chunks_mut(64 * 1024) {
            super::check_cancellation(cancellation)?;
            reader.read_exact(chunk)?;
        }
        super::check_cancellation(cancellation)?;
    }
    Ok(())
}

fn validate_metadata(metadata: &Metadata, limits: SnapshotLimits) -> Result<()> {
    validate_limits(metadata.limits)?;
    if metadata.limits.max_file_bytes > limits.max_file_bytes
        || metadata.limits.max_total_bytes > limits.max_total_bytes
        || metadata.limits.max_files > limits.max_files
        || metadata.entries.len() > limits.max_files
        || metadata.selected_paths.len() > metadata.limits.max_files
        || metadata.observed.len() > metadata.limits.max_files.saturating_mul(2)
    {
        return Err(Error::SizeLimit);
    }
    if metadata.version != 1
        || !hash(&metadata.id, 64)
        || !metadata.source_root.is_absolute()
        || metadata.source_root.to_string_lossy().len() > 4096
        || metadata
            .source_head
            .as_ref()
            .is_some_and(|id| !hash(id, 40))
        || metadata.observed.values().flatten().any(|id| !hash(id, 64))
    {
        return Err(Error::Integrity);
    }
    let mut total = 0u64;
    let mut previous: Option<&str> = None;
    for entry in &metadata.entries {
        safe_fs::relative(Path::new(&entry.path))?;
        if previous.is_some_and(|path| path >= entry.path.as_str()) {
            return Err(Error::Integrity);
        }
        previous = Some(&entry.path);
        total = total.checked_add(entry.bytes).ok_or(Error::SizeLimit)?;
        if entry.bytes > metadata.limits.max_file_bytes {
            return Err(Error::SizeLimit);
        }
    }
    if total > metadata.limits.max_total_bytes || metadata.entries.len() > metadata.limits.max_files
    {
        return Err(Error::SizeLimit);
    }
    for path in metadata
        .selected_paths
        .iter()
        .chain(metadata.observed.keys())
    {
        safe_fs::relative(Path::new(path))?;
    }
    if metadata
        .selected_paths
        .windows(2)
        .any(|paths| paths[0] >= paths[1])
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn hash(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn encoded() -> (Snapshot, Vec<u8>) {
        let directory = tempfile::tempdir().unwrap();
        git2::Repository::init(directory.path()).unwrap();
        let file = directory.path().join("asset");
        std::fs::write(&file, [0xff, 0, 0x23, 0x81]).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let snapshot = crate::capture(
            directory.path(),
            &["asset".into()],
            SnapshotLimits::default(),
        )
        .unwrap();
        let mut bytes = Vec::new();
        snapshot.write_archive(&mut bytes).unwrap();
        (snapshot, bytes)
    }
    fn rewrite(bytes: &[u8], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&bytes[16..16 + length]).unwrap();
        change(&mut metadata);
        let metadata = serde_json::to_vec(&metadata).unwrap();
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&(metadata.len() as u64).to_le_bytes());
        out.extend_from_slice(&metadata);
        out.extend_from_slice(&bytes[16 + length..]);
        out
    }
    fn decode(bytes: &[u8]) -> Result<Snapshot> {
        Snapshot::read_archive(&mut std::io::Cursor::new(bytes), SnapshotLimits::default())
    }

    #[test]
    fn archive_roundtrip_preserves_binary_permissions_and_historical_serialization() {
        let (snapshot, archive) = encoded();
        let reopened = decode(&archive).unwrap();
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap(),
            serde_json::to_value(&reopened).unwrap()
        );
        assert_eq!(
            reopened.capture_digest().unwrap(),
            hex::encode(Sha256::digest(serde_json::to_vec(&snapshot).unwrap()))
        );
        assert!(reopened.entries[0].executable);
        assert_eq!(reopened.entries[0].data, [0xff, 0, 0x23, 0x81]);
    }

    #[test]
    fn cancellable_archive_decode_preserves_bytes_and_stops_between_entry_chunks() {
        let directory = tempfile::tempdir().unwrap();
        git2::Repository::init(directory.path()).unwrap();
        std::fs::write(directory.path().join("asset"), vec![0x81; 256 * 1024]).unwrap();
        let snapshot = crate::capture(
            directory.path(),
            &["asset".into()],
            SnapshotLimits::default(),
        )
        .unwrap();
        let mut archive = Vec::new();
        snapshot.write_archive(&mut archive).unwrap();
        let stop = crate::VolumeCancellation::default();
        let reopened = Snapshot::read_archive_with_cancellation(
            &mut std::io::Cursor::new(&archive),
            snapshot.limits(),
            &stop,
        )
        .unwrap();
        assert_eq!(
            snapshot.capture_digest().unwrap(),
            reopened.capture_digest().unwrap()
        );

        struct CancellingReader<'a> {
            inner: std::io::Cursor<&'a [u8]>,
            stop: crate::VolumeCancellation,
            threshold: u64,
        }
        impl Read for CancellingReader<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                let n = self.inner.read(bytes)?;
                if self.inner.position() >= self.threshold {
                    self.stop.cancel();
                }
                Ok(n)
            }
        }
        let metadata = u64::from_le_bytes(archive[8..16].try_into().unwrap());
        let threshold = 16 + metadata + 64 * 1024;
        let mut reader = CancellingReader {
            inner: std::io::Cursor::new(archive.as_slice()),
            stop: stop.clone(),
            threshold,
        };
        assert!(matches!(
            Snapshot::read_archive_with_cancellation(&mut reader, snapshot.limits(), &stop),
            Err(Error::HelperInterrupted(
                crate::HelperInterruption::Cancelled
            ))
        ));
        assert_eq!(reader.inner.position(), threshold);
        let mut unread = std::io::Cursor::new(archive.as_slice());
        assert!(
            Snapshot::read_archive_with_cancellation(&mut unread, snapshot.limits(), &stop)
                .is_err()
        );
        assert_eq!(unread.position(), 0);
    }

    #[test]
    fn archive_rejects_prefix_size_count_and_per_file_bounds_before_reading_contents() {
        let (_, archive) = encoded();
        for length in [0, SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 1, u64::MAX] {
            let mut prefix = MAGIC.to_vec();
            prefix.extend_from_slice(&length.to_le_bytes());
            assert!(matches!(decode(&prefix), Err(Error::SizeLimit)));
        }
        for size in [SnapshotLimits::default().max_file_bytes + 1, u64::MAX] {
            let forged = rewrite(&archive, |m| m["entries"][0]["bytes"] = size.into());
            assert!(matches!(decode(&forged), Err(Error::SizeLimit)));
        }
        let zero_files = rewrite(&archive, |m| m["limits"]["max_files"] = 0.into());
        assert!(matches!(decode(&zero_files), Err(Error::SizeLimit)));
        let zero_total = rewrite(&archive, |m| m["limits"]["max_total_bytes"] = 0.into());
        assert!(matches!(decode(&zero_total), Err(Error::SizeLimit)));
        let excess_limit = rewrite(&archive, |m| {
            m["limits"]["max_total_bytes"] = (SnapshotLimits::default().max_total_bytes + 1).into()
        });
        assert!(matches!(decode(&excess_limit), Err(Error::SizeLimit)));
    }

    #[test]
    fn archive_rejects_trailing_truncated_altered_and_unsupported_metadata() {
        let (_, archive) = encoded();
        assert!(decode(&archive[..archive.len() - 1]).is_err());
        let mut extra = archive.clone();
        extra.push(0);
        assert!(decode(&extra).is_err());
        let mut altered = archive.clone();
        *altered.last_mut().unwrap() ^= 1;
        assert!(decode(&altered).is_err());
        for field in ["version", "unsupported"] {
            let changed = rewrite(&archive, |m| m[field] = 27.into());
            assert!(decode(&changed).is_err());
        }
        let traversal = rewrite(&archive, |m| m["entries"][0]["path"] = "../outside".into());
        assert!(decode(&traversal).is_err());
        let alias = rewrite(&archive, |m| {
            m["selected_paths"] = serde_json::json!(["asset", "asset"])
        });
        assert!(decode(&alias).is_err());
    }
}
