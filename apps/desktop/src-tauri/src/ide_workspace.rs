//! In-process editor and PTY services. Paths are capabilities of the registered
//! project; this module never opens another store or launches another app.
use super::{DesktopRuntime, DesktopState};
use crate::native_activity::{workbench, Family};
use codeswitch_orchestrator::{
    execution::{direct_chat::DirectChatWriter, CoreSession},
    native_process_evidence::{NativeProcessData, NativeProcessKind, PrepareNativeProcess},
    service::CoordinatorService,
};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::{CStr, CString},
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::State;
use uuid::Uuid;

#[path = "ide_files.rs"]
mod files;
#[path = "ide_terminal_evidence.rs"]
mod terminal_evidence;
pub(crate) use files::NativeFileCompletion;
pub use files::*;
use terminal_evidence::{TerminalEvidence, TerminalEvidenceView};
#[path = "ide_terminal_start.rs"]
mod terminal_start;
use terminal_start::{FailedStart, OriginalStart, SettledFailure};
#[path = "ide_watch.rs"]
mod watch;
pub use watch::*;
#[path = "ide_services.rs"]
mod services;
pub use services::*;

const FILE_LIMIT: usize = 1024 * 1024;
const ENTRY_LIMIT: usize = 2000;
const SEARCH_FILES: usize = 5000;
const SEARCH_BYTES: usize = 32 * 1024 * 1024;
const SEARCH_MATCHES: usize = 300;
const OUTPUT_LIMIT: usize = 1024 * 1024;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    #[serde(default)]
    pub working_copy: Option<codeswitch_orchestrator::working_copy::WorkingCopyBinding>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRequest {
    #[serde(flatten)]
    pub scope: Scope,
    #[serde(default)]
    pub path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    #[serde(flatten)]
    pub scope: Scope,
    pub path: String,
    pub content: String,
    pub expected_version: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    #[serde(flatten)]
    pub scope: Scope,
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    project_id: Uuid,
    path: String,
    content: String,
    version: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    name: String,
    path: String,
    kind: String,
    size: u64,
    version: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryView {
    project_id: Uuid,
    path: String,
    entries: Vec<Entry>,
    truncated: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    path: String,
    line: usize,
    column: usize,
    text: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchView {
    project_id: Uuid,
    matches: Vec<SearchMatch>,
    truncated: bool,
}

struct Backend {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _lock: crate::application_lock::ApplicationLockLease,
}
impl Backend {
    fn from_activity(
        resources: &crate::native_activity::resources::Resources,
    ) -> Result<Self, String> {
        Ok(Self {
            service: Arc::clone(resources.service()),
            session: Arc::clone(resources.session()),
            _lock: resources.application_lock().try_clone().map_err(err)?,
        })
    }
    fn open(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Self, String> {
        let r = runtime.lock().map_err(|_| "Workspace is unavailable")?;
        Ok(Self {
            service: Arc::clone(&r.service),
            session: Arc::clone(&r.execution_session),
            _lock: r._application_lock.try_clone().map_err(err)?,
        })
    }
    fn root(&self, scope: &Scope) -> Result<PathBuf, String> {
        Ok(self.resolve(scope)?.root)
    }
    fn resolve(
        &self,
        scope: &Scope,
    ) -> Result<codeswitch_orchestrator::working_copy::ResolvedWorkingCopy, String> {
        let view = self.service.project_catalog(&self.session).map_err(err)?;
        if view.selected_project_id != Some(scope.expected_project_id)
            || view.project_revision != scope.expected_project_revision
        {
            return Err(
                "The selected project changed. Refresh the workspace and try again.".into(),
            );
        }
        if scope
            .working_copy
            .as_ref()
            .is_some_and(|binding| binding.project_id != scope.expected_project_id)
        {
            return Err("Working copy belongs to another project.".into());
        }
        let resolved = self
            .service
            .resolve_working_copy(
                &self.session,
                scope.expected_project_id,
                scope
                    .working_copy
                    .as_ref()
                    .map_or("original", |binding| binding.working_copy_id.as_str()),
            )
            .map_err(err)?;
        if scope
            .working_copy
            .as_ref()
            .is_some_and(|binding| *binding != resolved.binding)
        {
            return Err("Working copy changed. Reopen it before continuing.".into());
        }
        Ok(resolved)
    }
    fn reserve(&self, scope: &Scope) -> Result<DirectChatWriter, String> {
        let resolved = self.resolve(scope)?;
        self.service.reserve_human_working_copy_writer(&self.session, &resolved.binding, Uuid::new_v4()).map_err(|e| format!("Working-copy writes are unavailable. Wait for its agent or Git operation to finish. {e}"))
    }
    fn write<T>(
        &self,
        scope: &Scope,
        write: impl FnOnce(&Path) -> codeswitch_orchestrator::Result<T>,
    ) -> Result<T, String> {
        let resolved = self.resolve(scope)?;
        self.service
            .with_working_copy_file_write(&self.session, &resolved.binding, write)
            .map_err(err)
    }
    fn finish(&self, writer: &DirectChatWriter, settled: bool) -> Result<(), String> {
        self.service
            .finish_direct_chat_writer(&self.session, writer, settled)
            .map_err(err)
    }
}

// Open every component relative to an already-open directory descriptor, with
// O_NOFOLLOW. Canonical-prefix checks alone would allow symlink-swap escapes.
struct Directory(File);
fn component(value: &std::ffi::OsStr) -> Result<CString, String> {
    CString::new(value.as_bytes()).map_err(|_| "Invalid file name".into())
}
fn relative(path: &str, allow_empty: bool) -> Result<Vec<CString>, String> {
    if path.len() > 4096 {
        return Err("Path is too long".into());
    }
    let mut out = Vec::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) if name != ".git" => out.push(component(name)?),
            _ => {
                return Err(
                    "Use a relative project path without parent traversal or Git internals".into(),
                )
            }
        }
    }
    if out.is_empty() && !allow_empty {
        return Err("Choose a project file".into());
    }
    Ok(out)
}
impl Directory {
    fn root(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Project root must be absolute".into());
        }
        let mut dir = Self(
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open("/")
                .map_err(err)?,
        );
        for part in path.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => dir = dir.child(&component(name)?)?,
                _ => return Err("Invalid project root".into()),
            }
        }
        Ok(dir)
    }
    fn child(&self, name: &CStr) -> Result<Self, String> {
        self.open(name, libc::O_RDONLY | libc::O_DIRECTORY, 0)
            .map(Self)
    }
    fn open(&self, name: &CStr, flags: i32, mode: libc::mode_t) -> Result<File, String> {
        // SAFETY: name is a NUL-terminated C string; directory owns its fd.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                mode as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(err(std::io::Error::last_os_error()));
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn at(root: &Path, parts: &[CString]) -> Result<Self, String> {
        let mut dir = Self::root(root)?;
        for part in parts {
            dir = dir.child(part)?;
        }
        Ok(dir)
    }
    fn entries(&self) -> Result<Vec<(String, libc::stat)>, String> {
        let fd = unsafe { libc::dup(self.0.as_raw_fd()) };
        if fd < 0 {
            return Err(err(std::io::Error::last_os_error()));
        }
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            unsafe {
                libc::close(fd);
            }
            return Err(err(std::io::Error::last_os_error()));
        }
        struct Close(*mut libc::DIR);
        impl Drop for Close {
            fn drop(&mut self) {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
        let _close = Close(stream);
        let mut result = Vec::new();
        loop {
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let Ok(text) = name.to_str() else {
                continue;
            };
            if text == "." || text == ".." || text == ".git" {
                continue;
            }
            let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe {
                libc::fstatat(
                    self.0.as_raw_fd(),
                    name.as_ptr(),
                    metadata.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                continue;
            }
            result.push((text.to_owned(), unsafe { metadata.assume_init() }));
            if result.len() > ENTRY_LIMIT {
                break;
            }
        }
        Ok(result)
    }
}
fn parent(root: &Path, path: &str) -> Result<(Directory, CString), String> {
    let mut parts = relative(path, false)?;
    let name = parts.pop().unwrap();
    Ok((Directory::at(root, &parts)?, name))
}
fn read_text(dir: &Directory, name: &CStr) -> Result<String, String> {
    let file = dir.open(name, libc::O_RDONLY, 0)?;
    let meta = file.metadata().map_err(err)?;
    if !meta.is_file() {
        return Err("Only regular text files can be opened".into());
    }
    if meta.len() > FILE_LIMIT as u64 {
        return Err("This file exceeds the 1 MiB editor limit".into());
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() > FILE_LIMIT || bytes.contains(&0) {
        return Err("Binary or oversized files cannot be edited".into());
    }
    String::from_utf8(bytes).map_err(|_| "Only UTF-8 text files can be edited".into())
}
fn version(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}
fn read_file(root: &Path, project_id: Uuid, path: String) -> Result<FileView, String> {
    let (dir, name) = parent(root, &path)?;
    let content = read_text(&dir, &name)?;
    let version = version(&content);
    Ok(FileView {
        project_id,
        path,
        content,
        version,
    })
}
fn save_file(root: &Path, request: SaveRequest) -> Result<FileView, String> {
    if request.content.len() > FILE_LIMIT || request.content.contains('\0') {
        return Err("Only UTF-8 text up to 1 MiB can be saved".into());
    }
    let (dir, name) = parent(root, &request.path)?;
    let old = dir.open(&name, libc::O_RDONLY, 0)?;
    let meta = old.metadata().map_err(err)?;
    if !meta.is_file() || version(&read_text(&dir, &name)?) != request.expected_version {
        return Err(
            "File changed on disk. Reload it before saving; your draft has been kept.".into(),
        );
    }
    let temporary = CString::new(format!(".codeswitch-save-{}", Uuid::new_v4())).unwrap();
    struct Remove<'a>(&'a Directory, &'a CStr);
    impl Drop for Remove<'_> {
        fn drop(&mut self) {
            unsafe {
                libc::unlinkat(self.0 .0.as_raw_fd(), self.1.as_ptr(), 0);
            }
        }
    }
    let mut output = dir.open(
        &temporary,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        (meta.mode() & 0o777) as libc::mode_t,
    )?;
    let _cleanup = Remove(&dir, &temporary);
    // Creation obeys the process umask; restore the existing file's mode.
    if unsafe { libc::fchmod(output.as_raw_fd(), (meta.mode() & 0o777) as libc::mode_t) } != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    output.write_all(request.content.as_bytes()).map_err(err)?;
    output.sync_all().map_err(err)?;
    // Re-open the path immediately before replacement. In-app writers are
    // excluded by the shared admission gate; external editors aren't leased.
    let check = dir
        .open(&name, libc::O_RDONLY, 0)?
        .metadata()
        .map_err(err)?;
    if check.dev() != meta.dev()
        || check.ino() != meta.ino()
        || version(&read_text(&dir, &name)?) != request.expected_version
    {
        return Err(
            "File changed on disk. Reload it before saving; your draft has been kept.".into(),
        );
    }
    if unsafe {
        libc::renameat(
            dir.0.as_raw_fd(),
            temporary.as_ptr(),
            dir.0.as_raw_fd(),
            name.as_ptr(),
        )
    } != 0
    {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(FileView {
        project_id: request.scope.expected_project_id,
        path: request.path,
        version: version(&request.content),
        content: request.content,
    })
}

#[tauri::command]
pub async fn ide_list_directory(
    state: State<'_, DesktopState>,
    request: PathRequest,
) -> Result<DirectoryView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let root = backend.root(&request.scope)?;
        let dir = Directory::at(&root, &relative(&request.path, true)?)?;
        let mut all = dir.entries()?;
        let truncated = all.len() > ENTRY_LIMIT;
        all.truncate(ENTRY_LIMIT);
        let mut entries = all
            .into_iter()
            .map(|(name, meta)| {
                let kind = match meta.st_mode & libc::S_IFMT {
                    libc::S_IFDIR => "directory",
                    libc::S_IFREG => "file",
                    libc::S_IFLNK => "symlink",
                    _ => "other",
                };
                Entry {
                    path: if request.path.is_empty() {
                        name.clone()
                    } else {
                        format!("{}/{name}", request.path)
                    },
                    name,
                    kind: kind.into(),
                    size: meta.st_size.max(0) as u64,
                    version: files::entry_version(&meta),
                }
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            (a.kind != "directory", a.name.to_lowercase())
                .cmp(&(b.kind != "directory", b.name.to_lowercase()))
        });
        backend.root(&request.scope)?;
        Ok(DirectoryView {
            project_id: request.scope.expected_project_id,
            path: request.path,
            entries,
            truncated,
        })
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_read_file(
    state: State<'_, DesktopState>,
    request: PathRequest,
) -> Result<FileView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let root = backend.root(&request.scope)?;
        let view = read_file(&root, request.scope.expected_project_id, request.path)?;
        backend.root(&request.scope)?;
        Ok(view)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_save_file(
    state: State<'_, DesktopState>,
    request: SaveRequest,
) -> Result<FileView, String> {
    if request.content.len() > FILE_LIMIT {
        return Err("File exceeds the editor size limit".into());
    }
    let descriptor = (
        &request.scope,
        &request.path,
        &request.expected_version,
        version(&request.content),
    );
    let workbench::Admission::New(pending) = workbench::admit(
        &state.native_activity,
        Family::FileSave,
        Uuid::new_v4(),
        request.scope.expected_project_id,
        &descriptor,
    )?
    else {
        return Err("Original editor save is already retained".into());
    };
    let activity = pending.bind_runtime(&state.startup.runtime()?)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let backend = Backend::from_activity(activity.resources())?;
            let scope = request.scope.clone();
            backend.write(&scope, |root| {
                save_file(root, request).map_err(codeswitch_orchestrator::Error::InvalidState)
            })
        })();
        activity.returned()?;
        result
    })
    .await
    .map_err(|_| "Save reply was interrupted. Reload the file before retrying.".to_string())?
}
fn search(root: &Path, request: &SearchRequest) -> Result<SearchView, String> {
    if request.query.is_empty() || request.query.len() > 256 || request.query.contains('\n') {
        return Err("Enter a single-line query of 1 to 256 bytes".into());
    }
    let query = if request.case_sensitive {
        request.query.clone()
    } else {
        request.query.to_lowercase()
    };
    let mut pending = VecDeque::from([(String::new(), Directory::root(root)?)]);
    let mut matches = Vec::new();
    let mut files = 0;
    let mut bytes = 0;
    let started = Instant::now();
    let mut truncated = false;
    'scan: while let Some((prefix, dir)) = pending.pop_front() {
        let entries = dir.entries()?;
        truncated |= entries.len() > ENTRY_LIMIT;
        for (name, meta) in entries.into_iter().take(ENTRY_LIMIT) {
            if files >= SEARCH_FILES
                || bytes >= SEARCH_BYTES
                || matches.len() >= SEARCH_MATCHES
                || started.elapsed() > Duration::from_secs(3)
            {
                truncated = true;
                break 'scan;
            }
            let c = CString::new(name.as_bytes()).map_err(err)?;
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            match meta.st_mode & libc::S_IFMT {
                libc::S_IFDIR => {
                    if !["node_modules", "target", "dist", "build", ".git", ".next"]
                        .contains(&name.as_str())
                    {
                        if pending.len() >= 512 || path.matches('/').count() >= 24 {
                            truncated = true;
                        } else if let Ok(child) = dir.child(&c) {
                            pending.push_back((path, child));
                        } else {
                            truncated = true;
                        }
                    }
                }
                libc::S_IFREG => {
                    files += 1;
                    let Ok(content) = read_text(&dir, &c) else {
                        continue;
                    };
                    bytes += content.len();
                    for (line, text) in content.lines().enumerate() {
                        if let Some(column) = search_column(text, &query, request.case_sensitive) {
                            matches.push(SearchMatch {
                                path: path.clone(),
                                line: line + 1,
                                column,
                                text: text.chars().take(500).collect(),
                            });
                            if matches.len() >= SEARCH_MATCHES {
                                truncated = true;
                                break 'scan;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(SearchView {
        project_id: request.scope.expected_project_id,
        matches,
        truncated,
    })
}
// Monaco columns count UTF-16 code units. Unicode lowercase expansion must not
// move the selected position away from its original source character.
fn search_column(text: &str, query: &str, case_sensitive: bool) -> Option<usize> {
    if case_sensitive {
        return text
            .find(query)
            .map(|at| text[..at].encode_utf16().count() + 1);
    }
    let at = text.to_lowercase().find(query)?;
    let mut bytes = 0;
    let mut column = 1;
    for character in text.chars() {
        bytes += character.to_lowercase().map(char::len_utf8).sum::<usize>();
        if bytes > at {
            return Some(column);
        }
        column += character.len_utf16();
    }
    None
}
#[tauri::command]
pub async fn ide_search(
    state: State<'_, DesktopState>,
    request: SearchRequest,
) -> Result<SearchView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        let root = backend.root(&request.scope)?;
        let view = search(&root, &request)?;
        backend.root(&request.scope)?;
        Ok(view)
    })
    .await
    .map_err(err)?
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHistoryView {
    project_id: Uuid,
    working_copy: codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    repository_id: String,
    #[serde(flatten)]
    page: codeswitch_workspace::source_control::HistoryPage,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHistoryRequest {
    #[serde(flatten)]
    scope: Scope,
    #[serde(default)]
    cursor: Option<codeswitch_workspace::source_control::HistoryCursor>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreesView {
    project_id: Uuid,
    working_copies: Vec<codeswitch_workspace::source_control::ScmWorkingCopy>,
}
fn history(
    root: &Path,
    cursor: Option<&codeswitch_workspace::source_control::HistoryCursor>,
) -> Result<(String, codeswitch_workspace::source_control::HistoryPage), String> {
    let engine = codeswitch_workspace::source_control::GitEngine::discover().map_err(err)?;
    let repository = engine.open(root).map_err(err)?;
    let page = engine.history_page(&repository, cursor, 100).map_err(err)?;
    Ok((repository.id().to_owned(), page))
}
fn bound_history(backend: &Backend, request: &GitHistoryRequest) -> Result<GitHistoryView, String> {
    let resolved = backend.resolve(&request.scope)?;
    let (repository_id, page) = history(&resolved.root, request.cursor.as_ref())?;
    let current = backend.resolve(&request.scope)?;
    if current.binding != resolved.binding || current.root != resolved.root {
        return Err("Working copy changed. Refresh history before continuing.".into());
    }
    Ok(GitHistoryView {
        project_id: request.scope.expected_project_id,
        working_copy: resolved.binding,
        repository_id,
        page,
    })
}
#[tauri::command]
pub async fn ide_git_history(
    state: State<'_, DesktopState>,
    request: GitHistoryRequest,
) -> Result<GitHistoryView, String> {
    let workbench::Admission::New(pending) = workbench::admit(
        &state.native_activity,
        Family::ScmInspection,
        Uuid::new_v4(),
        request.scope.expected_project_id,
        &("history", &request.scope, &request.cursor),
    )?
    else {
        return Err("Original Git inspection is already retained".into());
    };
    let activity = pending.bind_runtime(&state.startup.runtime()?)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let backend = Backend::from_activity(activity.resources())?;
            bound_history(&backend, &request)
        })();
        activity.returned()?;
        result
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_worktrees(
    state: State<'_, DesktopState>,
    request: Scope,
) -> Result<WorktreesView, String> {
    let workbench::Admission::New(pending) = workbench::admit(
        &state.native_activity,
        Family::ScmInspection,
        Uuid::new_v4(),
        request.expected_project_id,
        &("worktrees", &request),
    )?
    else {
        return Err("Original Git inspection is already retained".into());
    };
    let activity = pending.bind_runtime(&state.startup.runtime()?)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let backend = Backend::from_activity(activity.resources())?;
            bound_worktrees(&backend, &request)
        })();
        activity.returned()?;
        result
    })
    .await
    .map_err(err)?
}

