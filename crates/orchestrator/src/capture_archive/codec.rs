//! Private shared snapshot archive codec. No project selection or execution authority.
use super::*;

pub(super) struct ChunkWriter<'a> {
    blobs: Option<&'a BlobStore>,
    gate: Option<&'a lifecycle::PublicationGate<'a>>,
    failed: bool,
    observer: &'a mut dyn FnMut(CapturePublicationBoundary),
    buffer: Vec<u8>,
    references: Vec<BlobRef>,
    bytes: u64,
    limit: u64,
    hash: Sha256,
}
impl<'a> ChunkWriter<'a> {
    pub(super) fn new(
        blobs: Option<&'a BlobStore>,
        limit: u64,
        observer: &'a mut dyn FnMut(CapturePublicationBoundary),
    ) -> Self {
        Self {
            blobs,
            gate: None,
            failed: false,
            observer,
            buffer: Vec::with_capacity(CAPTURE_CHUNK_BYTES),
            references: Vec::new(),
            bytes: 0,
            limit,
            hash: Sha256::new(),
        }
    }
    pub(super) fn new_guarded(
        blobs: &'a BlobStore,
        limit: u64,
        observer: &'a mut dyn FnMut(CapturePublicationBoundary),
        gate: &'a lifecycle::PublicationGate<'a>,
    ) -> Self {
        let mut writer = Self::new(Some(blobs), limit, observer);
        writer.gate = Some(gate);
        writer
    }
    fn publish_chunk(&mut self) -> std::io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        if self.references.len() >= MAX_CHUNKS {
            return Err(std::io::Error::other("archive chunk limit"));
        }
        let reference = if let Some(gate) = self.gate {
            gate.put(
                self.blobs
                    .ok_or_else(|| std::io::Error::other("missing blob owner"))?,
                self.references.len(),
                &self.buffer,
            )
            .map_err(std::io::Error::other)?
        } else if let Some(blobs) = self.blobs {
            let reference = blobs.put(&self.buffer).map_err(std::io::Error::other)?;
            blobs.get(&reference).map_err(std::io::Error::other)?;
            reference
        } else {
            BlobRef {
                hash: format!("{:x}", Sha256::digest(&self.buffer)),
                size: self.buffer.len() as u64,
            }
        };
        self.references.push(reference);
        if self.blobs.is_some() {
            (self.observer)(CapturePublicationBoundary::ChunkPublished(
                self.references.len(),
            ));
        }
        self.buffer.clear();
        Ok(())
    }
    pub(super) fn finish(mut self) -> std::io::Result<(Vec<BlobRef>, u64, String)> {
        if self.failed {
            return Err(std::io::Error::other("archive writer is interrupted"));
        }
        self.failed = true;
        self.publish_chunk()?;
        Ok((
            self.references,
            self.bytes,
            format!("{:x}", self.hash.finalize()),
        ))
    }
}
impl Write for ChunkWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.failed {
            return Err(std::io::Error::other("archive writer is interrupted"));
        }
        // Set before entering the callback/IO path: unwind and partial failure are sticky.
        self.failed = true;
        let result = self.write_inner(bytes);
        if result.is_ok() {
            self.failed = false;
        }
        result
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.failed {
            return Err(std::io::Error::other("archive writer is interrupted"));
        }
        Ok(())
    }
}
impl ChunkWriter<'_> {
    fn write_inner(&mut self, mut bytes: &[u8]) -> std::io::Result<usize> {
        let len = bytes.len();
        if self.bytes.saturating_add(len as u64) > self.limit {
            return Err(std::io::Error::other("archive aggregate limit"));
        }
        self.hash.update(bytes);
        self.bytes += len as u64;
        while !bytes.is_empty() {
            let count = bytes.len().min(CAPTURE_CHUNK_BYTES - self.buffer.len());
            self.buffer.extend_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            if self.buffer.len() == CAPTURE_CHUNK_BYTES {
                self.publish_chunk()?;
            }
        }
        Ok(len)
    }
}
pub(super) struct ChunkReader<'a> {
    pub(super) blobs: &'a BlobStore,
    pub(super) gate: Option<&'a lifecycle::PublicationGate<'a>>,
    pub(super) references: &'a [BlobRef],
    pub(super) next: usize,
    pub(super) current: std::io::Cursor<Vec<u8>>,
    pub(super) hash: Sha256,
    pub(super) read_bytes: u64,
}
impl Read for ChunkReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        loop {
            let read = self.current.read(bytes)?;
            if read > 0 {
                self.hash.update(&bytes[..read]);
                self.read_bytes += read as u64;
                return Ok(read);
            }
            let Some(reference) = self.references.get(self.next) else {
                return Ok(0);
            };
            let content = if let Some(gate) = self.gate {
                gate.get(self.blobs, self.next, reference)
                    .map_err(std::io::Error::other)?
            } else {
                self.blobs.get(reference).map_err(std::io::Error::other)?
            };
            self.current = std::io::Cursor::new(content);
            self.next += 1;
        }
    }
}

