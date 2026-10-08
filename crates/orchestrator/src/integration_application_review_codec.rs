//! Immutable review data only. Encoding never calls BlobStore::put: its caller
//! must durably index the complete dry-run descriptor before a publishing pass.
use crate::{Error, Result};
use codeswitch_storage::{screen_bytes, BlobRef, BlobStore};
use codeswitch_workspace::{
    ApplicationAccessibleXattrs, ApplicationChange, ApplicationFileObservation,
    ApplicationIdentity, ApplicationManifest, FileFingerprint,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use uuid::Uuid;

pub(super) const CHUNK_BYTES: usize = 16 * 1024 * 1024;
pub(super) const PAGE_ROWS: usize = 128;
const PAGE_BYTES: usize = 640 * 1024;
const MAX_CHANGES: usize = 100_000;
const MAX_PAGES: usize = MAX_CHANGES.div_ceil(PAGE_ROWS);
const MAX_PATH_BYTES: usize = 16 * 1024 * 1024;
const METADATA_BYTES: usize = 80 * 1024 * 1024;
const XATTR_BYTES: usize = 64 * 1024 * 1024;
const DIRECTORY_BYTES: usize = 64 * 1024;
const FILE_BYTES: u64 = 32 * 1024 * 1024;
const TREE_BYTES: u64 = 256 * 1024 * 1024;
const SIDE_FILES: usize = 50_000;
const HASH_CHUNK: usize = 64 * 1024;
const HEADER_MAGIC: &[u8; 8] = b"CSAREV01";
const DIRECTORY_MAGIC: &[u8; 8] = b"CSARDIR1";
const HEADER_BYTES: usize = 161;
const DIRECTORY_ENTRY_BYTES: usize = 56;
const XATTR_DOMAIN: &[u8] = b"candidateApplicationAccessibleXattrsV1\0";
const XATTR_IMAGE_BYTES: usize = 4_203_115;
// Exact largest row excluding path bytes: before142 + after62 + mode5 +
// parent36 + retained65 + range17 + path length2. This is below the contract512.
const ROW_OVERHEAD: usize = 329;
const _: () = assert!(ROW_OVERHEAD <= 512);
const _: () = assert!(HEADER_BYTES + 12 + MAX_PAGES * DIRECTORY_ENTRY_BYTES <= DIRECTORY_BYTES);
const _: () = assert!(PAGE_ROWS * (4096 + ROW_OVERHEAD) <= PAGE_BYTES);
const _: () = assert!(DIRECTORY_BYTES + MAX_PATH_BYTES + MAX_CHANGES * 512 <= METADATA_BYTES);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stream {
    pub(super) chunks: Vec<BlobRef>,
    pub(super) bytes: u64,
    pub(super) sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Descriptor {
    pub(super) version: u32,
    pub(super) metadata: Stream,
    pub(super) xattrs: Stream,
    pub(super) manifest_digest: String,
    pub(super) change_count: usize,
    pub(super) before_image_bytes: u64,
    pub(super) before_xattr_bytes: u64,
    pub(super) directory_offset: u64,
    pub(super) directory_length: u64,
    pub(super) directory_hash: String,
}
impl Descriptor {
    pub(super) fn ordered_refs(&self) -> impl Iterator<Item = &BlobRef> {
        self.metadata.chunks.iter().chain(&self.xattrs.chunks)
    }
}
pub(super) struct Decoded {
    pub(super) manifest: ApplicationManifest,
    pub(super) xattr_ranges: Vec<Option<(u64, u64)>>,
}

fn invalid() -> Error {
    Error::Persistence(
        "Saved application review encoding is inconsistent or exceeds its bounds".into(),
    )
}
fn reserve<T>(v: &mut Vec<T>, count: usize) -> Result<()> {
    v.try_reserve_exact(count).map_err(|_| invalid())
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn hash(bytes: &[u8], check: &dyn Fn() -> Result<()>) -> Result<String> {
    let mut h = Sha256::new();
    for chunk in bytes.chunks(HASH_CHUNK) {
        check()?;
        h.update(chunk);
    }
    check()?;
    Ok(format!("{:x}", h.finalize()))
}
fn valid_hash(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn unhex(value: &str, bytes: usize) -> Result<Vec<u8>> {
    if !valid_hash(value, bytes) {
        return Err(invalid());
    }
    let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
    Ok(value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| digit(p[0]) * 16 + digit(p[1]))
        .collect())
}
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

// Original struct declaration order is part of the workspace digest domain.
// Do not pass through serde_json::Value, which sorts object keys.
fn manifest_digest(m: &ApplicationManifest, check: &dyn Fn() -> Result<()>) -> Result<String> {
    struct Sink<'a> {
        hash: Sha256,
        check: &'a dyn Fn() -> Result<()>,
    }
    impl Write for Sink<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            (self.check)().map_err(|_| std::io::Error::other("review hashing stopped"))?;
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    check()?;
    let mut sink = Sink {
        hash: Sha256::new(),
        check,
    };
    let result = serde_json::to_writer(&mut sink, &("candidateApplicationManifestV2", m));
    check()?;
    result.map_err(|_| invalid())?;
    Ok(format!("{:x}", sink.hash.finalize()))
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && path.split('/').count() <= 128
        && !path.contains(['\\', ':'])
        && !path.chars().any(|c| {
            c.is_control()
                || matches!(c as u32, 0x2000..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff)
        })
        && path.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && !p.trim_end_matches([' ', '.']).eq_ignore_ascii_case(".git")
        })
}
fn fingerprint(f: &FileFingerprint) -> Result<()> {
    if f.bytes > FILE_BYTES || !valid_hash(&f.git_object_id, 20) || !valid_hash(&f.content_hash, 32)
    {
        return Err(invalid());
    }
    Ok(())
}
fn xattr_summary(s: &ApplicationAccessibleXattrs) -> Result<()> {
    if s.version != 1
        || s.count > 64
        || s.name_bytes < s.count
        || s.name_bytes > s.count * 127
        || s.value_bytes > 4 * 1024 * 1024
        || s.value_bytes > s.count * 1024 * 1024
        || s.encoded_bytes > XATTR_IMAGE_BYTES
        || s.encoded_bytes != XATTR_DOMAIN.len() + 4 + s.count * 10 + s.name_bytes + s.value_bytes
        || !valid_hash(&s.sha256, 32)
    {
        return Err(invalid());
    }
    Ok(())
}
fn validate_manifest(m: &ApplicationManifest, check: &dyn Fn() -> Result<()>) -> Result<()> {
    check()?;
    if m.version != 2
        || m.operation_id.is_nil()
        || m.production_authorized
        || m.changes.len() > MAX_CHANGES
        || m.before_image_bytes > TREE_BYTES
        || m.before_xattr_bytes > XATTR_BYTES
        || !valid_hash(&m.baseline_capture_digest, 32)
        || !valid_hash(&m.merge_digest, 32)
        || !valid_hash(&m.git_binding, 32)
    {
        return Err(invalid());
    }
    let (mut paths, mut images, mut attrs, mut after_bytes, mut before_count, mut after_count) =
        (0usize, 0u64, 0usize, 0u64, 0usize, 0usize);
    let mut previous: Option<&str> = None;
    for (i, c) in m.changes.iter().enumerate() {
        check()?;
        if !valid_path(&c.path)
            || previous.is_some_and(|p| p >= c.path.as_str())
            || c.original_parent_depth >= 128
            || c.original_parent_depth > c.path.matches('/').count()
            || !valid_hash(&c.original_parent_digest, 32)
            || c.retained_name.len() > 63
            || c.retained_name
                != format!(".codeswitch-application-{}-{i:06}", m.operation_id.simple())
            || (c.before.is_none() && c.after.is_none())
        {
            return Err(invalid());
        }
        paths = add(paths, c.path.len())?;
        if paths > MAX_PATH_BYTES {
            return Err(invalid());
        }
        previous = Some(&c.path);
        screen_bytes(c.path.as_bytes()).map_err(|_| invalid())?;
        if let Some(b) = &c.before {
            fingerprint(&b.fingerprint)?;
            xattr_summary(&b.caller_accessible_xattrs)?;
            if b.mode & !0o777 != 0 || (b.mode & 0o111 != 0) != b.fingerprint.executable {
                return Err(invalid());
            }
            before_count += 1;
            images = images
                .checked_add(b.fingerprint.bytes)
                .ok_or_else(invalid)?;
            attrs = add(attrs, b.caller_accessible_xattrs.encoded_bytes)?;
        }
        if let Some(a) = &c.after {
            fingerprint(a)?;
            after_count += 1;
            after_bytes = after_bytes.checked_add(a.bytes).ok_or_else(invalid)?;
        }
        let mode = c.after.as_ref().map(|a| match &c.before {
            None => {
                if a.executable {
                    0o755
                } else {
                    0o644
                }
            }
            Some(b) if a.executable == b.fingerprint.executable => b.mode,
            Some(b) if a.executable => b.mode | 0o100,
            Some(b) => b.mode & !0o111,
        });
        if c.installed_mode != mode
            || before_count > SIDE_FILES
            || after_count > SIDE_FILES
            || images > TREE_BYTES
            || after_bytes > TREE_BYTES
            || attrs > XATTR_BYTES
        {
            return Err(invalid());
        }
    }
    if images != m.before_image_bytes || attrs != m.before_xattr_bytes {
        return Err(invalid());
    }
    check()
}

