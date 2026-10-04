//! Bounded, exclusive original-FD directory output. Parts stay on disk on every
//! failure. A manifest is the final small effect; its hashes detect alteration.
use codeswitch_orchestrator::{chat_evidence::RawChatEvidence, chat_export::*};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;
pub(super) type Fence<'a> = dyn FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()> + 'a;
const IO_CHUNK: usize = 64 * 1024;
const INDEX_LINE: usize = 2048;
const INDEX_NAME: &str = "parts.jsonl";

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
        json!({"format":1,"parentPath":self.parent_path,"parentDevice":self.dev,"parentInode":self.ino,"fileName":self.name,"authorityRestorable":false})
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
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Descriptor {
    path: String,
    kind: String,
    sha256: String,
    bytes: u64,
}
struct Part {
    file: File,
    name: String,
    kind: &'static str,
    hash: Sha256,
    len: u64,
}
impl Part {
    fn new(root: &File, name: &str, kind: &'static str, fence: &mut Fence<'_>) -> Result<Self> {
        let mut file = None;
        fence(&mut || {
            file = Some(new_file(root, name)?);
            Ok(())
        })?;
        Ok(Self {
            file: file.ok_or("The export file was not opened.")?,
            name: name.into(),
            kind,
            hash: Sha256::new(),
            len: 0,
        })
    }
    fn write(
        &mut self,
        bytes: &[u8],
        stats: &mut ArchiveExportWriteProgress,
        fence: &mut Fence<'_>,
    ) -> Result<()> {
        for chunk in bytes.chunks(IO_CHUNK) {
            fence(&mut || {
                let (written, error) =
                    match crate::native_export_save::write_bytes(&mut self.file, chunk) {
                        Ok(n) => (n, None),
                        Err((n, e)) => (n, Some(e)),
                    };
                self.hash.update(&chunk[..written]);
                self.len = add(self.len, written as u64)?;
                stats.written_bytes = add(stats.written_bytes, written as u64)?;
                match error {
                    Some(_) => Err("Export writing stopped. Partial output was retained.".into()),
                    None => Ok(()),
                }
            })?;
        }
        Ok(())
    }
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            path: self.name.clone(),
            kind: self.kind.into(),
            sha256: format!("{:x}", self.hash.clone().finalize()),
            bytes: self.len,
        }
    }
    fn verify(&mut self, root: &File, fence: &mut Fence<'_>) -> Result<Descriptor> {
        fence(&mut || Ok(()))?;
        self.file.sync_all().map_err(|_|"Output was written, but its durable save could not be confirmed. Partial output was retained.")?;
        let descriptor = self.descriptor();
        verify_file(&mut self.file, root, &descriptor, fence)?;
        Ok(descriptor)
    }
}