/// Project-independent immutable encoding facts. Internal only; opening this
/// descriptor authenticates bytes, not the ledger or their original producer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArchiveDescriptor {
    pub snapshot_id: String,
    pub capture_digest: String,
    pub archive_digest: String,
    pub encoded_bytes: u64,
    pub raw_bytes: u64,
    pub file_count: usize,
    pub limits: SnapshotLimits,
    pub chunks: Vec<BlobRef>,
    pub format_version: u32,
}
impl ArchiveDescriptor {
    pub(crate) fn validate(&self) -> Result<()> {
        validate_limits(self.limits)?;
        if self.format_version != SNAPSHOT_ARCHIVE_VERSION
            || !hash(&self.snapshot_id)
            || !hash(&self.capture_digest)
            || !hash(&self.archive_digest)
            || self.encoded_bytes == 0
            || self.encoded_bytes
                > self.limits.max_total_bytes + SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 16
            || self.raw_bytes > self.limits.max_total_bytes
            || self.file_count > self.limits.max_files
            || self.chunks.is_empty()
            || self.chunks.len() > MAX_CHUNKS
            || self.chunks.len() as u64 != self.encoded_bytes.div_ceil(CAPTURE_CHUNK_BYTES as u64)
        {
            return Err(integrity());
        }
        let mut total = 0u64;
        for (i, chunk) in self.chunks.iter().enumerate() {
            if !hash(&chunk.hash)
                || chunk.size == 0
                || chunk.size > CAPTURE_CHUNK_BYTES as u64
                || (i + 1 < self.chunks.len() && chunk.size != CAPTURE_CHUNK_BYTES as u64)
            {
                return Err(integrity());
            }
            total = total.checked_add(chunk.size).ok_or_else(integrity)?;
        }
        if total != self.encoded_bytes {
            return Err(integrity());
        }
        Ok(())
    }
    pub(crate) fn open(&self, blobs: &BlobStore) -> Result<Snapshot> {
        self.open_inner(blobs, None)
    }
    fn open_inner(
        &self,
        blobs: &BlobStore,
        stop: Option<&codeswitch_workspace::VolumeCancellation>,
    ) -> Result<Snapshot> {
        self.open_controlled(blobs, stop, &|| Ok(()))
    }
    pub(crate) fn open_controlled(
        &self,
        blobs: &BlobStore,
        stop: Option<&codeswitch_workspace::VolumeCancellation>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Snapshot> {
        check()?;
        self.validate()?;
        let mut raw = ChunkReader {
            blobs,
            gate: None,
            references: &self.chunks,
            next: 0,
            current: std::io::Cursor::new(Vec::new()),
            hash: Sha256::new(),
            read_bytes: 0,
        };
        let snapshot = {
            let mut reader = CheckedArchiveReader {
                inner: &mut raw,
                check,
            };
            if let Some(stop) = stop {
                Snapshot::read_archive_with_cancellation(&mut reader, self.limits, stop)
            } else {
                Snapshot::read_archive(&mut reader, self.limits)
            }
            .map_err(workspace_error)?
        };
        check()?;
        let capture_digest = if let Some(stop) = stop {
            snapshot.capture_digest_with_cancellation(stop)
        } else {
            snapshot.capture_digest()
        }
        .map_err(workspace_error)?;
        if raw.read_bytes != self.encoded_bytes
            || format!("{:x}", raw.hash.finalize()) != self.archive_digest
            || snapshot.id() != self.snapshot_id
            || capture_digest != self.capture_digest
            || snapshot.limits() != self.limits
            || snapshot.file_count() != self.file_count
            || snapshot.total_bytes() != self.raw_bytes
        {
            return Err(integrity());
        }
        if let Some(stop) = stop {
            screen_output(&snapshot, stop)?;
        } else {
            screen_snapshot(&snapshot)?;
        }
        check()?;
        Ok(snapshot)
    }
}
struct CheckedArchiveReader<'a, 'b> {
    inner: &'a mut ChunkReader<'b>,
    check: &'a dyn Fn() -> Result<()>,
}
impl Read for CheckedArchiveReader<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        (self.check)().map_err(std::io::Error::other)?;
        let count = self.inner.read(bytes)?;
        (self.check)().map_err(std::io::Error::other)?;
        Ok(count)
    }
}