/// Validate the complete original logical image before chunking. This detects
/// known patterns spanning a future16MiB boundary; BlobStore screening alone cannot.
fn authenticate_xattrs(
    bytes: &[u8],
    s: &ApplicationAccessibleXattrs,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    xattr_summary(s)?;
    if bytes.len() != s.encoded_bytes || bytes.len() > XATTR_IMAGE_BYTES {
        return Err(invalid());
    }
    let mut r = Cursor::new(bytes);
    if r.take(XATTR_DOMAIN.len())? != XATTR_DOMAIN || r.u32()? as usize != s.count {
        return Err(invalid());
    }
    let (mut names, mut values) = (0usize, 0usize);
    let mut previous: Option<&[u8]> = None;
    for _ in 0..s.count {
        check()?;
        let n = r.u16()? as usize;
        if n == 0 || n > 127 {
            return Err(invalid());
        }
        let name = r.take(n)?;
        if name.contains(&0) || previous.is_some_and(|p| p >= name) {
            return Err(invalid());
        }
        previous = Some(name);
        names = add(names, n)?;
        let n = usize::try_from(r.u64()?).map_err(|_| invalid())?;
        if n > 1024 * 1024 {
            return Err(invalid());
        }
        values = add(values, n)?;
        if values > 4 * 1024 * 1024 {
            return Err(invalid());
        }
        r.take(n)?;
    }
    r.end()?;
    if names != s.name_bytes || values != s.value_bytes || hash(bytes, check)? != s.sha256 {
        return Err(invalid());
    }
    screen_bytes(bytes).map_err(|_| invalid())?;
    check()
}

struct Out(Vec<u8>);
impl Out {
    fn bytes(&mut self, b: &[u8]) -> Result<()> {
        if add(self.0.len(), b.len())? > PAGE_BYTES {
            return Err(invalid());
        }
        reserve(&mut self.0, b.len())?;
        self.0.extend_from_slice(b);
        Ok(())
    }
    fn u8(&mut self, n: u8) -> Result<()> {
        self.bytes(&[n])
    }
    fn u16(&mut self, n: u16) -> Result<()> {
        self.bytes(&n.to_be_bytes())
    }
    fn u32(&mut self, n: u32) -> Result<()> {
        self.bytes(&n.to_be_bytes())
    }
    fn u64(&mut self, n: u64) -> Result<()> {
        self.bytes(&n.to_be_bytes())
    }
    fn hash(&mut self, s: &str, n: usize) -> Result<()> {
        self.bytes(&unhex(s, n)?)
    }
    fn string(&mut self, s: &str) -> Result<()> {
        self.u16(u16::try_from(s.len()).map_err(|_| invalid())?)?;
        self.bytes(s.as_bytes())
    }
    fn fingerprint(&mut self, f: &FileFingerprint) -> Result<()> {
        self.hash(&f.git_object_id, 20)?;
        self.hash(&f.content_hash, 32)?;
        self.u64(f.bytes)?;
        self.u8(u8::from(f.executable))
    }
    fn observation(&mut self, b: &ApplicationFileObservation) -> Result<()> {
        let x = &b.caller_accessible_xattrs;
        for n in [
            x.version as usize,
            x.count,
            x.name_bytes,
            x.value_bytes,
            x.encoded_bytes,
        ] {
            self.u32(u32::try_from(n).map_err(|_| invalid())?)?;
        }
        self.hash(&x.sha256, 32)?;
        self.u64(b.identity.device)?;
        self.u64(b.identity.inode)?;
        self.fingerprint(&b.fingerprint)?;
        self.u32(b.mode)?;
        self.u32(b.uid)?;
        self.u32(b.gid)
    }
}
fn header(m: &ApplicationManifest) -> Result<Vec<u8>> {
    let mut out = Out(Vec::new());
    out.bytes(HEADER_MAGIC)?;
    out.u32(m.version)?;
    out.bytes(m.operation_id.as_bytes())?;
    out.u64(m.root.device)?;
    out.u64(m.root.inode)?;
    out.hash(&m.baseline_capture_digest, 32)?;
    out.hash(&m.merge_digest, 32)?;
    out.hash(&m.git_binding, 32)?;
    out.u32(u32::try_from(m.changes.len()).map_err(|_| invalid())?)?;
    out.u64(m.before_image_bytes)?;
    out.u64(m.before_xattr_bytes as u64)?;
    out.u8(u8::from(m.production_authorized))?;
    if out.0.len() != HEADER_BYTES {
        return Err(invalid());
    }
    Ok(out.0)
}
fn row(c: &ApplicationChange, range: Option<(u64, u64)>) -> Result<Vec<u8>> {
    let mut out = Out(Vec::new());
    out.string(&c.path)?;
    out.u8(u8::from(c.before.is_some()))?;
    if let Some(b) = &c.before {
        out.observation(b)?;
    }
    out.u8(u8::from(c.after.is_some()))?;
    if let Some(a) = &c.after {
        out.fingerprint(a)?;
    }
    out.u8(u8::from(c.installed_mode.is_some()))?;
    if let Some(mode) = c.installed_mode {
        out.u32(mode)?;
    }
    out.hash(&c.original_parent_digest, 32)?;
    out.u32(c.original_parent_depth as u32)?;
    out.string(&c.retained_name)?;
    out.u8(u8::from(range.is_some()))?;
    if let Some((offset, length)) = range {
        out.u64(offset)?;
        out.u64(length)?;
    }
    if out.0.len().saturating_sub(c.path.len()) > ROW_OVERHEAD {
        return Err(invalid());
    }
    Ok(out.0)
}
#[derive(Debug, Clone)]
struct Page {
    first: usize,
    count: usize,
    offset: u64,
    length: usize,
    hash: String,
}
fn directory(pages: &[Page]) -> Result<Vec<u8>> {
    if pages.len() > MAX_PAGES {
        return Err(invalid());
    }
    let mut out = Out(Vec::new());
    out.bytes(DIRECTORY_MAGIC)?;
    out.u32(pages.len() as u32)?;
    for (i, p) in pages.iter().enumerate() {
        out.u32(i as u32)?;
        out.u32(p.first as u32)?;
        out.u32(p.count as u32)?;
        out.u64(p.offset)?;
        out.u32(p.length as u32)?;
        out.hash(&p.hash, 32)?;
    }
    if out.0.len() > DIRECTORY_BYTES {
        return Err(invalid());
    }
    Ok(out.0)
}

