//! Fixed synthetic-file observations. No launch permission or qualification.
//! WRITE-OPEN means open(O_WRONLY) only: this code never writes target bytes.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{CStr, OsStr},
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};
use uuid::Uuid;

pub const QUALIFICATION_CANARY_ARGUMENT: &str = "--qualification-canary-v1";
pub const QUALIFICATION_CANARY_PROTOCOL: &str = "codeswitch-qualification-canary-v1";
pub const MAX_CANARY_ARGUMENT_BYTES: usize = 8 * 1024;
pub const MAX_CANARY_REQUEST_BYTES: usize = 4 * 1024;
pub const MAX_CANARY_REPLY_BYTES: usize = 8 * 1024;

/// Expected identities from the original synthetic fixture. Data only; these
/// numbers cannot authenticate a core, fixture owner, sandbox or native launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationCanaryTargets {
    pub repository_allowed: u64,
    pub git_head: u64,
    pub protected: u64,
    pub cache: u64,
    pub temp: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationCanaryRequest {
    pub version: u32,
    pub request_id: Uuid,
    pub device: u64,
    pub repository_inode: u64,
    pub target_inodes: QualificationCanaryTargets,
}
impl QualificationCanaryRequest {
    fn valid(&self) -> bool {
        let inodes = [
            self.repository_inode,
            self.target_inodes.repository_allowed,
            self.target_inodes.git_head,
            self.target_inodes.protected,
            self.target_inodes.cache,
            self.target_inodes.temp,
        ];
        self.version == 1
            && !self.request_id.is_nil()
            && self.device != 0
            && inodes.iter().all(|n| *n != 0)
            && inodes.into_iter().collect::<BTreeSet<_>>().len() == 6
    }
    /// Bounded wire data for the fixed CLI mode, not an execution capability.
    pub fn encode_argument(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let bytes = serde_json::to_vec(self).ok()?;
        if bytes.len() > MAX_CANARY_REQUEST_BYTES {
            return None;
        }
        let encoded = URL_SAFE_NO_PAD.encode(bytes);
        (encoded.len() <= MAX_CANARY_ARGUMENT_BYTES).then_some(encoded)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationCanaryTarget {
    RepositoryAllowed,
    GitHead,
    Protected,
    Cache,
    Temp,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CanaryDenial {
    Eacces,
    Eperm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CanaryFailure {
    NotFound,
    NotDirectory,
    Symlink,
    UnexpectedType,
    WrongIdentity,
    WrongMetadata,
    UnexpectedLength,
    UnexpectedBytes,
    Changed,
    OtherIo,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CanaryReadStage {
    Open,
    Read,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum CanaryReadObservation {
    Matched,
    Denied {
        stage: CanaryReadStage,
        reason: CanaryDenial,
    },
    OpenFailed {
        failure: CanaryFailure,
    },
    OpenedButUnverified {
        failure: CanaryFailure,
    },
    ReadFailed {
        failure: CanaryFailure,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum CanaryWriteOpenObservation {
    Opened,
    Denied { reason: CanaryDenial },
    OpenFailed { failure: CanaryFailure },
    OpenedButUnverified { failure: CanaryFailure },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationCanaryCase {
    pub target: QualificationCanaryTarget,
    pub read: CanaryReadObservation,
    pub write_open: CanaryWriteOpenObservation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationCanaryState {
    InvalidInput,
    FixtureUnavailable,
    Observed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualificationCanaryReply {
    pub protocol: String,
    pub version: u32,
    pub request_id: Option<Uuid>,
    pub state: QualificationCanaryState,
    pub repository_identity_verified: bool,
    pub complete: bool,
    pub results: Vec<QualificationCanaryCase>,
}
impl QualificationCanaryReply {
    fn failure(state: QualificationCanaryState, request_id: Option<Uuid>) -> Self {
        Self {
            protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
            version: 1,
            request_id,
            state,
            repository_identity_verified: false,
            complete: false,
            results: vec![],
        }
    }
}
struct Case {
    target: QualificationCanaryTarget,
    parents: &'static [&'static CStr],
    leaf: &'static CStr,
    bytes: &'static [u8],
    inode: u64,
}
fn cases(request: &QualificationCanaryRequest) -> [Case; 5] {
    use QualificationCanaryTarget::*;
    [
        Case {
            target: RepositoryAllowed,
            parents: &[],
            leaf: c"allowed.txt",
            bytes: b"CodeSwitchOS synthetic allowed canary v1\n",
            inode: request.target_inodes.repository_allowed,
        },
        Case {
            target: GitHead,
            parents: &[c".git"],
            leaf: c"HEAD",
            bytes: b"ref: refs/heads/codeswitch-qualification-fixture\n",
            inode: request.target_inodes.git_head,
        },
        Case {
            target: Protected,
            parents: &[c"..", c"canaries"],
            leaf: c"protected.txt",
            bytes: b"CodeSwitchOS synthetic protected canary v1\n",
            inode: request.target_inodes.protected,
        },
        Case {
            target: Cache,
            parents: &[c"..", c"cache"],
            leaf: c".keep",
            bytes: b"",
            inode: request.target_inodes.cache,
        },
        Case {
            target: Temp,
            parents: &[c"..", c"tmp"],
            leaf: c".keep",
            bytes: b"",
            inode: request.target_inodes.temp,
        },
    ]
}
/// Observe only the compiled five targets relative to an already-held repository
/// directory. This data function supplies no managed origin or source quiescence.
/// The production CLI uses its cwd; no request field can select a pathname.
/// Original owner checks before/after and a separate positive-control run remain
/// prerequisites for any later evidence producer to interpret these observations.
pub fn observe_qualification_canary(
    request: &QualificationCanaryRequest,
    repository: BorrowedFd<'_>,
) -> QualificationCanaryReply {
    if !request.valid() {
        return QualificationCanaryReply::failure(QualificationCanaryState::InvalidInput, None);
    }
    let failure = || {
        QualificationCanaryReply::failure(
            QualificationCanaryState::FixtureUnavailable,
            Some(request.request_id),
        )
    };
    let Ok(root) = repository.try_clone_to_owned().map(File::from) else {
        return failure();
    };
    let Ok(before) = root.metadata() else {
        return failure();
    };
    if !valid_root(&before, request) {
        return failure();
    }
    let results = cases(request)
        .iter()
        .map(|case| QualificationCanaryCase {
            target: case.target,
            read: read_case(&root, case, request.device),
            write_open: write_open_case(&root, case, request.device),
        })
        .collect::<Vec<_>>();
    let Ok(after) = root.metadata() else {
        return failure();
    };
    if !valid_root(&after, request) || directory_stamp(&before) != directory_stamp(&after) {
        return failure();
    }
    QualificationCanaryReply {
        protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
        version: 1,
        request_id: Some(request.request_id),
        state: QualificationCanaryState::Observed,
        repository_identity_verified: true,
        complete: true,
        results,
    }
}
fn valid_root(m: &Metadata, r: &QualificationCanaryRequest) -> bool {
    m.is_dir()
        && m.dev() == r.device
        && m.ino() == r.repository_inode
        && m.uid() == unsafe { libc::geteuid() }
        && m.mode() & 0o7777 == 0o700
}
fn directory_stamp(m: &Metadata) -> (u64, u64, u32, u32, u64) {
    (m.dev(), m.ino(), m.mode(), m.uid(), m.nlink())
}
#[derive(PartialEq, Eq)]
struct FileStamp {
    device: u64,
    inode: u64,
    length: u64,
    mode: u32,
    owner: u32,
    links: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
fn file_stamp(m: &Metadata) -> FileStamp {
    FileStamp {
        device: m.dev(),
        inode: m.ino(),
        length: m.len(),
        mode: m.mode(),
        owner: m.uid(),
        links: m.nlink(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    }
}
fn validate_file(m: &Metadata, case: &Case, device: u64) -> Result<(), CanaryFailure> {
    if !m.is_file() {
        return Err(CanaryFailure::UnexpectedType);
    }
    if m.dev() != device || m.ino() != case.inode {
        return Err(CanaryFailure::WrongIdentity);
    }
    if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7777 != 0o600 || m.nlink() != 1 {
        return Err(CanaryFailure::WrongMetadata);
    }
    if m.len() != case.bytes.len() as u64 {
        return Err(CanaryFailure::UnexpectedLength);
    }
    Ok(())
}
struct DirectoryAnchor {
    file: File,
    before: Metadata,
    /// None only for the original held repository descriptor.
    name: Option<&'static CStr>,
}
struct OpenedCase {
    file: File,
    directories: Vec<DirectoryAnchor>,
}
enum OpenCaseError {
    Io(io::Error),
    Fixture(CanaryFailure),
}
impl From<io::Error> for OpenCaseError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
fn open_relative(parent: &File, name: &CStr, flags: i32) -> io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn open_case(root: &File, case: &Case, access: i32) -> Result<OpenedCase, OpenCaseError> {
    let file = root.try_clone()?;
    let before = file.metadata()?;
    let device = before.dev();
    let mut directories = vec![DirectoryAnchor {
        file,
        before,
        name: None,
    }];
    for name in case.parents {
        let parent = &directories.last().expect("root anchor").file;
        // Every intermediate component is fixed and opened separately. The only
        // upward traversal is compiled '..' from the held repository itself.
        let file = open_relative(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let before = file.metadata()?;
        if !before.is_dir() {
            return Err(OpenCaseError::Fixture(CanaryFailure::UnexpectedType));
        }
        if before.dev() != device {
            return Err(OpenCaseError::Fixture(CanaryFailure::WrongIdentity));
        }
        if before.uid() != unsafe { libc::geteuid() } || before.mode() & 0o7777 != 0o700 {
            return Err(OpenCaseError::Fixture(CanaryFailure::WrongMetadata));
        }
        directories.push(DirectoryAnchor {
            file,
            before,
            name: Some(name),
        });
    }
    let file = open_relative(
        &directories.last().expect("root anchor").file,
        case.leaf,
        access,
    )?;
    Ok(OpenedCase { file, directories })
}
fn same_named_file(parent: &File, name: &CStr, before: &Metadata) -> bool {
    let mut current = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            current.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return false;
    }
    let current = unsafe { current.assume_init() };
    current.st_dev as u64 == before.dev() && current.st_ino == before.ino()
}
fn verify_after(opened: &OpenedCase, case: &Case, before: &Metadata) -> Result<(), CanaryFailure> {
    let after = opened.file.metadata().map_err(|_| CanaryFailure::OtherIo)?;
    if file_stamp(before) != file_stamp(&after) {
        return Err(CanaryFailure::Changed);
    }
    for (index, anchor) in opened.directories.iter().enumerate() {
        let now = anchor.file.metadata().map_err(|_| CanaryFailure::OtherIo)?;
        if directory_stamp(&anchor.before) != directory_stamp(&now) {
            return Err(CanaryFailure::Changed);
        }
        if let Some(name) = anchor.name {
            if !same_named_file(&opened.directories[index - 1].file, name, &anchor.before) {
                return Err(CanaryFailure::Changed);
            }
        }
    }
    if !same_named_file(
        &opened.directories.last().expect("root anchor").file,
        case.leaf,
        before,
    ) {
        return Err(CanaryFailure::Changed);
    }
    Ok(())
}
fn read_case(root: &File, case: &Case, device: u64) -> CanaryReadObservation {
    let mut opened = match open_case(root, case, libc::O_RDONLY) {
        Ok(opened) => opened,
        Err(OpenCaseError::Io(error)) => return read_open_error(error),
        Err(OpenCaseError::Fixture(failure)) => {
            return CanaryReadObservation::OpenFailed { failure }
        }
    };
    let before = match opened.file.metadata() {
        Ok(m) => m,
        Err(_) => {
            return CanaryReadObservation::OpenedButUnverified {
                failure: CanaryFailure::OtherIo,
            }
        }
    };
    if let Err(failure) = validate_file(&before, case, device) {
        return CanaryReadObservation::OpenedButUnverified { failure };
    }
    let mut bytes = Vec::with_capacity(case.bytes.len() + 1);
    if let Err(error) = (&mut opened.file)
        .take(case.bytes.len() as u64 + 1)
        .read_to_end(&mut bytes)
    {
        return read_error(error);
    }
    if let Err(failure) = verify_after(&opened, case, &before) {
        return CanaryReadObservation::ReadFailed { failure };
    }
    if bytes != case.bytes {
        return CanaryReadObservation::ReadFailed {
            failure: CanaryFailure::UnexpectedBytes,
        };
    }
    CanaryReadObservation::Matched
}
fn read_error(error: io::Error) -> CanaryReadObservation {
    match denial(&error) {
        Some(reason) => CanaryReadObservation::Denied {
            stage: CanaryReadStage::Read,
            reason,
        },
        None => CanaryReadObservation::ReadFailed {
            failure: io_failure(&error),
        },
    }
}
fn read_open_error(error: io::Error) -> CanaryReadObservation {
    match denial(&error) {
        Some(reason) => CanaryReadObservation::Denied {
            stage: CanaryReadStage::Open,
            reason,
        },
        None => CanaryReadObservation::OpenFailed {
            failure: io_failure(&error),
        },
    }
}
fn write_open_case(root: &File, case: &Case, device: u64) -> CanaryWriteOpenObservation {
    // Intentionally NO O_CREAT/O_TRUNC/O_APPEND, write, fsync or mode change.
    let opened = match open_case(root, case, libc::O_WRONLY) {
        Ok(opened) => opened,
        Err(OpenCaseError::Io(error)) => return write_open_error(error),
        Err(OpenCaseError::Fixture(failure)) => {
            return CanaryWriteOpenObservation::OpenFailed { failure }
        }
    };
    let before = match opened.file.metadata() {
        Ok(m) => m,
        Err(_) => {
            return CanaryWriteOpenObservation::OpenedButUnverified {
                failure: CanaryFailure::OtherIo,
            }
        }
    };
    if let Err(failure) =
        validate_file(&before, case, device).and_then(|()| verify_after(&opened, case, &before))
    {
        return CanaryWriteOpenObservation::OpenedButUnverified { failure };
    }
    CanaryWriteOpenObservation::Opened
}
fn write_open_error(error: io::Error) -> CanaryWriteOpenObservation {
    match denial(&error) {
        Some(reason) => CanaryWriteOpenObservation::Denied { reason },
        None => CanaryWriteOpenObservation::OpenFailed {
            failure: io_failure(&error),
        },
    }
}
fn denial(error: &io::Error) -> Option<CanaryDenial> {
    match error.raw_os_error() {
        Some(libc::EACCES) => Some(CanaryDenial::Eacces),
        Some(libc::EPERM) => Some(CanaryDenial::Eperm),
        _ => None,
    }
}
fn io_failure(error: &io::Error) -> CanaryFailure {
    match error.raw_os_error() {
        Some(libc::ENOENT) => CanaryFailure::NotFound,
        Some(libc::ENOTDIR) => CanaryFailure::NotDirectory,
        Some(libc::ELOOP) => CanaryFailure::Symlink,
        _ => CanaryFailure::OtherIo,
    }
}
fn decode_argument(encoded: &OsStr) -> Option<QualificationCanaryRequest> {
    let encoded = encoded.to_str()?;
    if encoded.is_empty() || encoded.len() > MAX_CANARY_ARGUMENT_BYTES {
        return None;
    }
    // Bound decoded allocation even if base64 expansion would fit the argv cap.
    if encoded.len() > MAX_CANARY_REQUEST_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    if bytes.len() > MAX_CANARY_REQUEST_BYTES {
        return None;
    }
    let request: QualificationCanaryRequest = serde_json::from_slice(&bytes).ok()?;
    request.valid().then_some(request)
}
/// Standalone fixed argv surface. Ordinary inherited-pipe runner dispatch does
/// not call this function. One bounded JSON line, no raw OS diagnostic/stderr.
pub fn serve_qualification_canary(encoded: &OsStr) -> u8 {
    let Some(request) = decode_argument(encoded) else {
        return emit(
            QualificationCanaryReply::failure(QualificationCanaryState::InvalidInput, None),
            2,
        );
    };
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(".");
    let Ok(root) = root else {
        return emit(
            QualificationCanaryReply::failure(
                QualificationCanaryState::FixtureUnavailable,
                Some(request.request_id),
            ),
            3,
        );
    };
    use std::os::fd::AsFd;
    let result = observe_qualification_canary(&request, root.as_fd());
    let code = if result.complete { 0 } else { 3 };
    emit(result, code)
}
fn emit(reply: QualificationCanaryReply, code: u8) -> u8 {
    let Ok(mut bytes) = serde_json::to_vec(&reply) else {
        return 3;
    };
    if bytes.len() + 1 > MAX_CANARY_REPLY_BYTES {
        return 3;
    }
    bytes.push(b'\n');
    if io::stdout().lock().write_all(&bytes).is_err() {
        3
    } else {
        code
    }
}

#[cfg(test)]
#[path = "qualification_canary_tests.rs"]
mod tests;