pub(crate) fn describe(
    snapshot: &Snapshot,
    stop: &codeswitch_workspace::VolumeCancellation,
) -> Result<ArchiveDescriptor> {
    cancelled(stop)?;
    // Reuse the exact baseline archive policy: reject rather than redact.
    screen_output(snapshot, stop)?;
    cancelled(stop)?;
    let mut callback = |_| {};
    let mut writer = ChunkWriter::new(
        None,
        snapshot.limits().max_total_bytes + SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES as u64 + 16,
        &mut callback,
    );
    snapshot
        .write_archive_with_cancellation(&mut writer, stop)
        .map_err(workspace_error)?;
    let (chunks, encoded_bytes, archive_digest) = writer.finish().map_err(persistence)?;
    let result = ArchiveDescriptor {
        snapshot_id: snapshot.id().to_owned(),
        capture_digest: snapshot
            .capture_digest_with_cancellation(stop)
            .map_err(workspace_error)?,
        archive_digest,
        encoded_bytes,
        raw_bytes: snapshot.total_bytes(),
        file_count: snapshot.file_count(),
        limits: snapshot.limits(),
        chunks,
        format_version: SNAPSHOT_ARCHIVE_VERSION,
    };
    result.validate()?;
    cancelled(stop)?;
    Ok(result)
}
pub(crate) fn publish(
    snapshot: &Snapshot,
    descriptor: &ArchiveDescriptor,
    blobs: &BlobStore,
    stop: &codeswitch_workspace::VolumeCancellation,
) -> Result<()> {
    descriptor.validate()?;
    cancelled(stop)?;
    let mut callback = |_| {};
    let mut writer = ChunkWriter::new(Some(blobs), descriptor.encoded_bytes, &mut callback);
    snapshot
        .write_archive_with_cancellation(&mut writer, stop)
        .map_err(workspace_error)?;
    let (chunks, bytes, hash) = writer.finish().map_err(persistence)?;
    if chunks != descriptor.chunks
        || bytes != descriptor.encoded_bytes
        || hash != descriptor.archive_digest
    {
        return Err(integrity());
    }
    cancelled(stop)?;
    descriptor.open_inner(blobs, Some(stop))?;
    cancelled(stop)
}
fn cancelled(stop: &codeswitch_workspace::VolumeCancellation) -> Result<()> {
    if stop.is_cancelled() {
        Err(Error::InvalidState("Artifact publication cancelled".into()))
    } else {
        Ok(())
    }
}

// The same raw path/whole-entry policy as baseline capture; no transformations.
pub(super) fn screen_output(
    snapshot: &Snapshot,
    stop: &codeswitch_workspace::VolumeCancellation,
) -> Result<()> {
    let check = |bytes: &[u8]| -> Result<()> {
        cancelled(stop)?;
        screen_bytes(bytes).map_err(|e| match e {
            codeswitch_storage::Error::SensitiveData => {
                Error::Permission("Worker output contains a screened credential pattern".into())
            }
            e => persistence(e),
        })
    };
    check(snapshot.source_root().to_string_lossy().as_bytes())?;
    for path in snapshot.selected_paths() {
        check(path.as_bytes())?;
    }
    for (path, bytes) in snapshot.file_contents() {
        check(path.as_bytes())?;
        check(bytes)?;
    }
    cancelled(stop)
}