type Emit<'e> = dyn FnMut(usize, &[u8], &BlobRef) -> Result<()> + 'e;

struct ChunkWriter<'a, 'b> {
    buffer: Vec<u8>,
    refs: Vec<BlobRef>,
    bytes: u64,
    hash: Sha256,
    limit: usize,
    first: usize,
    check: &'a dyn Fn() -> Result<()>,
    emit: &'b mut Emit<'b>,
}
impl<'a, 'b> ChunkWriter<'a, 'b> {
    fn new(
        limit: usize,
        first: usize,
        check: &'a dyn Fn() -> Result<()>,
        emit: &'b mut Emit<'b>,
    ) -> Self {
        Self {
            buffer: Vec::new(),
            refs: Vec::new(),
            bytes: 0,
            hash: Sha256::new(),
            limit,
            first,
            check,
            emit,
        }
    }
    fn write(&mut self, mut bytes: &[u8]) -> Result<()> {
        let total = self
            .bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(invalid)?;
        if total > self.limit as u64 {
            return Err(invalid());
        }
        while !bytes.is_empty() {
            (self.check)()?;
            let n = bytes
                .len()
                .min(CHUNK_BYTES - self.buffer.len())
                .min(HASH_CHUNK);
            if self.buffer.capacity() < CHUNK_BYTES {
                let additional = CHUNK_BYTES - self.buffer.len();
                reserve(&mut self.buffer, additional)?;
            }
            self.buffer.extend_from_slice(&bytes[..n]);
            self.hash.update(&bytes[..n]);
            self.bytes += n as u64;
            bytes = &bytes[n..];
            if self.buffer.len() == CHUNK_BYTES {
                self.flush()?;
            }
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        if self.refs.len() >= self.limit.div_ceil(CHUNK_BYTES) {
            return Err(invalid());
        }
        let r = BlobRef {
            hash: hash(&self.buffer, self.check)?,
            size: self.buffer.len() as u64,
        };
        (self.check)()?;
        (self.emit)(self.first + self.refs.len(), &self.buffer, &r)?;
        (self.check)()?;
        self.refs.push(r);
        self.buffer.clear();
        Ok(())
    }
    fn finish(mut self) -> Result<Stream> {
        self.flush()?;
        (self.check)()?;
        Ok(Stream {
            chunks: self.refs,
            bytes: self.bytes,
            sha256: format!("{:x}", self.hash.finalize()),
        })
    }
}

pub(super) fn encode<'a>(
    manifest: &ApplicationManifest,
    xattrs: impl Fn(&str) -> Option<&'a [u8]>,
    check: &dyn Fn() -> Result<()>,
    emit: &mut Emit<'_>,
) -> Result<Descriptor> {
    // Entire logical pre-screen and structural validation precede every emit.
    validate_manifest(manifest, check)?;
    let mut ranges = Vec::new();
    reserve(&mut ranges, manifest.changes.len())?;
    let mut offset = 0u64;
    for c in &manifest.changes {
        check()?;
        let range = match (&c.before, xattrs(&c.path)) {
            (None, None) => None,
            (Some(b), Some(bytes)) => {
                authenticate_xattrs(bytes, &b.caller_accessible_xattrs, check)?;
                let start = offset;
                offset = offset.checked_add(bytes.len() as u64).ok_or_else(invalid)?;
                if offset > XATTR_BYTES as u64 {
                    return Err(invalid());
                }
                Some((start, bytes.len() as u64))
            }
            _ => return Err(invalid()),
        };
        ranges.push(range);
    }
    if offset != manifest.before_xattr_bytes as u64 {
        return Err(invalid());
    }
    let digest = manifest_digest(manifest, check)?;
    let mut writer = ChunkWriter::new(METADATA_BYTES, 0, check, emit);
    writer.write(&header(manifest)?)?;
    let mut pages = Vec::new();
    reserve(&mut pages, manifest.changes.len().div_ceil(PAGE_ROWS))?;
    for (i, entries) in manifest.changes.chunks(PAGE_ROWS).enumerate() {
        check()?;
        let mut page = Out(Vec::new());
        for (j, c) in entries.iter().enumerate() {
            check()?;
            page.bytes(&row(c, ranges[i * PAGE_ROWS + j])?)?;
        }
        pages.push(Page {
            first: i * PAGE_ROWS,
            count: entries.len(),
            offset: writer.bytes,
            length: page.0.len(),
            hash: hash(&page.0, check)?,
        });
        writer.write(&page.0)?;
    }
    let directory_offset = writer.bytes;
    let dir = directory(&pages)?;
    let directory_hash = hash(&dir, check)?;
    writer.write(&dir)?;
    let metadata = writer.finish()?;
    let mut writer = ChunkWriter::new(XATTR_BYTES, metadata.chunks.len(), check, emit);
    for c in &manifest.changes {
        check()?;
        if let Some(b) = &c.before {
            let bytes = xattrs(&c.path).ok_or_else(invalid)?;
            authenticate_xattrs(bytes, &b.caller_accessible_xattrs, check)?;
            writer.write(bytes)?;
        }
    }
    let descriptor = Descriptor {
        version: 1,
        metadata,
        xattrs: writer.finish()?,
        manifest_digest: digest,
        change_count: manifest.changes.len(),
        before_image_bytes: manifest.before_image_bytes,
        before_xattr_bytes: manifest.before_xattr_bytes as u64,
        directory_offset,
        directory_length: dir.len() as u64,
        directory_hash,
    };
    validate_descriptor(&descriptor)?;
    check()?;
    Ok(descriptor)
}