pub(super) struct BundleWriter {
    destination: Destination,
    root: File,
    root_dev: u64,
    root_ino: u64,
    index: Part,
    index_entries: u64,
    chunks: u64,
    stats: ArchiveExportWriteProgress,
}
pub(super) struct FinalManifest {
    pub bytes: Vec<u8>,
    pub seal: ArchiveExportSaveSeal,
}
impl BundleWriter {
    pub fn create(destination: Destination, fence: &mut Fence<'_>) -> Result<Self> {
        let mut root = None;
        fence(&mut || {
            destination.verify()?;
            let name = c_name(&destination.name)?;
            // SAFETY: an original held directory descriptor plus a single safe
            // basename. mkdirat fails if any existing file/link/directory exists.
            if unsafe { libc::mkdirat(destination.parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
                return Err(if std::io::Error::last_os_error().kind()==std::io::ErrorKind::AlreadyExists {"That name already exists. Choose a new export name; existing output is never overwritten."}else{"The new export directory could not be created."}.into());
            }
            root = Some(open_at(
                &destination.parent,
                &destination.name,
                libc::O_RDONLY | libc::O_DIRECTORY,
            )?);
            destination.parent.sync_all().map_err(io_error)?;
            Ok(())
        })?;
        let root = root.ok_or("The export directory was not opened.")?;
        let meta = root.metadata().map_err(io_error)?;
        let index = Part::new(&root, INDEX_NAME, "partIndex", fence)?;
        let writer = Self {
            destination,
            root,
            root_dev: meta.dev(),
            root_ino: meta.ino(),
            index,
            index_entries: 0,
            chunks: 0,
            stats: ArchiveExportWriteProgress::default(),
        };
        writer.verify_root()?;
        Ok(writer)
    }
    pub fn progress(&self) -> ArchiveExportWriteProgress {
        self.stats
    }
    fn verify_root(&self) -> Result<()> {
        self.destination.verify()?;
        let visible = open_at(
            &self.destination.parent,
            &self.destination.name,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?
        .metadata()
        .map_err(io_error)?;
        let held = self.root.metadata().map_err(io_error)?;
        if visible.dev() != self.root_dev
            || visible.ino() != self.root_ino
            || held.dev() != self.root_dev
            || held.ino() != self.root_ino
        {
            return Err("The export directory changed. Partial output was retained.".into());
        }
        Ok(())
    }
    fn index_part(&mut self, descriptor: &Descriptor, fence: &mut Fence<'_>) -> Result<()> {
        let mut line = serde_json::to_vec(descriptor).map_err(io_error)?;
        line.push(b'\n');
        if line.len() > INDEX_LINE {
            return Err("The export part descriptor exceeded its bound.".into());
        }
        self.index.write(&line, &mut self.stats, fence)?;
        self.index_entries = add(self.index_entries, 1)?;
        Ok(())
    }
    pub fn write_chunk(&mut self, chunk: &ArchiveExportChunk, fence: &mut Fence<'_>) -> Result<()> {
        self.verify_root()?;
        if chunk.rows.is_empty() {
            return Ok(());
        }
        self.chunks = add(self.chunks, 1)?;
        let suffix = format!("{:016}", self.chunks);
        let mut events = Part::new(
            &self.root,
            &format!("events-{suffix}.jsonl"),
            "normalizedEvents",
            fence,
        )?;
        let mut objects = Part::new(
            &self.root,
            &format!("objects-{suffix}.jsonl"),
            "eventManifest",
            fence,
        )?;
        for (i, row) in chunk.rows.iter().enumerate() {
            let offset = events.len;
            events.write(&row.normalized, &mut self.stats, fence)?;
            events.write(b"\n", &mut self.stats, fence)?;
            let raw_file = match (&row.event.raw, &row.raw) {
                (RawChatEvidence::Captured { blob, .. }, Some(bytes)) => {
                    if blob.size != bytes.len() as u64
                        || blob.hash != format!("{:x}", Sha256::digest(bytes))
                    {
                        return Err("The retained original raw bytes changed.".into());
                    }
                    let mut raw = Part::new(
                        &self.root,
                        &format!("raw-{suffix}-{i:02}.json"),
                        "retainedRaw",
                        fence,
                    )?;
                    raw.write(bytes, &mut self.stats, fence)?;
                    let descriptor = raw.verify(&self.root, fence)?;
                    self.stats.retained_blob_files = add(self.stats.retained_blob_files, 1)?;
                    self.index_part(&descriptor, fence)?;
                    Some(descriptor)
                }
                (RawChatEvidence::Captured { .. }, None) | (_, Some(_)) => {
                    return Err("The retained raw evidence contract changed.".into())
                }
                _ => None,
            };
            let object = json!({"format":"codeswitchos.ordinary-history.object.v1","sourceSequence":row.sequence,"projectId":row.event.identity.project_id,"conversationId":row.event.identity.conversation_id,"commandId":row.event.command_id,"eventId":row.event.event_id,"normalized":{"path":events.name,"offset":offset,"bytes":row.normalized.len()+1,"sha256":format!("{:x}",Sha256::digest([row.normalized.as_slice(),b"\n"].concat()))},"raw":row.event.raw,"retainedRawFile":raw_file,"executionAvailable":false});
            let mut bytes = serde_json::to_vec(&object).map_err(io_error)?;
            bytes.push(b'\n');
            // The per-event manifest contains references/omissions, never the
            // entire project or a growing aggregate of prior object descriptors.
            if bytes.len() > 65536 {
                return Err("The event manifest exceeds its bounded contract.".into());
            }
            objects.write(&bytes, &mut self.stats, fence)?;
        }
        let events = events.verify(&self.root, fence)?;
        self.index_part(&events, fence)?;
        let objects = objects.verify(&self.root, fence)?;
        self.index_part(&objects, fence)?;
        self.stats.part_count = add(self.stats.part_count, 2)?;
        self.index.file.sync_all().map_err(io_error)?;
        self.root.sync_all().map_err(io_error)?;
        self.verify_root()?;
        Ok(())
    }
    pub fn prepare_manifest(
        &mut self,
        operation: uuid::Uuid,
        selection: &ArchiveExportPreviewSeal,
        fence: &mut Fence<'_>,
    ) -> Result<FinalManifest> {
        self.verify_root()?;
        let index = self.index.verify(&self.root, fence)?;
        // Stream the disk index and independently authenticate every referenced
        // file. Memory stays bounded even for arbitrarily many export parts.
        self.index.file.seek(SeekFrom::Start(0)).map_err(io_error)?;
        let mut reader = BufReader::new(&mut self.index.file);
        let mut entries = 0u64;
        let mut index_hash = Sha256::new();
        let mut index_bytes = 0u64;
        loop {
            let mut line = Vec::new();
            loop {
                let available = reader.fill_buf().map_err(io_error)?;
                if available.is_empty() {
                    break;
                }
                let count = available
                    .iter()
                    .position(|c| *c == b'\n')
                    .map_or(available.len(), |i| i + 1);
                if line.len() + count > INDEX_LINE {
                    return Err("The original export index changed.".into());
                }
                line.extend_from_slice(&available[..count]);
                reader.consume(count);
                if line.last() == Some(&b'\n') {
                    break;
                }
            }
            if line.is_empty() {
                break;
            }
            if line.last() != Some(&b'\n') {
                return Err("The original export index was truncated.".into());
            }
            index_hash.update(&line);
            index_bytes = add(index_bytes, line.len() as u64)?;
            let descriptor: Descriptor = serde_json::from_slice(&line).map_err(io_error)?;
            if !valid_descriptor(&descriptor) {
                return Err("The original export descriptor changed.".into());
            }
            let mut file = open_at(&self.root, &descriptor.path, libc::O_RDONLY)?;
            verify_file(&mut file, &self.root, &descriptor, fence)?;
            entries = add(entries, 1)?;
        }
        if entries != self.index_entries
            || entries != add(self.stats.part_count, self.stats.retained_blob_files)?
            || index_bytes != index.bytes
            || format!("{:x}", index_hash.finalize()) != index.sha256
        {
            return Err("The original export index changed during final verification.".into());
        }
        self.verify_root()?;
        let bytes=serde_json::to_vec_pretty(&json!({"format":"codeswitchos.ordinary-history.bundle.v1","operationId":operation,"selection":selection,"partsIndex":index,"partIndexEntries":entries,"normalizedAndObjectParts":self.stats.part_count,"retainedRawFiles":self.stats.retained_blob_files,"rawFilesMayRepeatReferences":true,"scope":"canonical ordinary chat, including recovered journal snapshots","executionAvailable":false})).map_err(io_error)?;
        if bytes.is_empty() || bytes.len() > 65536 {
            return Err("The final export manifest exceeds its bounded contract.".into());
        }
        let seal = ArchiveExportSaveSeal {
            preview_digest: selection.preview_digest.clone(),
            manifest_sha256: format!("{:x}", Sha256::digest(&bytes)),
            manifest_bytes: bytes.len() as u64,
            part_count: self.stats.part_count,
            retained_blob_files: self.stats.retained_blob_files,
            written_bytes: add(self.stats.written_bytes, bytes.len() as u64)?,
            file_name: self.destination.name.clone(),
        };
        Ok(FinalManifest { bytes, seal })
    }
    /// Invoked once inside CoordinatorService::seal_chat_export's short fence.
    /// No callback may reacquire the Store gate from inside this function.
    pub fn write_final_manifest(&mut self, manifest: &FinalManifest) -> Result<()> {
        self.verify_root()?;
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| effect();
        let mut part = Part::new(&self.root, "manifest.json", "finalManifest", &mut fence)?;
        part.write(&manifest.bytes, &mut self.stats, &mut fence)?;
        let descriptor = part.verify(&self.root, &mut fence)?;
        if descriptor.sha256 != manifest.seal.manifest_sha256
            || descriptor.bytes != manifest.seal.manifest_bytes
            || self.stats.written_bytes != manifest.seal.written_bytes
        {
            return Err("The final manifest differs from its durable seal intent.".into());
        }
        self.root.sync_all().map_err(io_error)?;
        self.destination.parent.sync_all().map_err(io_error)?;
        self.verify_root()
    }
}
fn verify_file(
    file: &mut File,
    root: &File,
    descriptor: &Descriptor,
    fence: &mut Fence<'_>,
) -> Result<()> {
    let before = file.metadata().map_err(io_error)?;
    if !before.is_file() || before.nlink() != 1 || before.len() != descriptor.bytes {
        return Err("An original export part changed or has another link.".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut buffer = [0; IO_CHUNK];
    loop {
        fence(&mut || Ok(()))?;
        let count = file.read(&mut buffer).map_err(io_error)?;
        if count == 0 {
            break;
        }
        size = add(size, count as u64)?;
        if size > descriptor.bytes {
            return Err("An export part grew during verification.".into());
        }
        hash.update(&buffer[..count]);
    }
    let after = file.metadata().map_err(io_error)?;
    let visible = open_at(root, &descriptor.path, libc::O_RDONLY)?
        .metadata()
        .map_err(io_error)?;
    if size != descriptor.bytes
        || format!("{:x}", hash.finalize()) != descriptor.sha256
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || after.nlink() != 1
        || visible.dev() != after.dev()
        || visible.ino() != after.ino()
    {
        return Err(
            "An original export part changed during verification. Output was retained.".into(),
        );
    }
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
    // SAFETY: a held directory FD plus one validated basename. Exclusive create
    // and no-follow prohibit replacing/truncating files or following links.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(
            "The new export file could not be created exclusively. Existing output was retained."
                .into(),
        );
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn open_at(parent: &File, name: &str, flags: i32) -> Result<File> {
    let name = c_name(name)?;
    // SAFETY: descriptor is returned as a new owner only on successful openat.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err("An original export file or directory is unavailable.".into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn valid_descriptor(d: &Descriptor) -> bool {
    safe_name(&d.path)
        && d.path != INDEX_NAME
        && d.path != "manifest.json"
        && d.sha256.len() == 64
        && d.sha256
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && matches!(
            d.kind.as_str(),
            "normalizedEvents" | "eventManifest" | "retainedRaw"
        )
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
            (save.work.unwrap(), seal)
        }
    }
    #[test]
    fn exclusive_bundle_refuses_existing_file_directory_and_symlink_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let file = target(&dir, "existing");
        std::fs::write(&file, b"keep").unwrap();
        assert!(BundleWriter::create(Destination::open(&file).unwrap(), &mut plain).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
        let folder = target(&dir, "folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(BundleWriter::create(Destination::open(&folder).unwrap(), &mut plain).is_err());
        let link = target(&dir, "link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(BundleWriter::create(Destination::open(&link).unwrap(), &mut plain).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    }
    #[test]
    fn bounded_writes_stop_at_fence_and_keep_exact_partial_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "partial");
        let mut output =
            BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
        let mut part = Part::new(
            &output.root,
            "events-0000000000000001.jsonl",
            "normalizedEvents",
            &mut plain,
        )
        .unwrap();
        let calls = std::cell::Cell::new(0usize);
        let mut fence = |effect: &mut dyn FnMut() -> Result<()>| {
            let n = calls.get();
            calls.set(n + 1);
            if n == 1 {
                Err("cancelled".into())
            } else {
                effect()
            }
        };
        assert!(part
            .write(&vec![b'x'; IO_CHUNK * 3], &mut output.stats, &mut fence)
            .is_err());
        assert_eq!(output.stats.written_bytes, IO_CHUNK as u64);
        assert_eq!(
            std::fs::metadata(path.join(&part.name)).unwrap().len(),
            IO_CHUNK as u64
        );
        assert!(!path.join("manifest.json").exists());
    }
    #[test]
    fn retained_parts_are_streamed_without_an_aggregate_24mib_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "large");
        let mut output =
            BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
        let bytes = vec![b'x'; 1024 * 1024];
        for n in 0..25 {
            let mut part = Part::new(
                &output.root,
                &format!("events-{n:016}.jsonl"),
                "normalizedEvents",
                &mut plain,
            )
            .unwrap();
            part.write(&bytes, &mut output.stats, &mut plain).unwrap();
            let descriptor = part.verify(&output.root, &mut plain).unwrap();
            output.index_part(&descriptor, &mut plain).unwrap();
        }
        assert!(output.stats.written_bytes > 24 * 1024 * 1024);
        assert_eq!(output.index_entries, 25);
        assert!(!path.join("manifest.json").exists());
    }
    #[test]
    fn canonical_export_seals_manifest_last_and_detects_altered_original_parts() {
        let f = Fixture::new();
        for _ in 0..11 {
            f.append();
        }
        let (work, selection) = f.save();
        let dir = tempfile::tempdir().unwrap();
        let path = target(&dir, "history.bundle");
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
        assert!(!path.join("manifest.json").exists());
        assert_eq!(output.progress().retained_blob_files, 11);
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
        assert_eq!(
            std::fs::read(path.join("manifest.json")).unwrap(),
            manifest.bytes
        );
        assert_eq!(
            format!("{:x}", Sha256::digest(&manifest.bytes)),
            manifest.seal.manifest_sha256
        );
        let raw = std::fs::read(path.join("raw-0000000000000001-00.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&raw).unwrap()["authorization"],
            "[REDACTED]"
        );
        // Re-verification independently detects changed bytes even if length is
        // retained. It cannot replace the original, exclusively created manifest.
        let first = path.join("events-0000000000000001.jsonl");
        let mut bytes = std::fs::read(&first).unwrap();
        bytes[0] = b'!';
        std::fs::write(&first, bytes).unwrap();
        assert!(output
            .prepare_manifest(work.operation_id(), &selection, &mut plain)
            .is_err());
        assert!(output.write_final_manifest(&manifest).is_err());
        assert_eq!(
            std::fs::read(path.join("manifest.json")).unwrap(),
            manifest.bytes
        );
    }
}
