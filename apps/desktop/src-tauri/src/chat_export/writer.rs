//! One exclusively created original FD; bounded, uncompressed tar members.
//! The final manifest is the last member, followed only by the tar end blocks.
//! Partial regular files remain available for inspection after every failure.
use codeswitch_orchestrator::{chat_evidence::RawChatEvidence, chat_export::*};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{File, Metadata, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;
pub(super) type Fence<'a> = dyn FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()> + 'a;
const IO_CHUNK: usize = 64 * 1024;
const TAR_BLOCK: usize = 512;
const MEMBER_LIMIT: usize = 16 * 1024 * 1024 + 8;
const INDEX_LIMIT: usize = 64 * 1024;

#[path = "writer_checkpoints.rs"]
mod checkpoints;
#[path = "writer_memory.rs"]
mod memory;

pub(super) struct Destination {
    parent: File,
    parent_path: PathBuf,
    name: String,
    dev: u64,
    ino: u64,
}
impl Destination {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() || path.as_os_str().as_bytes().len() > 4096 {
            return Err("The selected export destination is invalid.".into());
        }
        let parent_path = path
            .parent()
            .ok_or("The output has no parent directory.")?
            .to_path_buf();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| safe_name(s))
            .ok_or("Choose a new, safe export name.")?
            .to_owned();
        if parent_path
            .canonicalize()
            .map_err(|_| "The chosen directory is unavailable.")?
            != parent_path
        {
            return Err("Choose a direct directory without aliases.".into());
        }
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent_path)
            .map_err(|_| "The chosen output directory is unavailable.")?;
        let meta = parent.metadata().map_err(io_error)?;
        let destination = Self {
            parent,
            parent_path,
            name,
            dev: meta.dev(),
            ino: meta.ino(),
        };
        destination.verify()?;
        Ok(destination)
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn audit(&self) -> serde_json::Value {
        json!({"format":2,"container":"uncompressedTar","parentPath":self.parent_path,
            "parentDevice":self.dev,"parentInode":self.ino,"fileName":self.name,"authorityRestorable":false})
    }
    fn verify(&self) -> Result<()> {
        let visible = std::fs::symlink_metadata(&self.parent_path)
            .map_err(|_| "The selected parent directory changed.")?;
        let held = self.parent.metadata().map_err(io_error)?;
        if !visible.is_dir()
            || visible.dev() != self.dev
            || visible.ino() != self.ino
            || held.dev() != self.dev
            || held.ino() != self.ino
        {
            return Err(
                "The selected parent directory changed. Existing output was retained.".into(),
            );
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Descriptor {
    path: String,
    kind: String,
    sha256: String,
    bytes: u64,
}
#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    bytes: u64,
    links: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}
impl From<&Metadata> for FileStamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            bytes: meta.len(),
            links: meta.nlink(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        }
    }
}
struct PreparedManifest {
    stamp: FileStamp,
    seal: ArchiveExportSaveSeal,
}
pub(super) struct BundleWriter {
    destination: Destination,
    file: File,
    file_dev: u64,
    file_ino: u64,
    archive_hash: Sha256,
    index_hash: Sha256,
    index_entries: u64,
    chunks: u64,
    stats: ArchiveExportWriteProgress,
    prepared: Option<PreparedManifest>,
    final_attempted: bool,
    checkpoint_count: u32,
    checkpoint_bytes: u64,
    memory_count: u32,
    memory_bytes: u64,
}
pub(super) struct FinalManifest {
    pub bytes: Vec<u8>,
    pub seal: ArchiveExportSaveSeal,
}
/// Original destination/FD survives every fallible step after exclusive
/// creation. Failure never permits this slot to create another file.
#[derive(Default)]
pub(super) enum RetainedOutput {
    #[default]
    Empty,
    Creating {
        destination: Destination,
        file: Option<File>,
        claimed: bool,
        attempted: bool,
    },
    Ready(Box<BundleWriter>),
}
impl RetainedOutput {
    pub fn retain_destination(&mut self, destination: Destination) -> Result<()> {
        if !matches!(self, Self::Empty) {
            return Err("The original export destination is already retained.".into());
        }
        *self = Self::Creating {
            destination,
            file: None,
            claimed: false,
            attempted: false,
        };
        Ok(())
    }
    pub fn destination(&self) -> Result<&Destination> {
        match self {
            Self::Creating { destination, .. } => Ok(destination),
            _ => Err("The original chosen export destination is unavailable.".into()),
        }
    }
    #[cfg(test)]
    pub fn create(&mut self, destination: Destination, fence: &mut Fence<'_>) -> Result<()> {
        self.create_with_hook(destination, fence, |_| Ok(()))
    }
    pub fn create_selected(&mut self, fence: &mut Fence<'_>) -> Result<()> {
        self.create_selected_with_hook(fence, |_| Ok(()))
    }
    #[cfg(test)]
    fn create_with_hook(
        &mut self,
        destination: Destination,
        fence: &mut Fence<'_>,
        after_create: impl FnOnce(&File) -> Result<()>,
    ) -> Result<()> {
        self.retain_destination(destination)?;
        self.create_selected_with_hook(fence, after_create)
    }
    fn create_selected_with_hook(
        &mut self,
        fence: &mut Fence<'_>,
        after_create: impl FnOnce(&File) -> Result<()>,
    ) -> Result<()> {
        let Self::Creating { claimed, .. } = self else {
            return Err("The original export destination is unavailable.".into());
        };
        if *claimed {
            return Err("The original export creation is already spent.".into());
        }
        *claimed = true;
        let mut after_create = Some(after_create);
        fence(&mut || {
            let Self::Creating {
                destination,
                file,
                attempted,
                ..
            } = self
            else {
                return Err("The original output owner changed.".into());
            };
            destination.verify()?;
            if *attempted {
                return Err("The original export creation was already attempted.".into());
            }
            *attempted = true;
            *file = Some(new_file(&destination.parent, &destination.name)?);
            // Store original FD before test hook, sync, metadata or validation.
            // Panic and every later error leave it in the retained caller slot.
            after_create
                .take()
                .ok_or("The original export creation was repeated.")?(
                file.as_ref()
                    .ok_or("The original export FD is unavailable.")?,
            )?;
            destination.parent.sync_all().map_err(io_error)?;
            Ok(())
        })?;
        let meta = match self {
            Self::Creating {
                file: Some(file), ..
            } => file.metadata().map_err(io_error)?,
            _ => return Err("The export file was not opened.".into()),
        };
        let original = std::mem::take(self);
        let Self::Creating {
            destination,
            file: Some(file),
            ..
        } = original
        else {
            unreachable!("retained original checked above");
        };
        *self = Self::Ready(Box::new(BundleWriter {
            destination,
            file,
            file_dev: meta.dev(),
            file_ino: meta.ino(),
            archive_hash: Sha256::new(),
            index_hash: Sha256::new(),
            index_entries: 0,
            chunks: 0,
            stats: ArchiveExportWriteProgress::default(),
            prepared: None,
            final_attempted: false,
            checkpoint_count: 0,
            checkpoint_bytes: 0,
            memory_count: 0,
            memory_bytes: 0,
        }));
        self.writer()?.verify_file()?;
        Ok(())
    }
    pub fn writer(&mut self) -> Result<&mut BundleWriter> {
        match self {
            Self::Ready(writer) => Ok(writer),
            _ => Err("The original export writer is unavailable.".into()),
        }
    }
    pub fn progress(&self) -> ArchiveExportWriteProgress {
        match self {
            Self::Ready(writer) => writer.progress(),
            _ => ArchiveExportWriteProgress::default(),
        }
    }
    pub fn observation(&self) -> (bool, bool, u64) {
        match self {
            Self::Empty => (false, false, 0),
            Self::Creating { file, .. } => (true, file.is_some(), 0),
            Self::Ready(writer) => (true, true, writer.progress().written_bytes),
        }
    }
}
impl BundleWriter {
    #[cfg(test)]
    pub fn create(destination: Destination, fence: &mut Fence<'_>) -> Result<Self> {
        Self::create_with_hook(destination, fence, |_| Ok(()))
    }
    #[cfg(test)]
    fn create_with_hook(
        destination: Destination,
        fence: &mut Fence<'_>,
        after_create: impl FnOnce(&File) -> Result<()>,
    ) -> Result<Self> {
        let mut retained = RetainedOutput::default();
        retained.create_with_hook(destination, fence, after_create)?;
        match retained {
            RetainedOutput::Ready(writer) => Ok(*writer),
            _ => Err("The original export writer is unavailable.".into()),
        }
    }
    pub fn progress(&self) -> ArchiveExportWriteProgress {
        self.stats
    }
    fn verify_file(&self) -> Result<Metadata> {
        self.destination.verify()?;
        let held = self.file.metadata().map_err(io_error)?;
        let visible = open_at(
            &self.destination.parent,
            &self.destination.name,
            libc::O_RDONLY,
        )?
        .metadata()
        .map_err(io_error)?;
        if !held.is_file()
            || !visible.is_file()
            || held.nlink() != 1
            || visible.nlink() != 1
            || held.dev() != self.file_dev
            || held.ino() != self.file_ino
            || visible.dev() != self.file_dev
            || visible.ino() != self.file_ino
            || held.len() != self.stats.written_bytes
        {
            return Err("The original export file changed. Partial output was retained.".into());
        }
        Ok(held)
    }
    fn write_bytes(&mut self, bytes: &[u8], fence: &mut Fence<'_>) -> Result<()> {
        for chunk in bytes.chunks(IO_CHUNK) {
            fence(&mut || {
                self.verify_file()?;
                let (written, error) =
                    match crate::native_export_save::write_bytes(&mut self.file, chunk) {
                        Ok(n) => (n, None),
                        Err((n, e)) => (n, Some(e)),
                    };
                self.archive_hash.update(&chunk[..written]);
                self.stats.written_bytes = add(self.stats.written_bytes, written as u64)?;
                if error.is_some() {
                    return Err("Export writing stopped. Partial output was retained.".into());
                }
                self.verify_file()?;
                Ok(())
            })?;
        }
        Ok(())
    }
    fn write_member(
        &mut self,
        name: &str,
        kind: &str,
        bytes: &[u8],
        fence: &mut Fence<'_>,
    ) -> Result<Descriptor> {
        if !safe_name(name) || name.len() > 100 || bytes.len() > MEMBER_LIMIT {
            return Err("The export member exceeds its bounded contract.".into());
        }
        let header = member_header(name, bytes.len() as u64)?;
        self.write_bytes(&header, fence)?;
        self.write_bytes(bytes, fence)?;
        let padding = (TAR_BLOCK - bytes.len() % TAR_BLOCK) % TAR_BLOCK;
        self.write_bytes(&[0; TAR_BLOCK][..padding], fence)?;
        Ok(Descriptor {
            path: name.into(),
            kind: kind.into(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            bytes: bytes.len() as u64,
        })
    }
    pub fn write_chunk(&mut self, chunk: &ArchiveExportChunk, fence: &mut Fence<'_>) -> Result<()> {
        if self.prepared.is_some() || self.final_attempted {
            return Err("The final export was already prepared.".into());
        }
        self.verify_file()?;
        if !chunk.memory.is_empty() {
            if !chunk.rows.is_empty() || !chunk.checkpoints.is_empty() {
                return Err("Export source kinds were mixed.".into());
            }
            return self.write_memory_rows(&chunk.memory, fence);
        }
        if !chunk.checkpoints.is_empty() {
            if !chunk.rows.is_empty() {
                return Err("Export source kinds cannot share a chunk.".into());
            }
            return self.write_checkpoint_rows(&chunk.checkpoints, fence);
        }
        if chunk.rows.is_empty() {
            return Ok(());
        }
        if chunk.rows.len() > 8 {
            return Err("The source chunk exceeded its bounded contract.".into());
        }
        self.chunks = add(self.chunks, 1)?;
        let suffix = format!("{:016}", self.chunks);
        let events_name = format!("events-{suffix}.jsonl");
        let mut events = Vec::new();
        let mut objects = Vec::new();
        let mut descriptors = Vec::new(); // At most 8 raw members + 2 JSONL members.
        for (i, row) in chunk.rows.iter().enumerate() {
            let offset = events.len();
            append_bounded(&mut events, &row.normalized, MEMBER_LIMIT)?;
            append_bounded(&mut events, b"\n", MEMBER_LIMIT)?;
            let raw_metadata = match &row.source {
                ArchiveExportSource::Ordinary(event) => Some(&event.raw),
                ArchiveExportSource::Native { .. } => None,
            };
            let raw_file = match (raw_metadata, &row.raw) {
                (Some(RawChatEvidence::Captured { blob, .. }), Some(bytes)) => {
                    if blob.size != bytes.len() as u64
                        || blob.hash != format!("{:x}", Sha256::digest(bytes))
                    {
                        return Err("The retained original raw bytes changed.".into());
                    }
                    let descriptor = self.write_member(
                        &format!("raw-{suffix}-{i:02}.json"),
                        "retainedRaw",
                        bytes,
                        fence,
                    )?;
                    self.stats.retained_blob_files = add(self.stats.retained_blob_files, 1)?;
                    descriptors.push(descriptor.clone());
                    Some(descriptor)
                }
                (Some(RawChatEvidence::Captured { .. }), None) | (_, Some(_)) => {
                    return Err("The retained raw evidence contract changed.".into())
                }
                _ => None,
            };
            let mut normalized_hash = Sha256::new();
            normalized_hash.update(&row.normalized);
            normalized_hash.update(b"\n");
            let normalized = json!({"path":events_name,"offset":offset,"bytes":row.normalized.len()+1,"sha256":format!("{:x}",normalized_hash.finalize())});
            let object = match &row.source {
                ArchiveExportSource::Ordinary(event) => {
                    json!({"format":"codeswitchos.ordinary-history.object.v1","sourceSequence":row.sequence,
                    "projectId":event.identity.project_id,"conversationId":event.identity.conversation_id,
                    "commandId":event.command_id,"eventId":event.event_id,
                    "normalized":normalized,"raw":event.raw,"retainedRawFile":raw_file,"executionAvailable":false})
                }
                ArchiveExportSource::Native {
                    domain,
                    project_id,
                    event_id,
                    original_request_id,
                    source_digest,
                    affected_objects,
                    omissions,
                } => {
                    json!({"format":"codeswitchos.project-evidence.object.v1","sourceSequence":row.sequence,
                        "domain":domain,"projectId":project_id,"eventId":event_id,"originalRequestId":original_request_id,
                        "sourceDigest":source_digest,"affectedObjects":affected_objects,"omissions":omissions,
                        "normalized":normalized,"retainedRawFile":null,"executionAvailable":false})
                }
            };
            let mut bytes = serde_json::to_vec(&object).map_err(io_error)?;
            bytes.push(b'\n');
            if bytes.len() > INDEX_LIMIT {
                return Err("The event manifest exceeds its bounded contract.".into());
            }
            append_bounded(&mut objects, &bytes, MEMBER_LIMIT)?;
        }
        descriptors.push(self.write_member(&events_name, "normalizedEvents", &events, fence)?);
        self.stats.part_count = add(self.stats.part_count, 1)?;
        descriptors.push(self.write_member(
            &format!("objects-{suffix}.jsonl"),
            "eventManifest",
            &objects,
            fence,
        )?);
        self.stats.part_count = add(self.stats.part_count, 1)?;
        let mut index = Vec::new();
        for descriptor in &descriptors {
            let mut line = serde_json::to_vec(descriptor).map_err(io_error)?;
            line.push(b'\n');
            append_bounded(&mut index, &line, INDEX_LIMIT)?;
        }
        self.write_member(&format!("index-{suffix}.jsonl"), "partIndex", &index, fence)?;
        self.index_hash.update(&index);
        self.index_entries = add(self.index_entries, descriptors.len() as u64)?;
        fence(&mut || {
            self.file.sync_all().map_err(io_error)?;
            self.verify_file()?;
            Ok(())
        })?;
        Ok(())
    }
    fn verify_prefix(&self, fence: &mut Fence<'_>) -> Result<FileStamp> {
        let before = FileStamp::from(&self.verify_file()?);
        let mut hash = Sha256::new();
        let mut offset = 0u64;
        let mut buffer = [0; IO_CHUNK];
        while offset < self.stats.written_bytes {
            let limit = usize::try_from((self.stats.written_bytes - offset).min(IO_CHUNK as u64))
                .map_err(io_error)?;
            let mut count = 0;
            fence(&mut || {
                self.verify_file()?;
                count = self
                    .file
                    .read_at(&mut buffer[..limit], offset)
                    .map_err(io_error)?;
                Ok(())
            })?;
            if count == 0 {
                return Err("The original archive was truncated.".into());
            }
            hash.update(&buffer[..count]);
            offset = add(offset, count as u64)?;
        }
        let after = FileStamp::from(&self.verify_file()?);
        if before != after || hash.finalize() != self.archive_hash.clone().finalize() {
            return Err(
                "Original archive bytes changed during verification. Partial output was retained."
                    .into(),
            );
        }
        Ok(after)
    }
    pub fn prepare_manifest(
        &mut self,
        operation: uuid::Uuid,
        selection: &ArchiveExportPreviewSeal,
        fence: &mut Fence<'_>,
    ) -> Result<FinalManifest> {
        if self.prepared.is_some() || self.final_attempted {
            return Err("The final export was already prepared.".into());
        }
        if self.index_entries != add(self.stats.part_count, self.stats.retained_blob_files)? {
            return Err("The export index count changed.".into());
        }
        fence(&mut || {
            self.file.sync_all().map_err(io_error)?;
            Ok(())
        })?;
        let stamp = self.verify_prefix(fence)?;
        self.verify_checkpoint_selection(selection)?;
        self.verify_memory_selection(selection)?;
        let (format,scope)=match selection.format.as_str() {
            "codeswitchos.ordinary-history.v1" => ("codeswitchos.ordinary-history.tar.v1","canonical ordinary chat, including recovered journal snapshots"),
            "codeswitchos.project-evidence.v2" => ("codeswitchos.project-evidence.tar.v2","selected canonical chat and native observations; exact domain coverage and omissions are frozen in selection"),
            "codeswitchos.project-evidence.v3" => ("codeswitchos.project-evidence.tar.v3","selected canonical chat, native observations and user-staged learning proposals; original domain coverage and omissions are frozen in selection"),
            "codeswitchos.project-evidence.v5" => ("codeswitchos.project-evidence.tar.v5","canonical event evidence plus exact selected active learning and historical controls; no complete memory catalogue or execution authority"),
            "codeswitchos.project-evidence.v4" => ("codeswitchos.project-evidence.tar.v4","canonical event evidence plus only explicitly selected continuation checkpoints; no project-wide checkpoint completeness or authenticated active-memory selection is asserted"),
            _ => return Err("Unsupported original export format.".into()),
        };
        let bytes = serde_json::to_vec_pretty(&json!({"format":format,
            "operationId":operation,"selection":selection,
            "partsIndexes":{"pattern":"index-*.jsonl","order":"ascending zero-padded chunk number","count":self.chunks,
                "entries":self.index_entries,"sha256OfConcatenatedIndexBytes":format!("{:x}",self.index_hash.clone().finalize())},
            "archivePrefix":{"bytes":self.stats.written_bytes,"sha256":format!("{:x}",self.archive_hash.clone().finalize())},
            "normalizedAndObjectParts":self.stats.part_count,"retainedRawFiles":self.stats.retained_blob_files,
            "rawFilesMayRepeatReferences":true,"scope":scope,
            "executionAvailable":false})).map_err(io_error)?;
        if bytes.is_empty() || bytes.len() > INDEX_LIMIT {
            return Err("The final export manifest exceeds its bounded contract.".into());
        }
        // Manifest digest/size cover its member payload. Archive bytes include
        // every header, payload, alignment byte, and the two final zero blocks.
        let final_bytes = add(
            add(self.stats.written_bytes, member_size(bytes.len() as u64)?)?,
            (TAR_BLOCK * 2) as u64,
        )?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let seal = ArchiveExportSaveSeal {
            preview_digest: selection.preview_digest.clone(),
            manifest_sha256: digest,
            manifest_bytes: bytes.len() as u64,
            part_count: self.stats.part_count,
            retained_blob_files: self.stats.retained_blob_files,
            written_bytes: final_bytes,
            file_name: self.destination.name.clone(),
        };
        self.prepared = Some(PreparedManifest {
            stamp,
            seal: seal.clone(),
        });
        Ok(FinalManifest { bytes, seal })
    }
    /// Called once under the coordinator's short final effect fence. Do not
    /// acquire Store here; the plain fence only preserves bounded IO/FD checks.
    pub fn write_final_manifest(&mut self, manifest: &FinalManifest) -> Result<()> {
        self.write_final_manifest_with_hook(manifest, |_, _| Ok(()))
    }
    fn write_final_manifest_with_hook(
        &mut self,
        manifest: &FinalManifest,
        after_write: impl FnOnce(&File, u64) -> Result<()>,
    ) -> Result<()> {
        if self.final_attempted {
            return Err("The original final export effect cannot be replayed.".into());
        }
        self.final_attempted = true;
        let prepared = self
            .prepared
            .take()
            .ok_or("The exact final export was not prepared.")?;
        if FileStamp::from(&self.verify_file()?) != prepared.stamp
            || prepared.seal.manifest_sha256 != format!("{:x}", Sha256::digest(&manifest.bytes))
            || manifest.seal != prepared.seal
            || manifest.seal.manifest_bytes != manifest.bytes.len() as u64
        {
            return Err("The final manifest differs from its original prepared selection.".into());
        }
        let mut plain = |effect: &mut dyn FnMut() -> Result<()>| effect();
        self.write_member(
            "manifest.json",
            "finalManifest",
            &manifest.bytes,
            &mut plain,
        )?;
        self.write_bytes(&[0; TAR_BLOCK * 2], &mut plain)?;
        if self.stats.written_bytes != prepared.seal.written_bytes {
            return Err("The final archive byte count changed.".into());
        }
        after_write(&self.file, prepared.stamp.bytes)?;
        self.file.sync_all().map_err(io_error)?;
        self.destination.parent.sync_all().map_err(io_error)?;
        self.verify_final_region(manifest, prepared.stamp.bytes)?;
        Ok(())
    }
    fn verify_final_region(&self, manifest: &FinalManifest, offset: u64) -> Result<()> {
        // Independently read only the bounded final region under the existing
        // Store fence. Do not rehash the complete historical archive here.
        let before = FileStamp::from(&self.verify_file()?);
        let mut expected = Vec::with_capacity(INDEX_LIMIT + TAR_BLOCK * 3);
        expected.extend_from_slice(&member_header(
            "manifest.json",
            manifest.bytes.len() as u64,
        )?);
        expected.extend_from_slice(&manifest.bytes);
        let padding = (TAR_BLOCK - manifest.bytes.len() % TAR_BLOCK) % TAR_BLOCK;
        expected.extend_from_slice(&[0; TAR_BLOCK][..padding]);
        expected.extend_from_slice(&[0; TAR_BLOCK * 2]);
        if expected.len() > INDEX_LIMIT + TAR_BLOCK * 3
            || add(offset, expected.len() as u64)? != self.stats.written_bytes
        {
            return Err("The final archive region exceeded its prepared bound.".into());
        }
        let mut actual = [0; IO_CHUNK];
        let mut read_offset = offset;
        for chunk in expected.chunks(IO_CHUNK) {
            let mut read = 0;
            while read < chunk.len() {
                let count = self
                    .file
                    .read_at(
                        &mut actual[read..chunk.len()],
                        add(read_offset, read as u64)?,
                    )
                    .map_err(io_error)?;
                if count == 0 {
                    return Err("The final archive region was truncated.".into());
                }
                read += count;
            }
            if &actual[..chunk.len()] != chunk {
                return Err("The final archive bytes differ from the durable manifest intent. Partial output was retained.".into());
            }
            read_offset = add(read_offset, chunk.len() as u64)?;
        }
        if FileStamp::from(&self.verify_file()?) != before {
            return Err(
                "The archive changed during final read-back. Partial output was retained.".into(),
            );
        }
        Ok(())
    }
}
fn member_header(name: &str, bytes: u64) -> Result<[u8; TAR_BLOCK]> {
    // Use the upstream tar header implementation only; no Builder destructor can
    // append end blocks after cancellation or outside a native lifecycle fence.
    let mut header = tar::Header::new_ustar();
    header.set_path(name).map_err(io_error)?;
    header.set_size(bytes);
    header.set_mode(0o600);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    Ok(*header.as_bytes())
}
fn member_size(bytes: u64) -> Result<u64> {
    add(
        TAR_BLOCK as u64,
        add(
            bytes,
            (TAR_BLOCK as u64 - bytes % TAR_BLOCK as u64) % TAR_BLOCK as u64,
        )?,
    )
}
fn append_bounded(target: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit.saturating_sub(target.len()) {
        return Err("The export member exceeds its bounded contract.".into());
    }
    target.extend_from_slice(bytes);
    Ok(())
}
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 256
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}
fn c_name(name: &str) -> Result<CString> {
    if !safe_name(name) {
        return Err("The export file name is invalid.".into());
    }
    CString::new(name).map_err(io_error)
}
fn new_file(parent: &File, name: &str) -> Result<File> {
    let name = c_name(name)?;
    // SAFETY: original directory FD, one validated basename, atomic exclusive
    // creation and returned original file descriptor; never follow a link.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err("The new export file could not be created exclusively. Choose a new name; existing output was retained.".into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn open_at(parent: &File, name: &str, flags: i32) -> Result<File> {
    let name = c_name(name)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err("The original export file or directory is unavailable.".into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn add(value: u64, amount: u64) -> Result<u64> {
    value
        .checked_add(amount)
        .ok_or("The export byte counter exhausted.".into())
}
fn io_error(_: impl std::fmt::Display) -> String {
    "The export file operation could not be verified. Existing partial output was retained.".into()
}
#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::{
        chat_evidence::*, execution::CoreSession, service::CoordinatorService, Actor, Command,
        Operation, Provider,
    };
    use codeswitch_storage::{BlobStore, Store};
    use uuid::Uuid;
    fn plain(effect: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        effect()
    }
    fn target(dir: &tempfile::TempDir, name: &str) -> PathBuf {
        dir.path().canonicalize().unwrap().join(name)
    }
    struct Fixture {
        _dir: tempfile::TempDir,
        service: CoordinatorService,
        session: CoreSession,
        blobs: BlobStore,
        project: Uuid,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            std::fs::create_dir(&root).unwrap();
            let service = CoordinatorService::new(
                Store::open(dir.path().join("store.db"), &[76; 32]).unwrap(),
            );
            let session = service.begin_execution_lifecycle().unwrap();
            let state = service
                .execute(Command {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    actor: Actor::User,
                    operation: Operation::CreateProject {
                        name: "Writer fixture".into(),
                        root_path: root.to_string_lossy().into(),
                    },
                })
                .unwrap();
            let project = state.project.unwrap().id.parse().unwrap();
            let blobs = BlobStore::open(dir.path().join("blobs"), &[76; 32]).unwrap();
            Self {
                _dir: dir,
                service,
                session,
                blobs,
                project,
            }
        }
        fn append(&self) {
            self.service.append_chat_evidence(&self.session,&self.blobs,&AppendChatEvidence{command_id:Uuid::new_v4(),expected_revision:0,identity:ChatEvidenceIdentity{project_id:self.project,conversation_id:Uuid::new_v4(),turn_id:Uuid::new_v4(),originating_request_id:Uuid::new_v4(),run_id:None,provider:Provider::Codex,native_session_id:None,account_binding:None,runtime_version:None,runtime_fingerprint:None,requested_model:None,effective_model:None,requested_effort:None,effective_effort:None,admission_id:None},observations:vec![ChatObservationInput{event_id:Uuid::new_v4(),source_event_id:None,data:ChatEvidenceData::UserMessage{text:"Original portable history".into()},normalized_pre_redacted:false,raw:RawChatEvidenceInput::Captured{value:json!({"event":"fixture","authorization":"Bearer abcdef1234567890"}),pre_redacted:false}}]}).unwrap();
        }
        fn save(&self) -> (ArchiveExportWork, ArchiveExportPreviewSeal) {
            let p = self
                .service
                .prepare_chat_export_preview(
                    &self.session,
                    &ArchiveExportPreviewRequest {
                        request_id: Uuid::new_v4(),
                        expected_revision: 0,
                        project_id: self.project,
                        expected_lifecycle_generation: 0,
                    },
                )
                .unwrap();
            let work = p.work.unwrap();
            let ready = loop {
                let chunk = self
                    .service
                    .read_chat_export_chunk(&self.session, &self.blobs, &work)
                    .unwrap();
                let done = chunk.final_chunk;
                let r = self
                    .service
                    .acknowledge_chat_export_chunk(
                        &self.session,
                        &work,
                        chunk,
                        ArchiveExportWriteProgress::default(),
                    )
                    .unwrap();
                if done {
                    break r;
                }
            };
            let ArchiveExportPhase::Ready { seal } = ready.state else {
                panic!()
            };
            let save = self
                .service
                .prepare_chat_export_save(
                    &self.session,
                    &ArchiveExportSaveRequest {
                        request_id: Uuid::new_v4(),
                        expected_revision: 0,
                        project_id: self.project,
                        expected_lifecycle_generation: 0,
                        preview_operation_id: ready.operation_id,
                        expected_preview_revision: ready.control_revision,
                        preview_digest: seal.preview_digest.clone(),
                    },
                )
                .unwrap();
            (save.work.unwrap(), *seal)
        }
    }
    use std::{collections::BTreeMap, io::Read};
    fn members(path: &Path) -> Vec<(String, Vec<u8>)> {
        let mut archive = tar::Archive::new(File::open(path).unwrap());
        archive
            .entries()
            .unwrap()
            .map(|entry| {
                let mut entry = entry.unwrap();
                assert!(entry.header().entry_type().is_file());
                assert_eq!(entry.header().mode().unwrap(), 0o600);
                let name = entry.path().unwrap().to_str().unwrap().to_owned();
                let mut bytes = vec![];
                entry.read_to_end(&mut bytes).unwrap();
                (name, bytes)
            })
            .collect()
    }
    #[test]
    fn exclusive_archive_refuses_existing_file_directory_and_symlink_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let file = target(&dir, "existing.tar");
        std::fs::write(&file, b"keep").unwrap();
        assert!(BundleWriter::create(Destination::open(&file).unwrap(), &mut plain).is_err());
        let folder = target(&dir, "folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(BundleWriter::create(Destination::open(&folder).unwrap(), &mut plain).is_err());
        let link = target(&dir, "link.tar");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(BundleWriter::create(Destination::open(&link).unwrap(), &mut plain).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    }
    #[test]
    fn replacement_after_exclusive_create_never_becomes_the_output_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "history.tar");
        let moved = target(&dir, "original-partial.tar");
        let result = BundleWriter::create_with_hook(
            Destination::open(&path).unwrap(),
            &mut plain,
            |original| {
                assert_eq!(original.metadata().unwrap().len(), 0);
                std::fs::rename(&path, &moved).unwrap();
                std::fs::write(&path, b"existing replacement must stay unchanged").unwrap();
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"existing replacement must stay unchanged"
        );
        assert_eq!(std::fs::metadata(moved).unwrap().len(), 0);
    }
    #[test]
    fn bounded_writes_stop_at_fence_and_keep_truthful_partial_archive_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "partial.tar");
        let mut output =
            BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
        let mut calls = 0;
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
            calls += 1;
            if calls == 3 {
                Err("cancelled".into())
            } else {
                effect()
            }
        };
        assert!(output
            .write_member(
                "events.jsonl",
                "normalizedEvents",
                &vec![b'x'; IO_CHUNK * 3],
                &mut fence
            )
            .is_err());
        assert_eq!(output.stats.written_bytes, (TAR_BLOCK + IO_CHUNK) as u64);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            output.stats.written_bytes
        );
        let after_stop = std::fs::read(&path).unwrap();
        drop(output); // No archive Builder/Drop appends headers or end blocks.
        assert_eq!(std::fs::read(path).unwrap(), after_stop);
    }
    #[test]
    fn path_replacement_between_bounded_writes_preserves_the_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "history.tar");
        let moved = target(&dir, "original-partial.tar");
        let mut output =
            BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
        let mut calls = 0;
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
            calls += 1;
            if calls == 2 {
                std::fs::rename(&path, &moved).unwrap();
                std::fs::write(&path, b"keep existing content").unwrap();
            }
            effect()
        };
        assert!(output
            .write_member("events.jsonl", "normalizedEvents", b"{}\n", &mut fence)
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep existing content");
        assert_eq!(std::fs::metadata(moved).unwrap().len(), TAR_BLOCK as u64);
        assert_eq!(output.stats.written_bytes, TAR_BLOCK as u64);
    }
    #[test]
    fn member_streaming_has_no_aggregate_24mib_export_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "large.tar");
        let mut output =
            BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
        let bytes = vec![b'x'; 1024 * 1024];
        for n in 0..25 {
            output
                .write_member(
                    &format!("events-{n:016}.jsonl"),
                    "normalizedEvents",
                    &bytes,
                    &mut plain,
                )
                .unwrap();
        }
        assert_eq!(
            output.stats.written_bytes,
            25 * member_size(bytes.len() as u64).unwrap()
        );
        assert!(output.stats.written_bytes > 24 * 1024 * 1024);
        assert_eq!(
            std::fs::metadata(path).unwrap().len(),
            output.stats.written_bytes
        );
    }
    #[test]
    fn native_file_rows_write_versioned_objects_with_exact_original_identity() {
        use codeswitch_orchestrator::file_operations::*;
        let f = Fixture::new();
        f.append();
        let request = FileEntryRequest {
            project_id: f.project,
            original_project_revision: f.service.snapshot().unwrap().revision,
            requested_binding: Some(
                f.service
                    .resolve_working_copy(&f.session, f.project, "original")
                    .unwrap()
                    .binding,
            ),
            command_id: Uuid::new_v4(),
            operation: FileEntryOperation::CreateFile {
                path: "export-source.txt".into(),
            },
        };
        f.service
            .perform_file_entry(&f.session, &request, |root| {
                std::fs::write(
                    root.join("export-source.txt"),
                    "Private file contents are not part of this export.",
                )
                .unwrap();
                FileEntryOutcome::Completed(FileEntryChange {
                    project_id: f.project,
                    command_id: request.command_id,
                    path: "export-source.txt".into(),
                    destination: None,
                })
            })
            .unwrap();
        let (work, selection) = f.save();
        assert_eq!(selection.format, "codeswitchos.project-evidence.v3");
        assert_eq!(selection.totals.events, 4);
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "native-evidence.tar");
        let destination = Destination::open(&path).unwrap();
        f.service
            .select_chat_export_destination(
                &f.session,
                &work,
                destination.name(),
                destination.audit(),
            )
            .unwrap();
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
            let _guard = f
                .service
                .lock_chat_export_effect(&f.session, &work)
                .map_err(|e| e.to_string())?;
            effect()
        };
        let mut output = BundleWriter::create(destination, &mut fence).unwrap();
        loop {
            let chunk = f
                .service
                .read_chat_export_chunk(&f.session, &f.blobs, &work)
                .unwrap();
            let done = chunk.final_chunk;
            output.write_chunk(&chunk, &mut fence).unwrap();
            f.service
                .acknowledge_chat_export_chunk(&f.session, &work, chunk, output.progress())
                .unwrap();
            if done {
                break;
            }
        }
        assert_eq!(output.progress().retained_blob_files, 1);
        let manifest = output
            .prepare_manifest(work.operation_id(), &selection, &mut fence)
            .unwrap();
        f.service
            .seal_chat_export(&f.session, &work, manifest.seal.clone(), || {
                output
                    .write_final_manifest(&manifest)
                    .map_err(codeswitch_orchestrator::Error::Persistence)
            })
            .unwrap();
        let entries = members(&path);
        assert_eq!(entries.last().unwrap().0, "manifest.json");
        let manifest_json: serde_json::Value = serde_json::from_slice(&manifest.bytes).unwrap();
        assert_eq!(
            manifest_json["format"],
            "codeswitchos.project-evidence.tar.v3"
        );
        let objects: Vec<serde_json::Value> = entries
            .iter()
            .filter(|(name, _)| name.starts_with("objects-"))
            .flat_map(|(_, bytes)| {
                bytes
                    .split(|b| *b == b'\n')
                    .filter(|line| !line.is_empty())
                    .map(|line| serde_json::from_slice(line).unwrap())
            })
            .collect();
        assert_eq!(objects.len(), 4);
        let files: Vec<_> = objects
            .iter()
            .filter(|object| object["domain"] == "nativeFileOperation")
            .collect();
        assert_eq!(files.len(), 3);
        for object in files {
            assert_eq!(object["format"], "codeswitchos.project-evidence.object.v1");
            assert_eq!(object["originalRequestId"], request.command_id.to_string());
            assert_eq!(object["executionAvailable"], false);
            assert!(object["retainedRawFile"].is_null());
            assert_eq!(object["affectedObjects"]["sourcePath"], "export-source.txt");
        }
        assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap())
            .contains("Private file contents"));
        f.service
            .perform_file_entry(&f.session, &request, |_| {
                panic!("Export must not replay file effects")
            })
            .unwrap();
    }
    #[test]
    fn canonical_tar_manifest_is_last_with_independent_member_and_archive_accounting() {
        let f = Fixture::new();
        for _ in 0..11 {
            f.append();
        }
        let (work, selection) = f.save();
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "history.tar");
        let destination = Destination::open(&path).unwrap();
        f.service
            .select_chat_export_destination(
                &f.session,
                &work,
                destination.name(),
                destination.audit(),
            )
            .unwrap();
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
            let _guard = f
                .service
                .lock_chat_export_effect(&f.session, &work)
                .map_err(|e| e.to_string())?;
            effect()
        };
        let mut output = BundleWriter::create(destination, &mut fence).unwrap();
        loop {
            let chunk = f
                .service
                .read_chat_export_chunk(&f.session, &f.blobs, &work)
                .unwrap();
            let done = chunk.final_chunk;
            output.write_chunk(&chunk, &mut fence).unwrap();
            f.service
                .acknowledge_chat_export_chunk(&f.session, &work, chunk, output.progress())
                .unwrap();
            if done {
                break;
            }
        }
        assert_eq!(output.progress().retained_blob_files, 11);
        let prefix_bytes = output.progress().written_bytes;
        let manifest = output
            .prepare_manifest(work.operation_id(), &selection, &mut fence)
            .unwrap();
        let sealed = f
            .service
            .seal_chat_export(&f.session, &work, manifest.seal.clone(), || {
                output
                    .write_final_manifest(&manifest)
                    .map_err(codeswitch_orchestrator::Error::Persistence)
            })
            .unwrap();
        assert!(matches!(sealed.state, ArchiveExportPhase::Saved { .. }));
        let entries = members(&path);
        assert_eq!(
            entries.last().unwrap(),
            &("manifest.json".into(), manifest.bytes.clone())
        );
        let expected_bytes = entries
            .iter()
            .map(|(_, bytes)| member_size(bytes.len() as u64).unwrap())
            .sum::<u64>()
            + 1024;
        let archive_bytes = std::fs::read(&path).unwrap();
        assert_eq!(manifest.seal.written_bytes, expected_bytes);
        assert_eq!(archive_bytes.len() as u64, expected_bytes);
        assert_eq!(output.progress().written_bytes, expected_bytes);
        assert_eq!(&archive_bytes[archive_bytes.len() - 1024..], &[0; 1024]);
        assert_eq!(
            format!("{:x}", Sha256::digest(&manifest.bytes)),
            manifest.seal.manifest_sha256
        );
        assert_eq!(manifest.seal.manifest_bytes, manifest.bytes.len() as u64);
        assert_eq!(
            expected_bytes,
            prefix_bytes + member_size(manifest.seal.manifest_bytes).unwrap() + 1024
        );
        let manifest_json: serde_json::Value = serde_json::from_slice(&manifest.bytes).unwrap();
        assert_eq!(manifest_json["archivePrefix"]["bytes"], prefix_bytes);
        assert_eq!(
            manifest_json["archivePrefix"]["sha256"],
            format!(
                "{:x}",
                Sha256::digest(&archive_bytes[..prefix_bytes as usize])
            )
        );
        let table: BTreeMap<_, _> = entries.iter().cloned().collect();
        assert_eq!(
            table.len(),
            entries.len(),
            "Tar member names must be unique"
        );
        let mut index_hash = Sha256::new();
        let mut indexed = 0;
        for (name, bytes) in &table {
            if !name.starts_with("index-") {
                continue;
            }
            index_hash.update(bytes);
            for line in bytes.split(|b| *b == b'\n').filter(|s| !s.is_empty()) {
                let descriptor: Descriptor = serde_json::from_slice(line).unwrap();
                let original = table.get(&descriptor.path).unwrap();
                assert_eq!(original.len() as u64, descriptor.bytes);
                assert_eq!(format!("{:x}", Sha256::digest(original)), descriptor.sha256);
                indexed += 1;
            }
        }
        assert_eq!(manifest_json["partsIndexes"]["entries"], indexed);
        assert_eq!(
            manifest_json["partsIndexes"]["sha256OfConcatenatedIndexBytes"],
            format!("{:x}", index_hash.finalize())
        );
        let raw: serde_json::Value =
            serde_json::from_slice(table.get("raw-0000000000000001-00.json").unwrap()).unwrap();
        assert_eq!(raw["authorization"], "[REDACTED]");
        assert!(
            output.write_final_manifest(&manifest).is_err(),
            "Original seal must never be replayed"
        );
        assert_eq!(std::fs::read(&path).unwrap(), archive_bytes);
    }
    #[test]
    fn same_length_final_region_mutations_never_receive_a_saved_receipt() {
        // Header, manifest payload, alignment padding and the tar end blocks
        // each carry an independently observed failure path. No archive scan or
        // final write is replayed after the failed original effect.
        for region in ["header", "manifest", "padding", "terminator"] {
            let f = Fixture::new();
            let (work, selection) = f.save();
            let dir = tempfile::tempdir().unwrap();
            let path = target(&dir, "history.tar");
            let destination = Destination::open(&path).unwrap();
            f.service
                .select_chat_export_destination(
                    &f.session,
                    &work,
                    destination.name(),
                    destination.audit(),
                )
                .unwrap();
            let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
                let _guard = f
                    .service
                    .lock_chat_export_effect(&f.session, &work)
                    .map_err(|e| e.to_string())?;
                effect()
            };
            let mut output = BundleWriter::create(destination, &mut fence).unwrap();
            let chunk = f
                .service
                .read_chat_export_chunk(&f.session, &f.blobs, &work)
                .unwrap();
            assert!(chunk.final_chunk);
            output.write_chunk(&chunk, &mut fence).unwrap();
            f.service
                .acknowledge_chat_export_chunk(&f.session, &work, chunk, output.progress())
                .unwrap();
            let manifest = output
                .prepare_manifest(work.operation_id(), &selection, &mut fence)
                .unwrap();
            let padding = (TAR_BLOCK - manifest.bytes.len() % TAR_BLOCK) % TAR_BLOCK;
            assert!(
                padding > 0,
                "The padding mutation fixture needs an alignment region"
            );
            let result =
                f.service
                    .seal_chat_export(&f.session, &work, manifest.seal.clone(), || {
                        output
                            .write_final_manifest_with_hook(&manifest, |original, start| {
                                let position = match region {
                                    "header" => start,
                                    "manifest" => start + TAR_BLOCK as u64,
                                    "padding" => {
                                        start + TAR_BLOCK as u64 + manifest.bytes.len() as u64
                                    }
                                    "terminator" => manifest.seal.written_bytes - 1,
                                    _ => unreachable!(),
                                };
                                let length = original.metadata().unwrap().len();
                                assert_eq!(original.write_at(b"!", position).unwrap(), 1);
                                assert_eq!(original.metadata().unwrap().len(), length);
                                Ok(())
                            })
                            .map_err(codeswitch_orchestrator::Error::Persistence)
                    });
            assert!(
                result.is_err(),
                "Altered {region} must fail the original seal"
            );
            let observed = f
                .service
                .inspect_chat_export(
                    &f.session,
                    &ArchiveExportInspectRequest {
                        project_id: f.project,
                        operation_id: work.operation_id(),
                    },
                )
                .unwrap()
                .unwrap();
            assert!(!matches!(observed.state, ArchiveExportPhase::Saved { .. }));
            let before_retry = std::fs::read(&path).unwrap();
            assert!(output.write_final_manifest(&manifest).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), before_retry);
            let failed = f
                .service
                .finish_chat_export_work(
                    &f.session,
                    &work,
                    codeswitch_orchestrator::chat_export::ArchiveExportEnd::Failed(
                        "Final archive read-back failed".into(),
                    ),
                    true,
                    output.progress(),
                )
                .unwrap();
            assert!(matches!(
                failed.state,
                ArchiveExportPhase::Failed { partial: true, .. }
            ));
            assert_eq!(
                failed.progress.written_bytes,
                std::fs::metadata(&path).unwrap().len()
            );
        }
    }
    #[test]
    fn altered_prefix_cannot_be_sealed_and_changed_prepared_output_cannot_be_retried() {
        let f = Fixture::new();
        let (_, selection) = f.save();
        for alter_after_prepare in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = target(&dir, "history.tar");
            let mut output =
                BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
            output
                .write_member(
                    "events.jsonl",
                    "normalizedEvents",
                    b"{\"original\":true}\n",
                    &mut plain,
                )
                .unwrap();
            let prepared = if alter_after_prepare {
                Some(
                    output
                        .prepare_manifest(Uuid::new_v4(), &selection, &mut plain)
                        .unwrap(),
                )
            } else {
                None
            };
            let external = OpenOptions::new().write(true).open(&path).unwrap();
            external.write_at(b"!", TAR_BLOCK as u64).unwrap();
            external.sync_all().unwrap();
            if let Some(manifest) = prepared {
                assert!(output.write_final_manifest(&manifest).is_err());
                assert!(output.write_final_manifest(&manifest).is_err());
            } else {
                assert!(output
                    .prepare_manifest(Uuid::new_v4(), &selection, &mut plain)
                    .is_err());
            }
            assert_eq!(
                std::fs::metadata(&path).unwrap().len(),
                output.progress().written_bytes
            );
            assert!(!members(&path)
                .iter()
                .any(|(name, _)| name == "manifest.json"));
        }
    }
}

#[cfg(test)]
#[path = "writer_retained_tests.rs"]
mod retained_tests;