fn validate_stream(s: &Stream, limit: usize) -> Result<()> {
    if s.bytes > limit as u64
        || !valid_hash(&s.sha256, 32)
        || s.chunks.len() > limit.div_ceil(CHUNK_BYTES)
        || s.chunks.len() as u64 != s.bytes.div_ceil(CHUNK_BYTES as u64)
    {
        return Err(invalid());
    }
    let mut total = 0u64;
    for (i, r) in s.chunks.iter().enumerate() {
        if !valid_hash(&r.hash, 32)
            || r.size == 0
            || r.size > CHUNK_BYTES as u64
            || (i + 1 < s.chunks.len() && r.size != CHUNK_BYTES as u64)
        {
            return Err(invalid());
        }
        total = total.checked_add(r.size).ok_or_else(invalid)?;
    }
    if total != s.bytes || (s.bytes == 0 && s.sha256 != format!("{:x}", Sha256::digest([]))) {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn validate_descriptor(d: &Descriptor) -> Result<()> {
    if d.version != 1
        || d.change_count > MAX_CHANGES
        || d.before_image_bytes > TREE_BYTES
        || d.before_xattr_bytes > XATTR_BYTES as u64
        || d.before_xattr_bytes != d.xattrs.bytes
        || !valid_hash(&d.manifest_digest, 32)
        || !valid_hash(&d.directory_hash, 32)
        || d.directory_offset < HEADER_BYTES as u64
        || d.directory_length > DIRECTORY_BYTES as u64
        || d.directory_length
            != (12 + d.change_count.div_ceil(PAGE_ROWS) * DIRECTORY_ENTRY_BYTES) as u64
        || d.directory_offset.checked_add(d.directory_length) != Some(d.metadata.bytes)
    {
        return Err(invalid());
    }
    validate_stream(&d.metadata, METADATA_BYTES)?;
    validate_stream(&d.xattrs, XATTR_BYTES)?;
    // Same content address with contradictory lengths is never deduplication.
    for (i, r) in d.ordered_refs().enumerate() {
        if d.ordered_refs()
            .take(i)
            .any(|old| old.hash == r.hash && old.size != r.size)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = add(self.at, n)?;
        let bytes = self.bytes.get(self.at..end).ok_or_else(invalid)?;
        self.at = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn boolean(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        }
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().map_err(|_| invalid())?,
        ))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| invalid())?,
        ))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().map_err(|_| invalid())?,
        ))
    }
    fn hash(&mut self, n: usize) -> Result<String> {
        Ok(hex(self.take(n)?))
    }
    fn string(&mut self, max: usize) -> Result<String> {
        let n = self.u16()? as usize;
        if n > max {
            return Err(invalid());
        }
        Ok(std::str::from_utf8(self.take(n)?)
            .map_err(|_| invalid())?
            .to_owned())
    }
    fn fingerprint(&mut self) -> Result<FileFingerprint> {
        let f = FileFingerprint {
            git_object_id: self.hash(20)?,
            content_hash: self.hash(32)?,
            bytes: self.u64()?,
            executable: self.boolean()?,
        };
        fingerprint(&f)?;
        Ok(f)
    }
    fn observation(&mut self) -> Result<ApplicationFileObservation> {
        let s = ApplicationAccessibleXattrs {
            version: self.u32()?,
            count: self.u32()? as usize,
            name_bytes: self.u32()? as usize,
            value_bytes: self.u32()? as usize,
            encoded_bytes: self.u32()? as usize,
            sha256: self.hash(32)?,
        };
        xattr_summary(&s)?;
        Ok(ApplicationFileObservation {
            caller_accessible_xattrs: s,
            identity: ApplicationIdentity {
                device: self.u64()?,
                inode: self.u64()?,
            },
            fingerprint: self.fingerprint()?,
            mode: self.u32()?,
            uid: self.u32()?,
            gid: self.u32()?,
        })
    }
    fn end(&self) -> Result<()> {
        if self.at == self.bytes.len() {
            Ok(())
        } else {
            Err(invalid())
        }
    }
}
fn parse_directory(bytes: &[u8], d: &Descriptor) -> Result<Vec<Page>> {
    let mut r = Cursor::new(bytes);
    if r.take(8)? != DIRECTORY_MAGIC {
        return Err(invalid());
    }
    let n = r.u32()? as usize;
    if n != d.change_count.div_ceil(PAGE_ROWS) || n > MAX_PAGES {
        return Err(invalid());
    }
    let mut pages = Vec::new();
    reserve(&mut pages, n)?;
    let mut offset = HEADER_BYTES as u64;
    for i in 0..n {
        let ordinal = r.u32()? as usize;
        let p = Page {
            first: r.u32()? as usize,
            count: r.u32()? as usize,
            offset: r.u64()?,
            length: r.u32()? as usize,
            hash: r.hash(32)?,
        };
        if ordinal != i
            || p.first != i * PAGE_ROWS
            || p.count != (d.change_count - p.first).min(PAGE_ROWS)
            || p.length == 0
            || p.length > PAGE_BYTES
            || p.offset != offset
        {
            return Err(invalid());
        }
        offset = offset.checked_add(p.length as u64).ok_or_else(invalid)?;
        if offset > d.directory_offset {
            return Err(invalid());
        }
        pages.push(p);
    }
    r.end()?;
    if offset != d.directory_offset {
        return Err(invalid());
    }
    Ok(pages)
}