fn bound_worktrees(backend: &Backend, request: &Scope) -> Result<WorktreesView, String> {
    let resolved = backend.resolve(request)?;
    let working_copies = backend
        .service
        .source_control_working_copies(
            &backend.session,
            &codeswitch_orchestrator::source_control::ScmScope {
                expected_project_id: request.expected_project_id,
                expected_project_revision: request.expected_project_revision,
                repository_id: "original".into(),
            },
        )
        .map_err(err)?;
    let current = backend.resolve(request)?;
    if current.binding != resolved.binding || current.root != resolved.root {
        return Err("Working copy changed. Refresh working copies before continuing.".into());
    }
    Ok(WorktreesView {
        project_id: request.expected_project_id,
        working_copies,
    })
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStart {
    pub request_id: Uuid,
    #[serde(flatten)]
    pub scope: Scope,
    pub rows: u16,
    pub cols: u16,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRequest {
    pub project_id: Uuid,
    pub session_id: Uuid,
    #[serde(default)]
    pub after_sequence: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalWrite {
    #[serde(flatten)]
    pub session: TerminalRequest,
    pub data: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResize {
    #[serde(flatten)]
    pub session: TerminalRequest,
    pub rows: u16,
    pub cols: u16,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalView {
    project_id: Uuid,
    session_id: Uuid,
    root_path: String,
    binding: codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    phase: String,
    output: String,
    next_sequence: u64,
    reset: bool,
    message: Option<String>,
    observation: TerminalObservation,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<TerminalEvidenceView>,
}
/// Process observations describe the PTY shell only, never the commands typed into it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TerminalObservation {
    started_at_ms: u64,
    ended_at_ms: Option<u64>,
    duration_ms: Option<u64>,
    exit_code: Option<u32>,
    signal: Option<String>,
    command_coverage: &'static str,
    output_coverage: &'static str,
}
impl TerminalObservation {
    fn started() -> Result<Self, String> {
        Ok(Self {
            started_at_ms: terminal_timestamp_ms()?,
            ended_at_ms: None,
            duration_ms: None,
            exit_code: None,
            signal: None,
            command_coverage: "unstructured",
            output_coverage: "partial",
        })
    }
    fn observed_leader_exit(&mut self, info: &libc::siginfo_t, started: Instant) {
        self.ended_at_ms = terminal_timestamp_ms().ok();
        self.duration_ms = u64::try_from(started.elapsed().as_millis()).ok();
        let raw = match info.si_code {
            libc::CLD_EXITED => info.si_status << 8,
            libc::CLD_KILLED => info.si_status,
            libc::CLD_DUMPED => info.si_status | 0x80,
            _ => return,
        };
        self.exited(&std::process::ExitStatus::from_raw(raw).into());
    }
    fn exited(&mut self, status: &portable_pty::ExitStatus) {
        self.signal = status.signal().map(str::to_owned);
        // portable-pty assigns code 1 to signal exits; it is not an observed exit code.
        self.exit_code = self.signal.is_none().then(|| status.exit_code());
    }
}
fn terminal_timestamp_ms() -> Result<u64, String> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(err)?
            .as_millis(),
    )
    .map_err(err)
}
struct TerminalOutput {
    chunks: VecDeque<(u64, String)>,
    bytes: usize,
    sequence: u64,
    phase: String,
    message: Option<String>,
    observation: TerminalObservation,
    evidence: Option<TerminalEvidenceView>,
}
impl TerminalOutput {
    fn finish(&mut self, observation: TerminalObservation, ownership_unknown: bool) {
        self.observation = observation;
        self.phase = if ownership_unknown {
            "unknown"
        } else {
            "exited"
        }
        .into();
        self.message = Some(if ownership_unknown {
            "Terminal ownership could not be confirmed as ended. Project writes remain fenced for recovery."
        } else {
            "Terminal exited. Project writes are available."
        }.into());
    }
    fn append(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.sequence += 1;
        self.bytes += text.len();
        self.chunks.push_back((self.sequence, text));
        while self.bytes > OUTPUT_LIMIT {
            if let Some((_, text)) = self.chunks.pop_front() {
                self.bytes -= text.len();
            } else {
                break;
            }
        }
    }
}
struct Terminal {
    activity: Option<Arc<workbench::Retained>>,
    metadata_enqueued: AtomicUsize,
    metadata_retained: AtomicUsize,
    metadata_failed: AtomicBool,
    pending_evidence: Mutex<Option<TerminalEvidence>>,
    settlement_confirmed: AtomicBool,
    original_scope: Scope,
    original_rows: u16,
    original_cols: u16,
    core_instance: Uuid,
    core_generation: u64,
    project_id: Uuid,
    request_id: Uuid,
    binding: codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    id: Uuid,
    root: PathBuf,
    output: Mutex<TerminalOutput>,
    input: Mutex<Box<dyn Write + Send>>,
    pty: Mutex<Box<dyn MasterPty + Send>>,
    stop: Arc<AtomicBool>,
    done: AtomicBool,
}
impl Terminal {
    fn view(&self, after: u64) -> Result<TerminalView, String> {
        let output = self
            .output
            .lock()
            .map_err(|_| "Terminal output is unavailable")?;
        let reset = after > output.sequence
            || output
                .chunks
                .front()
                .is_some_and(|(n, _)| after.saturating_add(1) < *n);
        Ok(TerminalView {
            project_id: self.project_id,
            session_id: self.id,
            root_path: self.root.to_string_lossy().into_owned(),
            binding: self.binding.clone(),
            phase: output.phase.clone(),
            output: output
                .chunks
                .iter()
                .filter(|(n, _)| reset || *n > after)
                .map(|(_, s)| s.as_str())
                .collect(),
            next_sequence: output.sequence,
            reset,
            message: output.message.clone(),
            observation: output.observation.clone(),
            evidence: output.evidence.clone(),
        })
    }
    fn evidence_pending(&self) -> bool {
        self.metadata_failed.load(Ordering::SeqCst)
            || self.metadata_enqueued.load(Ordering::SeqCst)
                > self.metadata_retained.load(Ordering::SeqCst)
            || self
                .output
                .lock()
                .map(|output| {
                    output
                        .evidence
                        .as_ref()
                        .is_some_and(|evidence| evidence.persistence == "pending")
                })
                .unwrap_or(true)
    }
    fn publish_evidence_view(&self, evidence: TerminalEvidenceView) {
        self.update_evidence_view(evidence, false);
    }
    fn awaiting_original_metadata_recovery(&self) -> bool {
        self.output
            .lock()
            .map(|output| {
                output.phase == "unknown"
                    && output
                        .evidence
                        .as_ref()
                        .is_some_and(|evidence| evidence.persistence == "pending")
            })
            .unwrap_or(true)
    }
    fn update_evidence_view(&self, mut evidence: TerminalEvidenceView, original_retry: bool) {
        if let Ok(mut output) = self.output.lock() {
            // Sample queue counters under the same lock used when publishing a
            // newly queued observation. A late receipt cannot hide new work.
            let pending = self
                .metadata_enqueued
                .load(Ordering::SeqCst)
                .saturating_sub(self.metadata_retained.load(Ordering::SeqCst));
            if pending > 0 || self.metadata_failed.load(Ordering::SeqCst) {
                evidence.persistence = "pending";
                evidence.pending_observations = evidence.pending_observations.max(pending);
                evidence
                    .detail
                    .get_or_insert_with(|| "Original native metadata is not fully retained".into());
            }
            // Keep the published pending receipt stable after an unknown result,
            // including partial async progress. The exact original retry must
            // deliver the advanced receipt together with fully retained metadata.
            if output.phase == "unknown"
                && output
                    .evidence
                    .as_ref()
                    .is_some_and(|old| old.persistence == "pending")
                && (!original_retry || evidence.persistence != "retained")
            {
                return;
            }
            output.evidence = Some(evidence);
        }
    }
    fn flush_original_metadata(&self) -> Result<(), String> {
        let mut owner = self
            .pending_evidence
            .lock()
            .map_err(|_| "Original terminal metadata is unavailable")?;
        if let Some(evidence) = owner.as_mut() {
            let result = evidence.flush_pending();
            if !evidence.pending() && !self.metadata_failed.load(Ordering::SeqCst) {
                self.metadata_retained.store(
                    self.metadata_enqueued.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
            }
            self.update_evidence_view(evidence.view(), true);
            if !evidence.pending() && !self.metadata_failed.load(Ordering::SeqCst) {
                *owner = None;
            }
            result?;
        }
        let mut output = self
            .output
            .lock()
            .map_err(|_| "Terminal output is unavailable")?;
        if self.done.load(Ordering::SeqCst)
            && self.settlement_confirmed.load(Ordering::SeqCst)
            && !self.metadata_failed.load(Ordering::SeqCst)
            && self.metadata_enqueued.load(Ordering::SeqCst)
                == self.metadata_retained.load(Ordering::SeqCst)
            && output
                .evidence
                .as_ref()
                .is_some_and(|evidence| evidence.persistence == "retained")
        {
            output.phase = "exited".into();
            output.message = Some("Original process metadata retained. The native terminal owner already confirmed settlement.".into());
        }
        Ok(())
    }
    fn active(&self) -> bool {
        !self.done.load(Ordering::SeqCst)
    }
}
pub struct IdeWorkspaceBroker {
    activity: Option<Arc<crate::native_activity::NativeActivity>>,
    sessions: Mutex<BTreeMap<Uuid, Arc<Terminal>>>,
    starts: Mutex<BTreeMap<(Uuid, Uuid), Arc<OriginalStart>>>,
    settled_failures: Mutex<BTreeMap<(Uuid, Uuid), SettledFailure>>,
    start_sequence: AtomicUsize,
    observed: Mutex<BTreeMap<(Uuid, Uuid), std::sync::Weak<Terminal>>>,
    closing: AtomicBool,
}
impl IdeWorkspaceBroker {
    pub(crate) fn with_activity(activity: Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            activity: Some(activity),
            sessions: Mutex::new(BTreeMap::new()),
            starts: Mutex::new(BTreeMap::new()),
            settled_failures: Mutex::new(BTreeMap::new()),
            start_sequence: AtomicUsize::new(0),
            observed: Mutex::new(BTreeMap::new()),
            closing: AtomicBool::new(false),
        }
    }
    fn input_activity(
        &self,
        project: Uuid,
        request: &impl Serialize,
    ) -> Result<workbench::Pending, String> {
        let ledger = self
            .activity
            .as_ref()
            .ok_or("Original terminal activity is unavailable")?;
        match workbench::admit(
            ledger,
            Family::TerminalInput,
            Uuid::new_v4(),
            project,
            request,
        )? {
            workbench::Admission::New(pending) => Ok(pending),
            workbench::Admission::Existing => {
                Err("Original terminal input is already retained".into())
            }
        }
    }
}
// Legacy PTY/process fixtures remain independent of desktop setup. Production
// has only `with_activity`, supplied with the actual setup-owned ledger.
#[cfg(test)]
impl Default for IdeWorkspaceBroker {
    fn default() -> Self {
        let mut value = Self::with_activity(crate::native_activity::NativeActivity::new());
        value.activity = None;
        value
    }
}
fn size(rows: u16, cols: u16) -> Result<PtySize, String> {
    if !(2..=300).contains(&rows) || !(10..=500).contains(&cols) {
        return Err("Terminal size is out of range".into());
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}
fn shell() -> PathBuf {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/zsh"))
}
struct OriginalInspection {
    history: Option<codeswitch_orchestrator::native_process_evidence::NativeProcessHistory>,
    terminal: Option<Arc<Terminal>>,
    live_owner_matches: bool,
}
impl IdeWorkspaceBroker {
    fn session(&self, request: &TerminalRequest) -> Result<Arc<Terminal>, String> {
        self.observed
            .lock()
            .map_err(|_| "Terminal observations are unavailable")?
            .values()
            .filter_map(std::sync::Weak::upgrade)
            .find(|s| s.id == request.session_id && s.project_id == request.project_id)
            .ok_or_else(|| "This terminal does not belong to the requested project".into())
    }
    fn inspect_original(
        &self,
        backend: &Backend,
        project: Uuid,
        request: Uuid,
    ) -> Result<OriginalInspection, String> {
        let Some((history, live_owner_matches)) = backend
            .service
            .inspect_native_process_request(&backend.session, project, request)
            .map_err(err)?
        else {
            return Ok(OriginalInspection {
                history: None,
                terminal: None,
                live_owner_matches: false,
            });
        };
        let terminal = if live_owner_matches {
            self.observed
                .lock()
                .map_err(|_| "Terminal observations are unavailable")?
                .get(&(project, request))
                .and_then(std::sync::Weak::upgrade)
                .filter(|terminal| {
                    terminal.id == history.intent.process_run_id
                        && terminal.project_id == project
                        && terminal.request_id == request
                        && terminal.binding == history.intent.descriptor.binding
                        && terminal.core_instance == backend.session.instance()
                        && terminal.core_generation == backend.session.generation()
                        && history.intent.descriptor.kind == NativeProcessKind::PtyShell
                        && history
                            .intent
                            .descriptor
                            .native_service_session_id
                            .is_none()
                })
        } else {
            None
        };
        Ok(OriginalInspection {
            history: Some(history),
            terminal,
            live_owner_matches,
        })
    }
    fn inspect_request(
        &self,
        backend: &Backend,
        request: TerminalRequestInspectInput,
    ) -> Result<TerminalRequestInspectResult, String> {
        let OriginalInspection {
            history,
            terminal,
            live_owner_matches,
        } = self.inspect_original(backend, request.project_id, request.request_id)?;
        let failed_start_settled = live_owner_matches
            && terminal.is_none()
            && history.as_ref().is_some_and(|history| {
                history.live_core_matches
                    && !history.observation_pending
                    && matches!(history.phase.as_str(), "launchNotStarted" | "spawnFailed")
            })
            && self.failed_start_is_settled(
                backend,
                history.as_ref().expect("failed history checked above"),
            )?;
        Ok(TerminalRequestInspectResult {
            failed_start_settled,
            project_id: request.project_id,
            request_id: request.request_id,
            history,
            terminal: terminal.map(|terminal| terminal.view(0)).transpose()?,
            execution_available: false,
        })
    }
    fn stop_original(
        &self,
        request: TerminalRequestInspectInput,
    ) -> Result<TerminalRequestStopResult, String> {
        if request.project_id.is_nil() || request.request_id.is_nil() {
            return Err("Original terminal request identity is required".into());
        }
        // This registry exists before Backend/Store waits. Never acquire a
        // launch, output, metadata or child lock on the cancellation path.
        let original = self
            .starts
            .lock()
            .map_err(|_| "Terminal startup registry is unavailable")?
            .get(&(request.project_id, request.request_id))
            .cloned();
        if let Some(original) = original {
            original.request_stop();
            return Ok(TerminalRequestStopResult {
                project_id: request.project_id,
                request_id: request.request_id,
                found: true,
                stop_requested: true,
                execution_available: false,
            });
        }
        let terminal = self
            .observed
            .lock()
            .map_err(|_| "Terminal observations are unavailable")?
            .get(&(request.project_id, request.request_id))
            .and_then(std::sync::Weak::upgrade);
        let stop_requested = terminal.as_ref().is_some_and(|terminal| terminal.active());
        if stop_requested {
            terminal
                .as_ref()
                .unwrap()
                .stop
                .store(true, Ordering::SeqCst);
        }
        Ok(TerminalRequestStopResult {
            project_id: request.project_id,
            request_id: request.request_id,
            found: terminal.is_some(),
            stop_requested,
            execution_available: false,
        })
    }
    fn recover_original(
        &self,
        backend: &Backend,
        request: &TerminalStart,
        command: Option<(&String, &[String])>,
    ) -> Result<Option<TerminalView>, String> {
        let OriginalInspection {
            history, terminal, ..
        } = self.inspect_original(
            backend,
            request.scope.expected_project_id,
            request.request_id,
        )?;
        let Some(history) = history else {
            return Ok(None);
        };
        let descriptor = &history.intent.descriptor;
        if descriptor.kind != NativeProcessKind::PtyShell
            || descriptor.original_project_revision != request.scope.expected_project_revision
            || request
                .scope
                .working_copy
                .as_ref()
                .is_some_and(|binding| binding != &descriptor.binding)
            || command.is_some_and(|(program, args)| {
                program != &descriptor.program || args != descriptor.args
            })
        {
            return Err("Terminal request already names different original input".into());
        }
        let terminal = terminal.ok_or_else(|| format!("Terminal request was already retained as process {}. Inspect its history; this request will not launch again.", history.intent.process_run_id))?;
        if terminal.original_scope.expected_project_id != request.scope.expected_project_id
            || terminal.original_scope.expected_project_revision
                != request.scope.expected_project_revision
            || terminal.original_scope.working_copy != request.scope.working_copy
            || terminal.original_rows != request.rows
            || terminal.original_cols != request.cols
        {
            return Err(
                "Terminal request already names different original input or dimensions".into(),
            );
        }
        terminal.flush_original_metadata()?;
        terminal.view(0).map(Some)
    }
    #[cfg(test)]
    fn start(&self, backend: Backend, request: TerminalStart) -> Result<TerminalView, String> {
        let (original, fresh) = self.register_start(&request, None)?;
        self.start_registered(backend, request, original, fresh, None)
    }
    fn start_registered(
        &self,
        backend: Backend,
        request: TerminalStart,
        original: Arc<OriginalStart>,
        fresh: bool,
        command: Option<CommandBuilder>,
    ) -> Result<TerminalView, String> {
        let result = (|| {
            if !fresh {
                if let Some(command) = &command {
                    let argv = command_argv(command)?;
                    let (program, args) =
                        argv.split_first().ok_or("Terminal command is missing")?;
                    if let Some(view) =
                        self.recover_original(&backend, &request, Some((program, args)))?
                    {
                        return Ok(view);
                    }
                }
                let inspected = self.recover_request(&backend, request)?;
                return inspected.terminal.ok_or_else(|| {
                    let detail = original.retained.try_lock().ok().and_then(|failed| failed.as_ref().map(|failed| failed.detail.clone()));
                    format!("Original terminal request will not launch again; inspect its retained history. {}", detail.unwrap_or_default())
                });
            }
            // Cancellation of a provisional lookup cannot change a historical
            // request. History is classified before any fresh preparation.
            if let Some(view) = self.recover_original(&backend, &request, None)? {
                return Ok(view);
            }
            let command = command.unwrap_or_else(|| {
                let mut command = CommandBuilder::new(shell());
                command.arg("-l");
                command
            });
            self.start_command_registered(backend, request, command, &original)
        })();
        if fresh {
            original.finished.store(true, Ordering::SeqCst);
        }
        result
    }
    #[cfg(test)]
    fn start_command(
        &self,
        backend: Backend,
        request: TerminalStart,
        command: CommandBuilder,
    ) -> Result<TerminalView, String> {
        let argv = command_argv(&command)?;
        let (original, fresh) = self.register_start(&request, Some(argv))?;
        self.start_registered(backend, request, original, fresh, Some(command))
    }
    fn start_command_registered(
        &self,
        backend: Backend,
        request: TerminalStart,
        mut command: CommandBuilder,
        original: &Arc<OriginalStart>,
    ) -> Result<TerminalView, String> {
        let dimensions = size(request.rows, request.cols)?;
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "Terminal registry is unavailable")?;
        if self.closing.load(Ordering::SeqCst) {
            return Err("CodeSwitchOS is closing".into());
        }
        let argv = command_argv(&command)?;
        let (program, args) = argv.split_first().ok_or("Terminal command is missing")?;
        if let Some(original) = self.recover_original(&backend, &request, Some((program, args)))? {
            return Ok(original);
        }
        let resolved = backend.resolve(&request.scope)?;
        original.bind(&resolved.binding);
        let root = resolved.root;
        let descriptor = PrepareNativeProcess {
            request_id: request.request_id,
            project_id: request.scope.expected_project_id,
            original_project_revision: request.scope.expected_project_revision,
            binding: resolved.binding.clone(),
            kind: NativeProcessKind::PtyShell,
            canonical_cwd: root.to_str().ok_or("Terminal cwd must be UTF-8")?.into(),
            program: program.clone(),
            args: args.to_vec(),
            definition: None,
            native_service_session_id: None,
        };
        if let Some(existing) = sessions
            .values()
            .find(|s| s.binding == resolved.binding && (s.active() || s.evidence_pending()))
        {
            // Returning another request's terminal would acknowledge this request
            // without retaining its identity. A later exact retry could then spawn.
            // Retain a separate no-launch result before rejecting the conflict.
            let mut evidence = TerminalEvidence::prepare(&backend, &descriptor)?;
            let detail = format!(
                "Terminal process {} is already active in this working copy; this request was not launched",
                existing.id
            );
            let retained = evidence.record(NativeProcessData::LaunchNotStarted {
                detail: detail.clone(),
            });
            let message = format!("{detail}. Inspect retained process {}.", evidence.run_id());
            let detail = retained
                .err()
                .map_or(message.clone(), |pending| format!("{message} {pending}"));
            original.retain_failure(FailedStart {
                backend,
                evidence: Some(evidence),
                writer: None,
                child: None,
                no_child_proven: true,
                detail: detail.clone(),
            });
            return Err(detail);
        }
        if self.pending_start_in_copy(&request, &resolved.binding)? {
            let mut evidence = TerminalEvidence::prepare(&backend, &descriptor)?;
            let detail = "An original terminal request in this working copy still requires recovery; this request was not launched".to_string();
            let _ = evidence.record(NativeProcessData::LaunchNotStarted {
                detail: detail.clone(),
            });
            original.retain_failure(FailedStart {
                backend,
                evidence: Some(evidence),
                writer: None,
                child: None,
                no_child_proven: true,
                detail: detail.clone(),
            });
            return Err(detail);
        }
        sessions.retain(|_, s| s.active() || s.evidence_pending());
        if sessions.len() >= 8 {
            return Err("Stop an existing terminal before opening another".into());
        }
        let mut evidence = TerminalEvidence::prepare(&backend, &descriptor)?;
        if original.cancelled() {
            let detail = "Original terminal request was cancelled before spawn".to_string();
            let _ = evidence.record(NativeProcessData::LaunchNotStarted {
                detail: detail.clone(),
            });
            original.retain_failure(FailedStart {
                backend,
                evidence: Some(evidence),
                writer: None,
                child: None,
                no_child_proven: true,
                detail: detail.clone(),
            });
            return Err(detail);
        }
        let writer = match backend
            .service
            .reserve_human_working_copy_writer(
                &backend.session,
                &resolved.binding,
                evidence.run_id(),
            )
            .map_err(err)
        {
            Ok(writer) => writer,
            Err(error) => {
                let retained = evidence.record(NativeProcessData::LaunchNotStarted {
                    detail: error.clone(),
                });
                let detail = retained
                    .err()
                    .map_or(error.clone(), |pending| format!("{error}; {pending}"));
                original.retain_failure(FailedStart {
                    backend,
                    evidence: Some(evidence),
                    writer: None,
                    child: None,
                    no_child_proven: true,
                    detail: detail.clone(),
                });
                return Err(detail);
            }
        };
        let setup = (|| {
            writer.verify().map_err(err)?;
            let pair = native_pty_system().openpty(dimensions).map_err(err)?;
            command.cwd(&root);
            command.env("TERM", "xterm-256color");
            command.env("COLORTERM", "truecolor");
            command.env("TERM_PROGRAM", "CodeSwitchOS");
            let reader = pair.master.try_clone_reader().map_err(err)?;
            let input = pair.master.take_writer().map_err(err)?;
            let read_fd = pair.master.as_raw_fd();
            if let Some(fd) = read_fd {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                if flags < 0
                    || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
                {
                    return Err("Terminal I/O could not be bounded before spawn".into());
                }
            }
            let output_worker = prepare_output_worker()?;
            let control_worker = prepare_control_worker(Arc::clone(original))?;
            evidence.record(NativeProcessData::LaunchIssued)?;
            writer.verify().map_err(err)?;
            let observation = TerminalObservation::started()?;
            Ok::<_, String>((
                pair,
                reader,
                input,
                read_fd,
                output_worker,
                control_worker,
                observation,
            ))
        })();
        let (pair, reader, input, read_fd, output_worker, control_worker, observation) = match setup
        {
            Ok(setup) => setup,
            Err(error) => {
                // Capture the actual no-spawn observation once even when the
                // preceding LaunchIssued append still needs exact redelivery.
                let _ = evidence.record(NativeProcessData::LaunchNotStarted {
                    detail: error.clone(),
                });
                let settled = backend.finish(&writer, true);
                original.retain_failure(FailedStart {
                    backend,
                    evidence: Some(evidence),
                    writer: settled.is_err().then_some(writer),
                    child: None,
                    no_child_proven: true,
                    detail: error.clone(),
                });
                return Err(error);
            }
        };
        let terminal = Arc::new(Terminal {
            activity: original.activity.clone(),
            metadata_enqueued: AtomicUsize::new(0), metadata_retained: AtomicUsize::new(0),
            metadata_failed: AtomicBool::new(false), pending_evidence: Mutex::new(None),
            settlement_confirmed: AtomicBool::new(false), original_scope: request.scope.clone(),
            original_rows: request.rows, original_cols: request.cols,
            core_instance: backend.session.instance(), core_generation: backend.session.generation(),
            project_id: request.scope.expected_project_id, request_id: request.request_id,
            binding: resolved.binding, id: evidence.run_id(), root,
            output: Mutex::new(TerminalOutput { chunks: VecDeque::new(), bytes: 0, sequence: 0,
                phase: "running".into(), message: Some("Local shell in this working copy. Agent and Git writes wait until this session stops.".into()),
                observation, evidence: Some(evidence.view()) }), input: Mutex::new(input),
            pty: Mutex::new(pair.master), stop: Arc::clone(&original.stop), done: AtomicBool::new(false),
        });
        // This private owner is not an attachable Terminal until spawn returns.
        original.retain_terminal(Arc::clone(&terminal));
        let mut metadata =
            match terminal_evidence::try_start_delivery(Arc::clone(&terminal), evidence) {
                Ok(metadata) => metadata,
                Err(error) => {
                    // The failed metadata worker leaves the actual evidence owner in
                    // pending_evidence; no child exists and no observations are invented.
                    if let Ok(mut pending) = terminal.pending_evidence.lock() {
                        if let Some(evidence) = pending.as_mut() {
                            let _ = evidence.record(NativeProcessData::LaunchNotStarted {
                                detail: error.clone(),
                            });
                            terminal.publish_evidence_view(evidence.view());
                        }
                    }
                    let settled = backend.finish(&writer, true);
                    terminal.done.store(true, Ordering::SeqCst);
                    original.retain_failure(FailedStart {
                        backend,
                        evidence: None,
                        writer: settled.is_err().then_some(writer),
                        child: None,
                        no_child_proven: true,
                        detail: error.clone(),
                    });
                    return Err(error);
                }
            };
        let started = Instant::now();
        // The slot is acquired before the only cancellation-vs-spawn boundary.
        // Child ownership goes into that slot immediately on return from spawn.
        let mut launch = original
            .launch
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut spawn_attempted = false;
        let spawned = original.commit_spawn().and_then(|()| {
            if self.closing.load(Ordering::SeqCst) {
                return Err("CodeSwitchOS closed before the original terminal spawn".into());
            }
            spawn_attempted = true;
            pair.slave.spawn_command(command).map_err(err)
        });
        let child = match spawned {
            Ok(child) => child,
            Err(error) => {
                let data = if spawn_attempted {
                    NativeProcessData::SpawnFailed {
                        detail: error.clone(),
                    }
                } else {
                    NativeProcessData::LaunchNotStarted {
                        detail: error.clone(),
                    }
                };
                let _ = metadata.observe(data);
                let _ = metadata.finish_before_launch();
                let settled = backend.finish(&writer, true);
                terminal.done.store(true, Ordering::SeqCst);
                original.retain_failure(FailedStart {
                    backend,
                    evidence: None,
                    writer: settled.is_err().then_some(writer),
                    child: None,
                    no_child_proven: true,
                    detail: error.clone(),
                });
                return Err(error);
            }
        };
        let pid = child.process_id().map(|pid| pid as i32);
        *launch = Some(TerminalLaunch {
            backend,
            writer,
            child,
            terminal: Arc::clone(&terminal),
            metadata,
            started,
            pid,
        });
        let started_at_ms = terminal
            .output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .observation
            .started_at_ms;
        let _ = launch
            .as_mut()
            .unwrap()
            .metadata
            .observe(NativeProcessData::SpawnObserved { started_at_ms });
        drop(launch);
        drop(pair.slave);
        {
            let mut observed = self
                .observed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            observed.retain(|_, terminal| terminal.strong_count() > 0);
            observed.insert(
                (terminal.project_id, terminal.request_id),
                Arc::downgrade(&terminal),
            );
        }
        sessions.insert(terminal.id, Arc::clone(&terminal));
        if output_worker
            .send((Arc::clone(&terminal), reader, read_fd))
            .is_err()
        {
            original.request_stop();
        }
        if !original.deliver_control(control_worker) {
            original.request_stop();
            if let Ok(mut output) = terminal.output.lock() {
                output.phase = "unknown".into();
                output.message = Some("Original terminal control handoff failed; native child ownership is retained for recovery".into());
                if let Some(evidence) = output.evidence.as_mut() {
                    evidence.persistence = "pending";
                    evidence.detail = Some(
                        "Original native control and final observation require recovery".into(),
                    );
                }
            }
            // Publish the frozen pending view before shutdown/recovery can admit
            // the cleanup waiter; its final observation must advance that receipt.
            original.publish_handoff_failure();
            return Err("Original terminal control handoff failed; inspect and recover the original request".into());
        }
        terminal.view(0)
    }
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let originals = self
            .starts
            .lock()
            .map(|requests| requests.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for original in &originals {
            original.request_stop();
            let _ = original.resume_retained_cleanup();
        }
        let all = self
            .observed
            .lock()
            .map(|s| {
                s.values()
                    .filter_map(std::sync::Weak::upgrade)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for terminal in &all {
            terminal.stop.store(true, Ordering::SeqCst);
        }
        let started = Instant::now();
        while (all.iter().any(|s| s.active())
            || originals.iter().any(|original| original.in_progress()))
            && started.elapsed() < Duration::from_secs(6)
        {
            for original in &originals {
                let _ = original.resume_retained_cleanup();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
type TerminalReader = Box<dyn Read + Send>;
type TerminalOutputStart = (Arc<Terminal>, TerminalReader, Option<i32>);
fn prepare_output_worker() -> Result<std::sync::mpsc::SyncSender<TerminalOutputStart>, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<TerminalOutputStart>(1);
    std::thread::Builder::new()
        .name("terminal-output".into())
        .spawn(move || {
            let Ok((output_owner, mut reader, read_fd)) = receiver.recv() else {
                return;
            };
            let mut pending = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                if output_owner.done.load(Ordering::SeqCst) {
                    break;
                }
                if let Some(fd) = read_fd {
                    let mut poll = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    if unsafe { libc::poll(&mut poll, 1, 100) } <= 0 {
                        continue;
                    }
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buffer[..n]);
                        let split = match std::str::from_utf8(&pending) {
                            Ok(_) => pending.len(),
                            Err(error) if error.error_len().is_none() => error.valid_up_to(),
                            Err(_) => pending.len(),
                        };
                        if split > 0 {
                            let text = String::from_utf8_lossy(&pending[..split]).into_owned();
                            pending.drain(..split);
                            if let Ok(mut output) = output_owner.output.lock() {
                                output.append(text);
                            }
                        }
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            || error.kind() == std::io::ErrorKind::Interrupted =>
                    {
                        continue
                    }
                    Err(_) => break,
                }
            }
            if !pending.is_empty() {
                if let Ok(mut output) = output_owner.output.lock() {
                    output.append(String::from_utf8_lossy(&pending).into_owned());
                }
            }
        })
        .map_err(err)?;
    Ok(sender)
}

struct TerminalLaunch {
    backend: Backend,
    writer: DirectChatWriter,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    terminal: Arc<Terminal>,
    metadata: terminal_evidence::TerminalEvidenceSender,
    started: Instant,
    pid: Option<i32>,
}
fn prepare_control_worker(
    original: Arc<OriginalStart>,
) -> Result<std::sync::mpsc::SyncSender<()>, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("terminal-control".into())
        .spawn(move || {
            if receiver.recv().is_err() {
                return;
            }
            run_original_terminal(original);
        })
        .map_err(err)?;
    Ok(sender)
}
fn run_original_terminal(original: Arc<OriginalStart>) {
    #[cfg(test)]
    original.await_cleanup_take();
    let launch = original
        .launch
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    let Some(TerminalLaunch {
        backend,
        writer,
        mut child,
        terminal: owner,
        mut metadata,
        started,
        pid,
    }) = launch
    else {
        return;
    };
    let mut final_observation = match owner.output.lock() {
        Ok(output) => output.observation.clone(),
        Err(_) => {
            let _ = child.kill();
            original.retain_failure(FailedStart {
                backend,
                evidence: None,
                writer: Some(writer),
                child: Some(child),
                no_child_proven: false,
                detail: "Terminal output lock failed; cleanup is unverified".into(),
            });
            return;
        }
    };
    let Some(pid) = pid else {
        let _ = child.kill();
        let _ = metadata.observe(NativeProcessData::ObservationUnknown {
            detail: "Spawned PTY has no native process identity; cleanup is unverified".into(),
        });
        let _ = backend.finish(&writer, false);
        if let Ok(mut output) = owner.output.lock() {
            output.finish(final_observation, true);
        }
        owner.done.store(true, Ordering::SeqCst);
        original.retain_failure(FailedStart {
            backend,
            evidence: None,
            writer: Some(writer),
            child: Some(child),
            no_child_proven: false,
            detail: "Original PTY has no native process identity; cleanup remains unverified"
                .into(),
        });
        return;
    };
    let mut stopping = None;
    let mut uncertain = false;
    loop {
        if owner.stop.load(Ordering::SeqCst) && stopping.is_none() {
            stopping = Some(Instant::now());
            signal_session(pid, libc::SIGHUP);
            if let Ok(mut output) = owner.output.lock() {
                if output.phase != "unknown" {
                    output.phase = "stopping".into();
                }
            }
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) {
            signal_session(pid, libc::SIGKILL);
        }
        // Leave the child unreaped until session cleanup is complete:
        // its PID must not be reused as a different process identity.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let observed = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as u32,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if observed < 0 {
            uncertain = true;
            break;
        }
        if info.si_signo != 0 {
            // This leader observation survives later descendant cleanup uncertainty.
            // WNOWAIT keeps its identity reserved; it does not settle the session.
            final_observation.observed_leader_exit(&info, started);
            // Queue the actual leader observation before attempting
            // descendant cleanup. Metadata never settles writers.
            if let (Some(ended_at_ms), Some(duration_ms)) =
                (final_observation.ended_at_ms, final_observation.duration_ms)
            {
                let _ = metadata.observe(NativeProcessData::LeaderExited {
                    started_at_ms: final_observation.started_at_ms,
                    ended_at_ms,
                    duration_ms,
                    exit_code: final_observation.exit_code,
                    signal: final_observation.signal.clone(),
                });
            } else {
                let _ = metadata.observe(NativeProcessData::ObservationUnknown {
                    detail: "Leader exit was observed but its time metadata is unavailable".into(),
                });
            }
            if let Ok(mut output) = owner.output.lock() {
                output.observation = final_observation.clone();
            }
            break;
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
            uncertain = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Interactive job control creates extra process groups in this
    // shell session. Stop them as well before releasing project writes.
    let ended = Instant::now();
    loop {
        match session_pids(pid).map(|pids| {
            pids.into_iter()
                .filter(|process| *process != pid)
                .collect::<Vec<_>>()
        }) {
            Ok(pids) if pids.is_empty() => break,
            Ok(pids) => {
                for process in pids {
                    unsafe {
                        libc::kill(process, libc::SIGKILL);
                    }
                }
            }
            Err(_) => {
                uncertain = true;
                break;
            }
        }
        if ended.elapsed() > Duration::from_secs(2) {
            uncertain = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if uncertain {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    // A successful waitid observation makes this wait nonblocking in
    // normal operation. Uncertain cases retain the writer reservation.
    let exit_status = if !uncertain {
        match child.wait() {
            Ok(status) => Some(status),
            Err(_) => {
                uncertain = true;
                None
            }
        }
    } else {
        None
    };
    let settled = backend.finish(&writer, !uncertain);
    owner
        .settlement_confirmed
        .store(!uncertain && settled.is_ok(), Ordering::SeqCst);
    if uncertain || settled.is_err() {
        let _ = metadata.observe(NativeProcessData::ObservationUnknown { detail: "PTY session or writer cleanup remains unverified; the observed leader outcome does not settle descendants".into() });
    }
    if let Ok(mut output) = owner.output.lock() {
        if let Some(status) = exit_status {
            final_observation.exited(&status);
        }
        output.finish(final_observation, uncertain || settled.is_err());
        if original.handoff_failed.load(Ordering::SeqCst)
            || owner.metadata_failed.load(Ordering::SeqCst)
            || owner.metadata_enqueued.load(Ordering::SeqCst)
                > owner.metadata_retained.load(Ordering::SeqCst)
        {
            output.phase = "unknown".into();
            output.message = Some("Process observation persistence is pending. Retained metadata may be incomplete; inspect before retrying.".into());
        }
    }
    owner.done.store(true, Ordering::SeqCst);
    drop(metadata);
    if uncertain || settled.is_err() {
        original.retain_failure(FailedStart { backend, evidence: None, writer: Some(writer),
                    child: Some(child), no_child_proven: false,
                    detail: "Original PTY cleanup is unverified; retained native handles are not replay authority".into() });
    }
}
fn command_argv(command: &CommandBuilder) -> Result<Vec<String>, String> {
    command
        .get_argv()
        .iter()
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| "Terminal command must have exact UTF-8 arguments".to_string())
        })
        .collect()
}

// PTY child starts a new Unix session. Session cleanup covers ordinary shell job
// control; commands which deliberately daemonize/detach are external writers.
fn session_pids(session: i32) -> Result<Vec<i32>, String> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid="])
        .output()
        .map_err(err)?;
    if !output.status.success() || output.stdout.len() > 1024 * 1024 {
        return Err("Process ownership inspection failed".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|pid| *pid > 1 && unsafe { libc::getsid(*pid) } == session)
        .collect())
}
fn signal_session(session: i32, signal: i32) {
    if let Ok(pids) = session_pids(session) {
        for pid in pids {
            unsafe {
                libc::kill(pid, signal);
            }
        }
    }
    unsafe {
        libc::kill(-session, signal);
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalRequestInspectInput {
    pub project_id: Uuid,
    pub request_id: Uuid,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRequestInspectResult {
    pub failed_start_settled: bool,
    pub project_id: Uuid,
    pub request_id: Uuid,
    pub history: Option<codeswitch_orchestrator::native_process_evidence::NativeProcessHistory>,
    pub terminal: Option<TerminalView>,
    pub execution_available: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRequestStopResult {
    pub project_id: Uuid,
    pub request_id: Uuid,
    pub found: bool,
    pub stop_requested: bool,
    pub execution_available: bool,
}
#[tauri::command]
pub fn ide_terminal_request_stop(
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalRequestInspectInput,
) -> Result<TerminalRequestStopResult, String> {
    broker.stop_original(request)
}
#[tauri::command]
pub async fn ide_terminal_request_inspect(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalRequestInspectInput,
) -> Result<TerminalRequestInspectResult, String> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(&broker);
    tauri::async_runtime::spawn_blocking(move || {
        broker.inspect_request(&Backend::open(&runtime)?, request)
    })
    .await
    .map_err(err)?
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalHistoryRequest {
    pub project_id: Uuid,
    pub process_run_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalEvidencePageRequest {
    pub project_id: Uuid,
    pub after_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub limit: usize,
}
#[tauri::command]
pub async fn ide_terminal_history(
    state: State<'_, DesktopState>,
    request: TerminalHistoryRequest,
) -> Result<codeswitch_orchestrator::native_process_evidence::NativeProcessHistory, String> {
    let runtime = state.startup.runtime()?;
    let backend = Backend::open(&runtime)?;
    tauri::async_runtime::spawn_blocking(move || {
        backend
            .service
            .native_process_history(&backend.session, request.project_id, request.process_run_id)
            .map_err(err)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_terminal_evidence_page(
    state: State<'_, DesktopState>,
    request: TerminalEvidencePageRequest,
) -> Result<codeswitch_orchestrator::native_process_evidence::NativeProcessPage, String> {
    let runtime = state.startup.runtime()?;
    let backend = Backend::open(&runtime)?;
    tauri::async_runtime::spawn_blocking(move || {
        backend
            .service
            .native_process_evidence_page(
                &backend.session,
                request.project_id,
                request.after_revision,
                request.through_revision,
                request.limit,
            )
            .map_err(err)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_terminal_start(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalStart,
) -> Result<TerminalView, String> {
    let (original, fresh) = broker.register_start(&request, None)?;
    let runtime = state.startup.runtime().inspect_err(|_| {
        if fresh {
            original.finished.store(true, Ordering::SeqCst);
        }
    })?;
    let resources = if fresh {
        original
            .activity
            .as_ref()
            .map(|a| a.bind_runtime(&runtime))
            .transpose()?
    } else {
        original
            .activity
            .as_ref()
            .map(|a| a.resources())
            .transpose()?
    };
    let broker = Arc::clone(&broker);
    tauri::async_runtime::spawn_blocking(move || {
        let backend = match resources.as_ref() {
            Some(resources) => Backend::from_activity(resources),
            None => Backend::open(&runtime),
        }
        .inspect_err(|_| {
            if fresh {
                original.finished.store(true, Ordering::SeqCst);
            }
        })?;
        broker.start_registered(backend, request, original, fresh, None)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn ide_terminal_request_recover(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalStart,
) -> Result<TerminalRequestInspectResult, String> {
    let runtime = state.startup.runtime()?;
    let retained =
        broker.retained_activity(request.scope.expected_project_id, request.request_id)?;
    let resources = retained.resources()?;
    // Refuse a foreign/replaced runtime before the original metadata retry.
    {
        let current = runtime.lock().map_err(|_| "Workspace is unavailable")?;
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
        {
            return Err("Original terminal Core changed; inspection is required".into());
        }
    }
    let broker = Arc::clone(&broker);
    tauri::async_runtime::spawn_blocking(move || {
        let _original_activity = retained;
        broker.recover_request(&Backend::from_activity(&resources)?, request)
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub fn ide_terminal_read(
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalRequest,
) -> Result<TerminalView, String> {
    broker.session(&request)?.view(request.after_sequence)
}
#[tauri::command]
pub async fn ide_terminal_write(
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalWrite,
) -> Result<(), String> {
    if request.data.len() > 65536 {
        return Err("Terminal input exceeds 64 KiB".into());
    }
    let pending = broker.input_activity(request.session.project_id, &("write", &request))?;
    let terminal = broker.session(&request.session)?;
    let retained = terminal
        .activity
        .as_ref()
        .ok_or("Original terminal activity is unavailable")?;
    let activity = pending.bind_retained(retained.resources()?.as_ref())?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
        if !terminal.active() || terminal.stop.load(Ordering::SeqCst) {
            return Err("Terminal has stopped".into());
        }
        let mut input = terminal
            .input
            .lock()
            .map_err(|_| "Terminal input is unavailable")?;
        let bytes = request.data.as_bytes();
        let mut written = 0;
        let started = Instant::now();
        while written < bytes.len() {
            if started.elapsed() > Duration::from_secs(2) || terminal.stop.load(Ordering::SeqCst) {
                return Err("Terminal input was interrupted and may be partially delivered. Inspect the terminal before sending it again.".into());
            }
            match input.write(&bytes[written..]) {
                Ok(0) => return Err("Terminal input closed".into()),
                Ok(n) => written += n,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock || error.kind() == std::io::ErrorKind::Interrupted => std::thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(err(error)),
            }
        }
        input.flush().map_err(err)
        })();
        activity.returned()?;
        result
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub fn ide_terminal_resize(
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalResize,
) -> Result<(), String> {
    let pending = broker.input_activity(request.session.project_id, &("resize", &request))?;
    let terminal = broker.session(&request.session)?;
    let retained = terminal
        .activity
        .as_ref()
        .ok_or("Original terminal activity is unavailable")?;
    let activity = pending.bind_retained(retained.resources()?.as_ref())?;
    let result = (|| {
        terminal
            .pty
            .lock()
            .map_err(|_| "Terminal handle is unavailable")?
            .resize(size(request.rows, request.cols)?)
            .map_err(err)
    })();
    activity.returned()?;
    result
}
#[tauri::command]
pub fn ide_terminal_stop(
    broker: State<'_, Arc<IdeWorkspaceBroker>>,
    request: TerminalRequest,
) -> Result<TerminalView, String> {
    let terminal = broker.session(&request)?;
    terminal.stop.store(true, Ordering::SeqCst);
    terminal.view(request.after_sequence)
}

#[cfg(test)]
#[path = "ide_workspace_tests.rs"]
mod tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveWorkingCopyRequest {
    #[serde(flatten)]
    pub scope: Scope,
    pub working_copy_id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingCopyView {
    binding: codeswitch_orchestrator::working_copy::WorkingCopyBinding,
    root_path: PathBuf,
}
#[tauri::command]
pub async fn ide_resolve_working_copy(
    state: State<'_, DesktopState>,
    request: ResolveWorkingCopyRequest,
) -> Result<WorkingCopyView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::open(&runtime)?;
        backend.resolve(&request.scope)?;
        let resolved = backend
            .service
            .resolve_working_copy(
                &backend.session,
                request.scope.expected_project_id,
                &request.working_copy_id,
            )
            .map_err(err)?;
        backend.resolve(&request.scope)?;
        Ok(WorkingCopyView {
            binding: resolved.binding,
            root_path: resolved.root,
        })
    })
    .await
    .map_err(err)?
}

#[cfg(test)]
#[path = "ide_terminal_activity_tests.rs"]
mod activity_tests;