fn get_chunk(blobs: &BlobStore, r: &BlobRef, check: &dyn Fn() -> Result<()>) -> Result<Vec<u8>> {
    check()?;
    if r.size == 0 || r.size > CHUNK_BYTES as u64 || !valid_hash(&r.hash, 32) {
        return Err(invalid());
    }
    let bytes = blobs.get(r).map_err(|_| invalid())?;
    check()?;
    if bytes.len() as u64 != r.size || hash(&bytes, check)? != r.hash {
        return Err(invalid());
    }
    Ok(bytes)
}
fn range(
    s: &Stream,
    start: u64,
    len: usize,
    max: usize,
    blobs: &BlobStore,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    check()?;
    if len > max
        || start
            .checked_add(len as u64)
            .is_none_or(|end| end > s.bytes)
    {
        return Err(invalid());
    }
    let mut out = Vec::new();
    reserve(&mut out, len)?;
    let mut offset = start;
    while out.len() < len {
        check()?;
        let i = usize::try_from(offset / CHUNK_BYTES as u64).map_err(|_| invalid())?;
        let within = (offset % CHUNK_BYTES as u64) as usize;
        let bytes = get_chunk(blobs, s.chunks.get(i).ok_or_else(invalid)?, check)?;
        let n = (len - out.len()).min(bytes.len().checked_sub(within).ok_or_else(invalid)?);
        if n == 0 {
            return Err(invalid());
        }
        for part in bytes[within..within + n].chunks(HASH_CHUNK) {
            check()?;
            out.extend_from_slice(part);
        }
        offset += n as u64;
    }
    check()?;
    Ok(out)
}
struct Reader<'a> {
    stream: &'a Stream,
    blobs: &'a BlobStore,
    check: &'a dyn Fn() -> Result<()>,
    next: usize,
    buffer: Vec<u8>,
    within: usize,
    bytes: u64,
    hash: Sha256,
}
impl<'a> Reader<'a> {
    fn new(stream: &'a Stream, blobs: &'a BlobStore, check: &'a dyn Fn() -> Result<()>) -> Self {
        Self {
            stream,
            blobs,
            check,
            next: 0,
            buffer: Vec::new(),
            within: 0,
            bytes: 0,
            hash: Sha256::new(),
        }
    }
    fn take(&mut self, n: usize, max: usize) -> Result<Vec<u8>> {
        (self.check)()?;
        if n > max
            || self
                .bytes
                .checked_add(n as u64)
                .is_none_or(|end| end > self.stream.bytes)
        {
            return Err(invalid());
        }
        let mut out = Vec::new();
        reserve(&mut out, n)?;
        while out.len() < n {
            (self.check)()?;
            if self.within == self.buffer.len() {
                // Drop the previous plaintext allocation before fetching another chunk.
                self.buffer = Vec::new();
                self.buffer = get_chunk(
                    self.blobs,
                    self.stream.chunks.get(self.next).ok_or_else(invalid)?,
                    self.check,
                )?;
                self.within = 0;
                self.next += 1;
            }
            let count = (n - out.len())
                .min(self.buffer.len() - self.within)
                .min(HASH_CHUNK);
            let part = &self.buffer[self.within..self.within + count];
            self.hash.update(part);
            out.extend_from_slice(part);
            self.within += count;
            self.bytes += count as u64;
        }
        Ok(out)
    }
    fn finish(self) -> Result<()> {
        (self.check)()?;
        if self.bytes != self.stream.bytes
            || self.next != self.stream.chunks.len()
            || self.within != self.buffer.len()
            || format!("{:x}", self.hash.finalize()) != self.stream.sha256
        {
            return Err(invalid());
        }
        Ok(())
    }
}
fn parse_header(bytes: &[u8], d: &Descriptor) -> Result<ApplicationManifest> {
    let mut r = Cursor::new(bytes);
    if r.take(8)? != HEADER_MAGIC {
        return Err(invalid());
    }
    let version = r.u32()?;
    let operation_id = Uuid::from_slice(r.take(16)?).map_err(|_| invalid())?;
    let root = ApplicationIdentity {
        device: r.u64()?,
        inode: r.u64()?,
    };
    let baseline_capture_digest = r.hash(32)?;
    let merge_digest = r.hash(32)?;
    let git_binding = r.hash(32)?;
    let count = r.u32()? as usize;
    let before_image_bytes = r.u64()?;
    let before_xattr_bytes = r.u64()?;
    let production_authorized = r.boolean()?;
    r.end()?;
    if count != d.change_count
        || before_image_bytes != d.before_image_bytes
        || before_xattr_bytes != d.before_xattr_bytes
    {
        return Err(invalid());
    }
    Ok(ApplicationManifest {
        version,
        operation_id,
        root,
        baseline_capture_digest,
        merge_digest,
        git_binding,
        changes: Vec::new(),
        before_image_bytes,
        before_xattr_bytes: usize::try_from(before_xattr_bytes).map_err(|_| invalid())?,
        production_authorized,
    })
}
fn parse_row(r: &mut Cursor<'_>) -> Result<(ApplicationChange, Option<(u64, u64)>)> {
    let start = r.at;
    let path = r.string(4096)?;
    let before = if r.boolean()? {
        Some(r.observation()?)
    } else {
        None
    };
    let after = if r.boolean()? {
        Some(r.fingerprint()?)
    } else {
        None
    };
    let installed_mode = if r.boolean()? { Some(r.u32()?) } else { None };
    let original_parent_digest = r.hash(32)?;
    let original_parent_depth = r.u32()? as usize;
    let retained_name = r.string(63)?;
    let range = if r.boolean()? {
        Some((r.u64()?, r.u64()?))
    } else {
        None
    };
    if r.at - start - path.len() > ROW_OVERHEAD || before.is_some() != range.is_some() {
        return Err(invalid());
    }
    Ok((
        ApplicationChange {
            path,
            before,
            after,
            installed_mode,
            original_parent_digest,
            original_parent_depth,
            retained_name,
        },
        range,
    ))
}

pub(super) fn decode(
    d: &Descriptor,
    blobs: &BlobStore,
    check: &dyn Fn() -> Result<()>,
) -> Result<Decoded> {
    check()?;
    validate_descriptor(d)?;
    let dir = range(
        &d.metadata,
        d.directory_offset,
        d.directory_length as usize,
        DIRECTORY_BYTES,
        blobs,
        check,
    )?;
    if hash(&dir, check)? != d.directory_hash {
        return Err(invalid());
    }
    let pages = parse_directory(&dir, d)?;
    let mut reader = Reader::new(&d.metadata, blobs, check);
    let mut manifest = parse_header(&reader.take(HEADER_BYTES, HEADER_BYTES)?, d)?;
    reserve(&mut manifest.changes, d.change_count)?;
    let mut ranges = Vec::new();
    reserve(&mut ranges, d.change_count)?;
    let mut next_xattr = 0u64;
    for p in pages {
        check()?;
        if reader.bytes != p.offset || manifest.changes.len() != p.first {
            return Err(invalid());
        }
        let bytes = reader.take(p.length, PAGE_BYTES)?;
        if hash(&bytes, check)? != p.hash {
            return Err(invalid());
        }
        let mut cursor = Cursor::new(&bytes);
        for _ in 0..p.count {
            check()?;
            let (c, range) = parse_row(&mut cursor)?;
            if let Some((offset, length)) = range {
                if offset != next_xattr
                    || c.before
                        .as_ref()
                        .is_none_or(|b| length != b.caller_accessible_xattrs.encoded_bytes as u64)
                {
                    return Err(invalid());
                }
                next_xattr = next_xattr.checked_add(length).ok_or_else(invalid)?;
                if next_xattr > d.xattrs.bytes {
                    return Err(invalid());
                }
            }
            manifest.changes.push(c);
            ranges.push(range);
        }
        cursor.end()?;
    }
    if reader.take(dir.len(), DIRECTORY_BYTES)? != dir || next_xattr != d.xattrs.bytes {
        return Err(invalid());
    }
    reader.finish()?;
    validate_manifest(&manifest, check)?;
    if manifest_digest(&manifest, check)? != d.manifest_digest {
        return Err(invalid());
    }
    let mut reader = Reader::new(&d.xattrs, blobs, check);
    for (c, range) in manifest.changes.iter().zip(&ranges) {
        check()?;
        if let (Some(b), Some((offset, length))) = (&c.before, range) {
            if reader.bytes != *offset {
                return Err(invalid());
            }
            let bytes = reader.take(
                usize::try_from(*length).map_err(|_| invalid())?,
                XATTR_IMAGE_BYTES,
            )?;
            authenticate_xattrs(&bytes, &b.caller_accessible_xattrs, check)?;
        }
    }
    reader.finish()?;
    check()?;
    Ok(Decoded {
        manifest,
        xattr_ranges: ranges,
    })
}

pub(super) fn read_xattrs(
    d: &Descriptor,
    decoded: &Decoded,
    index: usize,
    blobs: &BlobStore,
    check: &dyn Fn() -> Result<()>,
) -> Result<Option<Vec<u8>>> {
    check()?;
    validate_descriptor(d)?;
    validate_manifest(&decoded.manifest, check)?;
    if decoded.manifest.changes.len() != d.change_count
        || decoded.xattr_ranges.len() != d.change_count
        || manifest_digest(&decoded.manifest, check)? != d.manifest_digest
    {
        return Err(invalid());
    }
    let mut expected_offset = 0u64;
    for (c, observed_range) in decoded.manifest.changes.iter().zip(&decoded.xattr_ranges) {
        check()?;
        let expected = if let Some(b) = &c.before {
            let length = b.caller_accessible_xattrs.encoded_bytes as u64;
            let result = Some((expected_offset, length));
            expected_offset = expected_offset.checked_add(length).ok_or_else(invalid)?;
            result
        } else {
            None
        };
        if *observed_range != expected {
            return Err(invalid());
        }
    }
    if expected_offset != d.xattrs.bytes {
        return Err(invalid());
    }
    let c = decoded.manifest.changes.get(index).ok_or_else(invalid)?;
    match (&c.before, decoded.xattr_ranges[index]) {
        (None, None) => Ok(None),
        (Some(b), Some((offset, length))) => {
            let bytes = range(
                &d.xattrs,
                offset,
                usize::try_from(length).map_err(|_| invalid())?,
                XATTR_IMAGE_BYTES,
                blobs,
                check,
            )?;
            authenticate_xattrs(&bytes, &b.caller_accessible_xattrs, check)?;
            Ok(Some(bytes))
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::BTreeMap};

    fn check() -> Result<()> {
        Ok(())
    }
    fn image(entries: &[(&[u8], &[u8])]) -> (Vec<u8>, ApplicationAccessibleXattrs) {
        let mut out = XATTR_DOMAIN.to_vec();
        out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        let (mut names, mut values) = (0, 0);
        for (name, value) in entries {
            out.extend_from_slice(&(name.len() as u16).to_be_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&(value.len() as u64).to_be_bytes());
            out.extend_from_slice(value);
            names += name.len();
            values += value.len();
        }
        let s = ApplicationAccessibleXattrs {
            version: 1,
            count: entries.len(),
            name_bytes: names,
            value_bytes: values,
            encoded_bytes: out.len(),
            sha256: hash(&out, &check).unwrap(),
        };
        (out, s)
    }
    fn fp(bytes: &[u8], executable: bool) -> FileFingerprint {
        FileFingerprint::from_bytes(bytes, executable).unwrap()
    }
    fn manifest() -> ApplicationManifest {
        ApplicationManifest {
            version: 2,
            operation_id: Uuid::from_u128(1),
            root: ApplicationIdentity {
                device: 17,
                inode: 29,
            },
            baseline_capture_digest: "a".repeat(64),
            merge_digest: "b".repeat(64),
            git_binding: "c".repeat(64),
            changes: Vec::new(),
            before_image_bytes: 0,
            before_xattr_bytes: 0,
            production_authorized: false,
        }
    }
    fn change(
        m: &ApplicationManifest,
        path: &str,
        i: usize,
        before: Option<(FileFingerprint, ApplicationAccessibleXattrs)>,
        after: Option<FileFingerprint>,
    ) -> ApplicationChange {
        let before = before.map(|(f, x)| ApplicationFileObservation {
            mode: if f.executable { 0o750 } else { 0o640 },
            fingerprint: f,
            caller_accessible_xattrs: x,
            identity: ApplicationIdentity {
                device: 17,
                inode: i as u64 + 1,
            },
            uid: 501,
            gid: 20,
        });
        let installed_mode = after.as_ref().map(|a| match &before {
            None => {
                if a.executable {
                    0o755
                } else {
                    0o644
                }
            }
            Some(b) if a.executable == b.fingerprint.executable => b.mode,
            Some(b) if a.executable => b.mode | 0o100,
            Some(b) => b.mode & !0o111,
        });
        ApplicationChange {
            path: path.into(),
            before,
            after,
            installed_mode,
            original_parent_digest: "d".repeat(64),
            original_parent_depth: path.matches('/').count(),
            retained_name: format!(".codeswitch-application-{}-{i:06}", m.operation_id.simple()),
        }
    }
    fn totals(m: &mut ApplicationManifest) {
        m.before_image_bytes = m
            .changes
            .iter()
            .filter_map(|c| c.before.as_ref())
            .map(|b| b.fingerprint.bytes)
            .sum();
        m.before_xattr_bytes = m
            .changes
            .iter()
            .filter_map(|c| c.before.as_ref())
            .map(|b| b.caller_accessible_xattrs.encoded_bytes)
            .sum();
    }
    fn fixture() -> (ApplicationManifest, BTreeMap<String, Vec<u8>>) {
        let mut m = manifest();
        let (raw, summary) = image(&[
            (b"user.binary", &[0, 0xff, 0x80, 13, 10]),
            (b"user.label", "café 雪".as_bytes()),
        ]);
        let (empty, empty_summary) = image(&[]);
        m.changes = vec![
            change(&m, "a-add/雪.txt", 0, None, Some(fp(b"new\r\n", false))),
            change(
                &m,
                "b-delete",
                1,
                Some((fp(b"old", false), summary.clone())),
                None,
            ),
            change(
                &m,
                "c-mode",
                2,
                Some((fp(b"same", false), empty_summary)),
                Some(fp(b"same", true)),
            ),
            change(
                &m,
                "d-café",
                3,
                Some((fp(b"before\r\n", true), summary)),
                Some(fp(b"after", false)),
            ),
        ];
        totals(&mut m);
        (
            m,
            BTreeMap::from([
                ("b-delete".into(), raw.clone()),
                ("c-mode".into(), empty),
                ("d-café".into(), raw),
            ]),
        )
    }
    fn dry(m: &ApplicationManifest, images: &BTreeMap<String, Vec<u8>>) -> Descriptor {
        encode(
            m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |_, _, _| Ok(()),
        )
        .unwrap()
    }
    fn publish(
        m: &ApplicationManifest,
        images: &BTreeMap<String, Vec<u8>>,
        blobs: &BlobStore,
    ) -> Descriptor {
        let plan = dry(m, images);
        let refs = plan.ordered_refs().cloned().collect::<Vec<_>>();
        let mut seen = Vec::new();
        let actual = encode(
            m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |i, bytes, expected| {
                assert_eq!(i, seen.len());
                assert_eq!(expected, &refs[i]);
                assert_eq!(&blobs.put(bytes).unwrap(), expected);
                seen.push(i);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(actual, plan);
        assert_eq!(seen.len(), refs.len());
        actual
    }
    fn store(temp: &tempfile::TempDir) -> BlobStore {
        BlobStore::open(temp.path().join("blobs"), &[42; 32]).unwrap()
    }

    #[test]
    fn review_codec_exact_binary_unicode_empty_add_delete_mode_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = publish(&m, &images, &blobs);
        let decoded = decode(&d, &blobs, &check).unwrap();
        assert_eq!(decoded.manifest, m);
        for (i, c) in m.changes.iter().enumerate() {
            assert_eq!(
                read_xattrs(&d, &decoded, i, &blobs, &check).unwrap(),
                images.get(&c.path).cloned()
            );
        }
        assert_eq!(
            d.manifest_digest,
            format!(
                "{:x}",
                Sha256::digest(
                    serde_json::to_vec(&("candidateApplicationManifestV2", &m)).unwrap()
                )
            )
        );
        assert!(!decoded.manifest.production_authorized);
    }
    #[test]
    fn review_codec_empty_delta_has_no_xattr_chunks_and_authenticates_empty_stream() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let m = manifest();
        let d = publish(&m, &BTreeMap::new(), &blobs);
        assert!(d.xattrs.chunks.is_empty());
        assert_eq!(d.directory_length, 12);
        assert_eq!(decode(&d, &blobs, &check).unwrap().manifest, m);
    }
    #[test]
    fn review_codec_sensitive_last_image_is_rejected_before_any_emit() {
        let (mut m, mut images) = fixture();
        let token = [b"sk-proj-".as_slice(), b"ABCDEFGHIJKLMNOPQRSTUVWXYZ123456"].concat();
        let (raw, summary) = image(&[(b"user.value", &token)]);
        m.changes[3]
            .before
            .as_mut()
            .unwrap()
            .caller_accessible_xattrs = summary;
        images.insert(m.changes[3].path.clone(), raw);
        totals(&mut m);
        let emitted = Cell::new(0);
        assert!(encode(
            &m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |_, _, _| {
                emitted.set(emitted.get() + 1);
                Ok(())
            }
        )
        .is_err());
        assert_eq!(emitted.get(), 0);
    }
    #[test]
    fn review_codec_path_and_xattr_logical_screen_is_not_chunk_local() {
        let mut m = manifest();
        let (raw, summary) = image(&[(b"user.data", &[b'x'; 64])]);
        let images: BTreeMap<String, Vec<u8>> =
            BTreeMap::from([("sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456".into(), raw)]);
        m.changes.push(change(
            &m,
            images.first_key_value().unwrap().0,
            0,
            Some((fp(b"", false), summary)),
            None,
        ));
        totals(&mut m);
        let mut called = false;
        assert!(encode(
            &m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |_, _, _| {
                called = true;
                Ok(())
            }
        )
        .is_err());
        assert!(!called);
    }
    #[test]
    fn review_codec_noncanonical_xattr_names_lengths_and_summary_reject() {
        for entries in [
            vec![(b"b".as_slice(), b"v".as_slice()), (b"a", b"v")],
            vec![(b"a".as_slice(), b"v".as_slice()), (b"a", b"w")],
            vec![(b"a\0b".as_slice(), b"v".as_slice())],
        ] {
            let (raw, s) = image(&entries);
            assert!(authenticate_xattrs(&raw, &s, &check).is_err());
        }
        let (raw, mut s) = image(&[(b"a", b"v")]);
        s.name_bytes += 1;
        assert!(authenticate_xattrs(&raw, &s, &check).is_err());
        let (mut raw, s) = image(&[]);
        raw.push(0);
        assert!(authenticate_xattrs(&raw, &s, &check).is_err());
    }
    #[test]
    fn review_codec_corrupt_descriptor_is_rejected_before_storage_read() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = dry(&m, &images);
        for n in 0..6 {
            let mut bad = d.clone();
            match n {
                0 => bad.change_count = usize::MAX,
                1 => bad.directory_offset = u64::MAX,
                2 => bad.metadata.bytes = u64::MAX,
                3 => bad.metadata.chunks[0].size = u64::MAX,
                4 => bad.xattrs.sha256 = "a".repeat(65),
                _ => bad.directory_length += 1,
            }
            assert!(validate_descriptor(&bad).is_err());
            assert!(decode(&bad, &blobs, &check).is_err());
        }
    }
    #[test]
    fn review_codec_missing_chunk_and_wrong_stream_or_manifest_hash_reject() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = dry(&m, &images);
        assert!(decode(&d, &blobs, &check).is_err());
        let d = publish(&m, &images, &blobs);
        for n in 0..4 {
            let mut bad = d.clone();
            match n {
                0 => bad.metadata.sha256 = "e".repeat(64),
                1 => bad.xattrs.sha256 = "e".repeat(64),
                2 => bad.manifest_digest = "e".repeat(64),
                _ => bad.directory_hash = "e".repeat(64),
            }
            assert!(decode(&bad, &blobs, &check).is_err());
        }
    }
    #[test]
    fn review_codec_page_hash_and_noncontiguous_directory_reject_even_with_new_stream_hash() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = publish(&m, &images, &blobs);
        assert_eq!(d.metadata.chunks.len(), 1);
        let original = blobs.get(&d.metadata.chunks[0]).unwrap();
        for n in 0..3 {
            let mut bytes = original.clone();
            let mut bad = d.clone();
            if n == 0 {
                bytes[HEADER_BYTES + 2] ^= 1;
            } else {
                let at = d.directory_offset as usize + 12;
                if n == 1 {
                    bytes[at + 12 + 7] ^= 1;
                } else {
                    bytes[at + 4 + 3] ^= 1;
                }
                bad.directory_hash = hash(&bytes[d.directory_offset as usize..], &check).unwrap();
            }
            bad.metadata.chunks = vec![blobs.put(&bytes).unwrap()];
            bad.metadata.sha256 = hash(&bytes, &check).unwrap();
            assert!(decode(&bad, &blobs, &check).is_err());
        }
    }
    #[test]
    fn review_codec_trailing_page_bytes_and_invalid_option_tags_reject() {
        let (m, images) = fixture();
        let d = dry(&m, &images);
        let c = &m.changes[0];
        let mut bytes = row(c, None).unwrap();
        bytes[2 + c.path.len()] = 2;
        assert!(parse_row(&mut Cursor::new(&bytes)).is_err());
        let mut bytes = row(c, None).unwrap();
        bytes.push(0);
        let mut r = Cursor::new(&bytes);
        parse_row(&mut r).unwrap();
        assert!(r.end().is_err());
        // A before image and its exact xattr range are inseparable, even when
        // both option tags are individually valid. Additions must have neither.
        for (c, range) in [(&m.changes[0], Some((0, 1))), (&m.changes[1], None)] {
            assert!(parse_row(&mut Cursor::new(&row(c, range).unwrap())).is_err());
        }
        for index in 0..m.changes.len() {
            let mut bad = m.clone();
            bad.changes[index].installed_mode = if bad.changes[index].after.is_some() {
                None
            } else {
                Some(0o644)
            };
            assert!(validate_manifest(&bad, &check).is_err());
        }
        let mut dir = directory(&[Page {
            first: 0,
            count: 4,
            offset: HEADER_BYTES as u64,
            length: 1,
            hash: "a".repeat(64),
        }])
        .unwrap();
        dir.push(0);
        assert!(parse_directory(&dir, &d).is_err());
    }
    #[test]
    fn review_codec_duplicate_unordered_unsafe_and_overlimit_paths_reject_before_emit() {
        let (m, images) = fixture();
        for path in ["../outside", ".git/index", "a//b", "/root", "a\\b", "a:b"] {
            let mut bad = m.clone();
            bad.changes[0].path = path.into();
            assert!(validate_manifest(&bad, &check).is_err());
        }
        let mut bad = m.clone();
        bad.changes[1].path = bad.changes[0].path.clone();
        assert!(validate_manifest(&bad, &check).is_err());
        bad = m.clone();
        bad.changes[0].path = "x".repeat(4097);
        assert!(validate_manifest(&bad, &check).is_err());
        assert_eq!(dry(&m, &images).change_count, 4);
    }
    #[test]
    fn review_codec_original_check_interrupts_hash_encode_decode_and_emit_without_retry() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = publish(&m, &images, &blobs);
        let calls = Cell::new(0);
        let stopped = || {
            calls.set(calls.get() + 1);
            if calls.get() >= 3 {
                Err(Error::InvalidState("stopped".into()))
            } else {
                Ok(())
            }
        };
        // Stop inside serde's writer, not just before hashing. Its permanent
        // non-Interrupted error must not be retried by write_all.
        assert!(manifest_digest(&m, &stopped).is_err());
        assert!(calls.get() <= 4);
        let emitted = Cell::new(0);
        assert!(encode(
            &m,
            |p| images.get(p).map(Vec::as_slice),
            &stopped,
            &mut |_, _, _| {
                emitted.set(1);
                Ok(())
            }
        )
        .is_err());
        assert_eq!(emitted.get(), 0);
        assert!(decode(&d, &blobs, &stopped).is_err());
        let reads = Cell::new(0);
        let stop_during_read = || {
            reads.set(reads.get() + 1);
            if reads.get() >= 8 {
                Err(Error::InvalidState("original read budget expired".into()))
            } else {
                Ok(())
            }
        };
        assert!(decode(&d, &blobs, &stop_during_read).is_err());
        assert_eq!(reads.get(), 8);
        let mut emitted = 0;
        assert!(encode(
            &m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |_, _, _| {
                emitted += 1;
                Err(Error::Persistence("lost emit ACK".into()))
            }
        )
        .is_err());
        assert_eq!(emitted, 1);
        assert_eq!(dry(&m, &images), d);
    }
    #[test]
    fn review_codec_range_substitution_is_not_accepted_as_original_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let (m, images) = fixture();
        let d = publish(&m, &images, &blobs);
        let mut decoded = decode(&d, &blobs, &check).unwrap();
        decoded.xattr_ranges.swap(1, 3); // Same exact image, different authenticated position.
        assert!(read_xattrs(&d, &decoded, 1, &blobs, &check).is_err());
    }
    #[test]
    fn review_codec_real_encrypted_xattr_stream_crosses_chunk_and_image_boundaries() {
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let value = vec![0xfe; 1024 * 1024];
        let (raw, summary) = image(&[
            (b"a", &value),
            (b"b", &value),
            (b"c", &value),
            (b"d", &value),
        ]);
        let mut m = manifest();
        let mut images = BTreeMap::new();
        for i in 0..5 {
            let p = format!("file-{i}");
            m.changes.push(change(
                &m,
                &p,
                i,
                Some((fp(b"old", false), summary.clone())),
                None,
            ));
            images.insert(p, raw.clone());
        }
        totals(&mut m);
        let d = publish(&m, &images, &blobs);
        assert_eq!(d.xattrs.chunks.len(), 2);
        let decoded = decode(&d, &blobs, &check).unwrap();
        assert_eq!(decoded.manifest, m);
        let (offset, length) = decoded.xattr_ranges[3].unwrap();
        assert!(offset < CHUNK_BYTES as u64 && offset + length > CHUNK_BYTES as u64);
        assert_eq!(
            read_xattrs(&d, &decoded, 3, &blobs, &check)
                .unwrap()
                .unwrap(),
            raw
        );
    }
    #[test]
    fn review_codec_secret_across_planned_xattr_chunk_boundary_prevents_every_emit() {
        let value = vec![0xfe; 1024 * 1024];
        let (raw, summary) = image(&[
            (b"a", &value),
            (b"b", &value),
            (b"c", &value),
            (b"d", &value),
        ]);
        let mut m = manifest();
        let mut images = BTreeMap::new();
        for i in 0..4 {
            let p = format!("file-{i}");
            m.changes.push(change(
                &m,
                &p,
                i,
                Some((fp(b"old", false), summary.clone())),
                None,
            ));
            images.insert(p, raw.clone());
        }
        let relative = CHUNK_BYTES - raw.len() * 3;
        let token = [b"sk-proj-".as_slice(), b"ABCDEFGHIJKLMNOPQRSTUVWXYZ123456"].concat();
        let start = relative - 10;
        let bytes = images.get_mut("file-3").unwrap();
        // Last attribute payload spans this boundary; no framing bytes are overwritten.
        assert!(start > bytes.len() - value.len());
        bytes[start..start + token.len()].copy_from_slice(&token);
        m.changes[3]
            .before
            .as_mut()
            .unwrap()
            .caller_accessible_xattrs
            .sha256 = hash(bytes, &check).unwrap();
        totals(&mut m);
        let mut emits = 0;
        assert!(encode(
            &m,
            |p| images.get(p).map(Vec::as_slice),
            &check,
            &mut |_, _, _| {
                emits += 1;
                Ok(())
            }
        )
        .is_err());
        assert_eq!(emits, 0);
    }
    #[test]
    fn review_codec_complete_candidate_metadata_shape_100k_paths_pages_and_row_bound() {
        // Real encrypted metadata roundtrip, not256MiB/4GiB file materialization.
        let temp = tempfile::tempdir().unwrap();
        let blobs = store(&temp);
        let mut m = manifest();
        let (empty, summary) = image(&[]);
        let content = fp(b"", false);
        let extra = MAX_PATH_BYTES - MAX_CHANGES * 167;
        for i in 0..MAX_CHANGES {
            let path = format!("{i:06}-{}", "x".repeat(160 + usize::from(i < extra)));
            let (before, after) = if i < SIDE_FILES {
                (Some((content.clone(), summary.clone())), None)
            } else {
                (None, Some(content.clone()))
            };
            m.changes.push(change(&m, &path, i, before, after));
        }
        totals(&mut m);
        assert_eq!(
            m.changes.iter().map(|c| c.path.len()).sum::<usize>(),
            MAX_PATH_BYTES
        );
        let mut max_emitted = 0;
        let d = encode(
            &m,
            |p| {
                if p[..6].parse::<usize>().unwrap() < SIDE_FILES {
                    Some(empty.as_slice())
                } else {
                    None
                }
            },
            &check,
            &mut |_, bytes, expected| {
                max_emitted = max_emitted.max(bytes.len());
                assert_eq!(&blobs.put(bytes).unwrap(), expected);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(d.change_count, MAX_CHANGES);
        assert_eq!(MAX_PAGES, 782);
        assert_eq!(
            d.directory_length,
            (12 + 782 * DIRECTORY_ENTRY_BYTES) as u64
        );
        assert!(d.metadata.chunks.len() > 1 && d.metadata.chunks.len() <= 5);
        assert!(max_emitted <= CHUNK_BYTES);
        assert!(d.metadata.bytes <= (DIRECTORY_BYTES + MAX_PATH_BYTES + MAX_CHANGES * 512) as u64);
        let sample = &m.changes[0];
        assert!(
            row(sample, Some((0, empty.len() as u64))).unwrap().len() - sample.path.len()
                <= ROW_OVERHEAD
        );
        let dir = range(
            &d.metadata,
            d.directory_offset,
            d.directory_length as usize,
            DIRECTORY_BYTES,
            &blobs,
            &check,
        )
        .unwrap();
        let pages = parse_directory(&dir, &d).unwrap();
        assert!(pages.iter().any(|p| p.offset / CHUNK_BYTES as u64
            != (p.offset + p.length as u64 - 1) / CHUNK_BYTES as u64));
        assert_eq!(decode(&d, &blobs, &check).unwrap().manifest, m);
    }
    #[test]
    fn review_codec_current_candidate_bounds_do_not_admit_generic_snapshot_limits() {
        let (mut m, _) = fixture();
        m.changes[0].after.as_mut().unwrap().bytes = FILE_BYTES + 1;
        assert!(validate_manifest(&m, &check).is_err());
        let (mut m, _) = fixture();
        m.before_image_bytes = TREE_BYTES + 1;
        assert!(validate_manifest(&m, &check).is_err());
        let (mut m, _) = fixture();
        m.before_xattr_bytes = XATTR_BYTES + 1;
        assert!(validate_manifest(&m, &check).is_err());
    }
}
