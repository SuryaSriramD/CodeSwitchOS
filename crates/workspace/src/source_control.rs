//! Explicit human Git workflows over the installed Git executable. This is
//! separate from config-free managed snapshot/adoption code. Git mutations may
//! invoke the user's hooks, signing tools and credential helpers.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    time::Duration,
};

#[path = "source_control_history.rs"]
mod history;
#[path = "source_control_launch_observation.rs"]
mod launch_observation;
#[path = "source_control_native_read.rs"]
mod native_read;
#[path = "source_control_parse.rs"]
mod parse;
pub use launch_observation::{GitLaunchObservation, NoGitLaunches};
pub use native_read::{
    NativeGitRead, NativePublicationCapture, NativePublicationGitData, PublicationFile,
    PublicationGitCommit, PublicationGitDataManifest, PublicationGitIdentity, PublicationGitObject,
    PublicationGitTreeEntry, PublicationSnapshot,
};
#[path = "source_control_process.rs"]
mod process;
#[path = "source_control_reconciliation.rs"]
mod reconciliation;
pub use history::{CommitDiff, CommitFile, CommitFiles, HistoryCommit, HistoryCursor, HistoryPage};
pub use reconciliation::{
    capture_scm_preimage, inspect_scm_reconciliation, ScmFinding, ScmPreimage,
    ScmReconciliationFindings,
};
#[path = "source_control_worktrees.rs"]
mod worktrees;
pub use worktrees::ManagedWorktree;
#[cfg(test)]
#[path = "source_control_tests.rs"]
mod tests;

pub type ScmResult<T> = std::result::Result<T, ScmError>;
#[derive(Debug, thiserror::Error)]
pub enum ScmError {
    #[error("Git is unavailable. Install Git or set CODESWITCHOS_GIT to its executable.")]
    Unavailable,
    #[error("Invalid or unsupported source-control input: {0}")]
    Invalid(String),
    #[error("Repository state changed. Refresh Source Control before retrying.")]
    Changed,
    #[error("Another CodeSwitchOS Git operation owns this repository.")]
    Busy,
    #[error("Git output or repository inspection exceeded its time or size limit.")]
    OutputLimit,
    #[error("Git returned an unsupported or malformed response.")]
    Protocol,
    #[error("Git failed: {0}")]
    GitFailed(String),
    #[error("Source-control admission was rejected: {0}")]
    Admission(String),
    #[error("Source-control I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct GitEngine {
    executable: PathBuf,
    executable_stamp: Stamp,
    timeout: Duration,
    max_output: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: i64,
    nanos: i64,
}
fn file_stamp(path: &Path) -> ScmResult<Stamp> {
    let m = std::fs::metadata(path)?;
    Ok(Stamp {
        dev: m.dev(),
        ino: m.ino(),
        size: m.len(),
        modified: m.mtime(),
        nanos: m.mtime_nsec(),
    })
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectoryIdentity {
    path: PathBuf,
    dev: u64,
    ino: u64,
}
impl DirectoryIdentity {
    fn open(path: &Path) -> ScmResult<Self> {
        let path = path.canonicalize()?;
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_dir() {
            return Err(ScmError::Invalid(
                "Repository directory is unavailable".into(),
            ));
        }
        Ok(Self {
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }
    fn verify(&self) -> ScmResult<()> {
        if Self::open(&self.path)? != *self {
            return Err(ScmError::Changed);
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct GitRepository {
    root: DirectoryIdentity,
    git: DirectoryIdentity,
    common: DirectoryIdentity,
    id: String,
}
impl GitRepository {
    pub fn root(&self) -> &Path {
        &self.root.path
    }
    pub fn git_dir(&self) -> &Path {
        &self.git.path
    }
    pub fn common_dir(&self) -> &Path {
        &self.common.path
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn verify(&self) -> ScmResult<()> {
        self.root.verify()?;
        self.git.verify()?;
        self.common.verify()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub index_status: String,
    pub worktree_status: String,
    pub conflicted: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmBranch {
    pub name: String,
    pub current: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmWorkingCopy {
    pub id: String,
    /// Stable application binding when this is a registered agent repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_copy_id: Option<String>,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub writable: bool,
    pub blocked_reason: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmStatus {
    pub root_path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub state_token: String,
    pub entries: Vec<ScmFileEntry>,
    pub branches: Vec<ScmBranch>,
    pub remotes: Vec<String>,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub working_copies: Vec<ScmWorkingCopy>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScmLayer {
    Staged,
    Working,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmDiff {
    pub state_token: String,
    pub path: String,
    pub layer: ScmLayer,
    pub patch: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ScmAction {
    CreateWorktree {
        name: String,
        base: String,
        path: String,
    },
    RemoveWorktree {
        path: String,
    },
    Stage {
        paths: Vec<String>,
    },
    Unstage {
        paths: Vec<String>,
    },
    Commit {
        message: String,
    },
    CreateBranch {
        name: String,
    },
    SwitchBranch {
        name: String,
    },
    Fetch {
        remote: String,
    },
    Pull,
    Push {
        remote: String,
        branch: String,
        #[serde(rename = "setUpstream")]
        set_upstream: bool,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmActionOutcome {
    pub succeeded: bool,
    pub unknown: bool,
    pub output: String,
    pub message: String,
}

const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_CONTENT: usize = 256 * 1024 * 1024;
const MAX_PREVIEW: usize = 256 * 1024;

impl GitEngine {
    pub fn discover() -> ScmResult<Self> {
        if let Some(path) = std::env::var_os("CODESWITCHOS_GIT") {
            return Self::with_executable(PathBuf::from(path));
        }
        let mut candidates = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|path| path.join("git"))
            .collect::<Vec<_>>();
        candidates.extend(
            [
                "/opt/homebrew/bin/git",
                "/usr/local/bin/git",
                "/usr/bin/git",
            ]
            .map(PathBuf::from),
        );
        for path in candidates {
            if path.is_file() {
                if let Ok(engine) = Self::with_executable(path) {
                    return Ok(engine);
                }
            }
        }
        Err(ScmError::Unavailable)
    }
    pub fn with_executable(path: impl AsRef<Path>) -> ScmResult<Self> {
        let executable = path
            .as_ref()
            .canonicalize()
            .map_err(|_| ScmError::Unavailable)?;
        let metadata = std::fs::metadata(&executable)?;
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
            return Err(ScmError::Unavailable);
        }
        Ok(Self {
            executable_stamp: file_stamp(&executable)?,
            executable,
            timeout: Duration::from_secs(120),
            max_output: MAX_OUTPUT,
        })
    }
    pub fn open(&self, path: &Path) -> ScmResult<GitRepository> {
        let root = DirectoryIdentity::open(path)?;
        if has_control(root.path.as_os_str().as_bytes()) {
            return Err(ScmError::Invalid(
                "Repository path contains unsupported control bytes".into(),
            ));
        }
        let top = self.read(&root.path, &["rev-parse", "--show-toplevel"])?;
        let top = PathBuf::from(line(&top)?);
        if top.canonicalize()? != root.path {
            return Err(ScmError::Invalid(
                "Open the repository root, not a nested directory".into(),
            ));
        }
        let git = DirectoryIdentity::open(Path::new(&line(
            &self.read(&root.path, &["rev-parse", "--absolute-git-dir"])?,
        )?))?;
        let common = line(&self.read(&root.path, &["rev-parse", "--git-common-dir"])?)?;
        let common = DirectoryIdentity::open(&root.path.join(common))?;
        let mut hash = Sha256::new();
        for item in [&root, &git, &common] {
            digest_part(&mut hash, item.path.as_os_str().as_bytes());
            hash.update(item.dev.to_le_bytes());
            hash.update(item.ino.to_le_bytes());
        }
        Ok(GitRepository {
            root,
            git,
            common,
            id: format!("{:x}", hash.finalize()),
        })
    }
    fn verify_repository(&self, repository: &GitRepository) -> ScmResult<()> {
        repository.verify()?;
        // A .git pointer can change without changing the worktree root inode.
        if self.open(repository.root())?.id != repository.id {
            return Err(ScmError::Changed);
        }
        Ok(())
    }
    pub fn status(&self, repository: &GitRepository) -> ScmResult<ScmStatus> {
        self.verify_repository(repository)?;
        let first = self.observe(repository)?;
        let second = self.observe(repository)?;
        self.verify_repository(repository)?;
        if first.state_token != second.state_token {
            return Err(ScmError::Changed);
        }
        Ok(second)
    }
    /// Bounded read-only graph for the embedded workbench. Reuses the same
    /// executable verification, clean environment and owned process cleanup.
    pub fn history_graph(&self, repository: &GitRepository) -> ScmResult<String> {
        let mut reader = self.clone();
        reader.timeout = Duration::from_secs(10);
        reader.max_output = 1024 * 1024;
        reader.verify_repository(repository)?;
        let result = reader.command(
            repository.root(),
            &[
                "-c",
                "color.ui=false",
                "log",
                "--graph",
                "--all",
                "--decorate=short",
                "--oneline",
                "-n",
                "150",
                "--",
            ]
            .map(OsString::from),
            &[],
            false,
        )?;
        if result.uncertain {
            return Err(ScmError::OutputLimit);
        }
        if result.code != Some(0) {
            return Err(ScmError::GitFailed(
                String::from_utf8_lossy(&result.stderr).into_owned(),
            ));
        }
        reader.verify_repository(repository)?;
        Ok(String::from_utf8_lossy(&result.stdout).into_owned())
    }
    fn observe(&self, repository: &GitRepository) -> ScmResult<ScmStatus> {
        let raw = self.read(
            repository.root(),
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
        )?;
        let mut status = parse::status(&raw)?;
        status.root_path = repository.root().to_string_lossy().into_owned();
        let branches = self.read(
            repository.root(),
            &[
                "for-each-ref",
                "--format=%(refname:short)%00%(HEAD)",
                "refs/heads/",
            ],
        )?;
        status.branches = parse::branches(&branches)?;
        let remotes = self.read(repository.root(), &["remote"])?;
        status.remotes = lines(&remotes)?;
        let worktrees = self.read(
            repository.root(),
            &["worktree", "list", "--porcelain", "-z"],
        )?;
        status.working_copies = self.working_copies(repository, &worktrees)?;
        let mut hash = Sha256::new();
        for bytes in [
            repository.id.as_bytes(),
            &raw,
            &branches,
            &remotes,
            &worktrees,
        ] {
            digest_part(&mut hash, bytes);
        }
        for path in [
            repository.git_dir().join("index"),
            repository.common_dir().join("config"),
            repository.git_dir().join("config.worktree"),
        ] {
            digest_part(
                &mut hash,
                &read_optional(&path, 32 * 1024 * 1024)?.unwrap_or_default(),
            );
        }
        let mut consumed = 0;
        for entry in &status.entries {
            for path in std::iter::once(&entry.path).chain(entry.old_path.iter()) {
                let bytes = working_bytes(repository, path, MAX_FILE)?;
                consumed += bytes.as_ref().map_or(0, Vec::len);
                if consumed > MAX_CONTENT {
                    return Err(ScmError::OutputLimit);
                }
                digest_part(&mut hash, path.as_bytes());
                hash.update([u8::from(bytes.is_some())]);
                if let Some(bytes) = bytes {
                    digest_part(&mut hash, &bytes);
                }
            }
        }
        status.state_token = format!("{:x}", hash.finalize());
        Ok(status)
    }
    fn working_copies(
        &self,
        repository: &GitRepository,
        raw: &[u8],
    ) -> ScmResult<Vec<ScmWorkingCopy>> {
        let mut result = Vec::new();
        for (path, locked, bare) in parse::worktrees(raw)? {
            if bare {
                continue;
            }
            let opened = self.open(Path::new(&path));
            let (id, kind, available) = match opened {
                Ok(copy) => (
                    copy.id,
                    if copy.git.path == copy.common.path {
                        "original"
                    } else {
                        "worktree"
                    },
                    true,
                ),
                Err(_) => (
                    format!(
                        "{:x}",
                        Sha256::digest(format!("{}\0{}", repository.id, path).as_bytes())
                    ),
                    "worktree",
                    false,
                ),
            };
            let name = Path::new(&path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Repository")
                .to_owned();
            result.push(ScmWorkingCopy {
                working_copy_id: None,
                id,
                name,
                path,
                kind: kind.into(),
                writable: available && !locked,
                blocked_reason: if !available {
                    Some("Working copy is unavailable".into())
                } else if locked {
                    Some("Git worktree is locked".into())
                } else {
                    None
                },
            });
        }
        Ok(result)
    }
    pub fn diff(
        &self,
        repository: &GitRepository,
        state_token: &str,
        path: &str,
        layer: ScmLayer,
    ) -> ScmResult<ScmDiff> {
        valid_path(path)?;
        let status = self.current(repository, state_token)?;
        let entry = status
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .ok_or_else(|| ScmError::Invalid("File is not in this status observation".into()))?;
        if entry.conflicted {
            return Err(ScmError::Invalid(
                "Resolve the index conflict before opening a two-sided diff".into(),
            ));
        }
        let old_path = entry.old_path.as_deref().unwrap_or(path);
        let before = match layer {
            ScmLayer::Staged if status.head.is_some() && entry.index_status != "A" => {
                self.blob(repository, &format!("HEAD:{old_path}"))?
            }
            ScmLayer::Working if entry.index_status != "?" && entry.index_status != "D" => {
                self.blob(repository, &format!(":{path}"))?
            }
            _ => None,
        };
        let after = match layer {
            ScmLayer::Staged if entry.index_status != "D" => {
                self.blob(repository, &format!(":{path}"))?
            }
            ScmLayer::Staged => None,
            ScmLayer::Working => working_bytes(repository, path, MAX_FILE)?,
        };
        let untracked = layer == ScmLayer::Working && entry.index_status == "?";
        let mut args = vec![
            "diff".into(),
            "--no-ext-diff".into(),
            "--no-textconv".into(),
            "--no-color".into(),
        ];
        if untracked {
            args.extend([
                "--no-index".into(),
                "--".into(),
                "/dev/null".into(),
                path.into(),
            ]);
        } else {
            if layer == ScmLayer::Staged {
                args.push("--cached".into());
            }
            args.push("--".into());
            args.push(path.into());
            if old_path != path {
                args.push(old_path.into());
            }
        }
        let output = self.command(repository.root(), &args, &[], false)?;
        if output.uncertain {
            return Err(ScmError::OutputLimit);
        }
        if output.code != Some(0) && !(untracked && output.code == Some(1)) {
            return Err(ScmError::GitFailed(bounded_text(&output.stderr, 2048)));
        }
        self.current(repository, state_token)?;
        let binary = before
            .iter()
            .chain(after.iter())
            .any(|bytes| bytes.contains(&0) || std::str::from_utf8(bytes).is_err());
        let truncated = output.stdout.len() > MAX_PREVIEW
            || before
                .iter()
                .chain(after.iter())
                .any(|bytes| bytes.len() > MAX_PREVIEW);
        Ok(ScmDiff {
            state_token: state_token.into(),
            path: path.into(),
            layer,
            patch: bounded_text(&output.stdout, MAX_PREVIEW),
            before: before.and_then(|bytes| (!binary).then(|| bounded_text(&bytes, MAX_PREVIEW))),
            after: after.and_then(|bytes| (!binary).then(|| bounded_text(&bytes, MAX_PREVIEW))),
            binary,
            truncated,
        })
    }
    fn blob(&self, repository: &GitRepository, spec: &str) -> ScmResult<Option<Vec<u8>>> {
        let output = self.command(
            repository.root(),
            &["cat-file".into(), "-s".into(), spec.into()],
            &[],
            false,
        )?;
        if output.uncertain {
            return Err(ScmError::OutputLimit);
        }
        if output.code != Some(0) {
            return Ok(None);
        }
        let size = line(&output.stdout)?
            .parse::<usize>()
            .map_err(|_| ScmError::Protocol)?;
        if size > self.max_output {
            return Err(ScmError::OutputLimit);
        }
        Ok(Some(
            self.read(repository.root(), &["cat-file", "blob", spec])?,
        ))
    }
    fn current(&self, repository: &GitRepository, expected: &str) -> ScmResult<ScmStatus> {
        if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ScmError::Changed);
        }
        let current = self.status(repository)?;
        if current.state_token == expected {
            return Ok(current);
        }
        // A process-free UI read uses its separately domain-bound token. This
        // is still an exact current-content comparison, never a mutation grant.
        // Existing CLI tokens/command transport and old durable identities stay
        // unchanged; unsupported native forms refuse this alternative.
        let native = NativeGitRead.status(repository)?;
        if native.state_token != expected {
            return Err(ScmError::Changed);
        }
        Ok(native)
    }
    /// Recheck one original observed token. No writer or execution authority.
    pub fn status_for_token(
        &self,
        repository: &GitRepository,
        expected: &str,
    ) -> ScmResult<ScmStatus> {
        self.current(repository, expected)
    }
    pub fn execute(
        &self,
        repository: &GitRepository,
        state_token: &str,
        action: &ScmAction,
    ) -> ScmResult<ScmActionOutcome> {
        self.execute_with_preflight(repository, state_token, action, || Ok(()))
    }
    pub fn execute_with_preflight<G>(
        &self,
        repository: &GitRepository,
        state_token: &str,
        action: &ScmAction,
        before_spawn: impl FnOnce() -> std::result::Result<G, String>,
    ) -> ScmResult<ScmActionOutcome> {
        self.verify_repository(repository)?;
        let lock_path = repository.common_dir().join("codeswitchos-scm.guard");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)?;
        lock.try_lock_exclusive().map_err(|_| ScmError::Busy)?;
        if lock.metadata()?.nlink() != 1 {
            return Err(ScmError::Changed);
        }
        let status = self.current(repository, state_token)?;
        let (args, input) = self.action(repository, &status, action)?;
        self.begin_worktree_action(repository, action)?;
        let result = self.command_guarded(repository.root(), &args, &input, true, || {
            self.verify_repository(repository)?;
            let held = lock.metadata()?;
            let current = std::fs::symlink_metadata(&lock_path)?;
            if held.nlink() != 1 || current.dev() != held.dev() || current.ino() != held.ino() {
                return Err(ScmError::Changed);
            }
            before_spawn().map_err(ScmError::Admission)
        })?;
        drop(lock);
        let mut output = result.stdout;
        if !output.is_empty() && !result.stderr.is_empty() {
            output.push(b'\n');
        }
        output.extend_from_slice(&result.stderr);
        let finalization_failed = result.code == Some(0)
            && !result.uncertain
            && self.finish_worktree_action(repository, action).is_err();
        let unknown = result.uncertain || result.code.is_none() || finalization_failed;
        let succeeded = !unknown && result.code == Some(0);
        Ok(ScmActionOutcome { succeeded, unknown, output: bounded_text(&output, MAX_PREVIEW), message:
            if unknown { "Git was interrupted or its result is incomplete. Refresh and reconcile before retrying." }
            else if succeeded { "Git operation completed." }
            else { "Git reported a failure. Inspect its output and refresh; partial effects may remain." }.into() })
    }
    fn action(
        &self,
        repository: &GitRepository,
        status: &ScmStatus,
        action: &ScmAction,
    ) -> ScmResult<(Vec<OsString>, Vec<u8>)> {
        let args: Vec<OsString>;
        let mut input = Vec::new();
        match action {
            ScmAction::CreateWorktree { .. } | ScmAction::RemoveWorktree { .. } => {
                args = self.worktree_action(repository, action)?;
            }
            ScmAction::Stage { paths } | ScmAction::Unstage { paths } => {
                if paths.is_empty() || paths.len() > 1000 {
                    return Err(ScmError::Invalid(
                        "Select between one and 1,000 changed files".into(),
                    ));
                }
                let mut selected = std::collections::BTreeSet::new();
                for path in paths {
                    valid_path(path)?;
                    let entry = status
                        .entries
                        .iter()
                        .find(|entry| &entry.path == path)
                        .ok_or_else(|| {
                            ScmError::Invalid("Selected file is not in the current status".into())
                        })?;
                    if entry.conflicted && matches!(action, ScmAction::Unstage { .. }) {
                        return Err(ScmError::Invalid(
                            "Unstaging a conflicted index requires external conflict tools".into(),
                        ));
                    }
                    if std::fs::symlink_metadata(repository.root().join(path))
                        .is_ok_and(|metadata| metadata.is_dir())
                    {
                        return Err(ScmError::Invalid(
                            "Submodule/directory staging is not supported by this file action"
                                .into(),
                        ));
                    }
                    selected.insert(path.clone());
                    if matches!(action, ScmAction::Unstage { .. }) || entry.worktree_status == "R" {
                        if let Some(old) = &entry.old_path {
                            selected.insert(old.clone());
                        }
                    }
                    if matches!(action, ScmAction::Unstage { .. })
                        && matches!(entry.index_status.as_str(), "." | "?")
                    {
                        return Err(ScmError::Invalid(
                            "Selected file has no staged change".into(),
                        ));
                    }
                }
                for path in selected {
                    input.extend_from_slice(path.as_bytes());
                    input.push(0);
                }
                args = match action {
                    ScmAction::Stage { .. } => argv(&[
                        "add",
                        "--all",
                        "--pathspec-from-file=-",
                        "--pathspec-file-nul",
                    ]),
                    _ if status.head.is_none() => argv(&[
                        "rm",
                        "--cached",
                        "--force",
                        "--ignore-unmatch",
                        "--pathspec-from-file=-",
                        "--pathspec-file-nul",
                    ]),
                    _ => argv(&[
                        "restore",
                        "--staged",
                        "--source=HEAD",
                        "--pathspec-from-file=-",
                        "--pathspec-file-nul",
                    ]),
                };
            }
            ScmAction::Commit { message } => {
                if message.trim().is_empty() || message.len() > 64 * 1024 || message.contains('\0')
                {
                    return Err(ScmError::Invalid(
                        "A bounded nonempty commit message is required".into(),
                    ));
                }
                if !status
                    .entries
                    .iter()
                    .any(|entry| !matches!(entry.index_status.as_str(), "." | "?"))
                {
                    return Err(ScmError::Invalid("Stage changes before committing".into()));
                }
                args = argv(&["commit", "-m", message]);
            }
            ScmAction::CreateBranch { name } | ScmAction::SwitchBranch { name } => {
                self.branch_name(repository, name)?;
                if matches!(action, ScmAction::SwitchBranch { .. }) {
                    require_clean(status)?;
                    if !status.branches.iter().any(|branch| branch.name == *name) {
                        return Err(ScmError::Invalid("Select an existing local branch".into()));
                    }
                    args = argv(&["switch", "--no-guess", "--", name]);
                } else {
                    args = argv(&["branch", "--", name]);
                }
            }
            ScmAction::Fetch { remote } => {
                remote_known(status, remote)?;
                args = argv(&["fetch", "--no-recurse-submodules", "--", remote]);
            }
            ScmAction::Pull => {
                require_clean(status)?;
                if status.branch.is_none() || status.upstream.is_none() {
                    return Err(ScmError::Invalid(
                        "A local branch with an upstream is required".into(),
                    ));
                }
                args = argv(&[
                    "pull",
                    "--ff-only",
                    "--no-rebase",
                    "--no-recurse-submodules",
                ]);
            }
            ScmAction::Push {
                remote,
                branch,
                set_upstream,
            } => {
                remote_known(status, remote)?;
                self.branch_name(repository, branch)?;
                if status.branch.as_ref() != Some(branch) {
                    return Err(ScmError::Invalid(
                        "Push targets the current local branch".into(),
                    ));
                }
                // Explicit non-forced refspec avoids configured push refspecs
                // accidentally selecting extra refs or leading '+' semantics.
                let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
                let mirror_override = format!("remote.{remote}.mirror=false");
                let mut values = vec![
                    "-c",
                    &mirror_override,
                    "push",
                    "--no-force",
                    "--no-mirror",
                    "--no-follow-tags",
                    "--recurse-submodules=no",
                ];
                if *set_upstream {
                    values.push("--set-upstream");
                }
                values.extend(["--", remote, &refspec]);
                args = argv(&values);
            }
        }
        Ok((args, input))
    }
    fn branch_name(&self, repository: &GitRepository, name: &str) -> ScmResult<()> {
        if name.is_empty()
            || name.len() > 1024
            || name.starts_with('-')
            || has_control(name.as_bytes())
        {
            return Err(ScmError::Invalid("Invalid branch name".into()));
        }
        self.read(repository.root(), &["check-ref-format", "--branch", name])?;
        Ok(())
    }
}

fn remote_known(status: &ScmStatus, remote: &str) -> ScmResult<()> {
    if !status.remotes.iter().any(|known| known == remote)
        || remote.starts_with('-')
        || remote.contains('=')
        || has_control(remote.as_bytes())
    {
        return Err(ScmError::Invalid("Select a configured remote".into()));
    }
    Ok(())
}
fn require_clean(status: &ScmStatus) -> ScmResult<()> {
    if !status.entries.is_empty() {
        return Err(ScmError::Invalid(
            "Save, commit or move local changes before switching or pulling".into(),
        ));
    }
    Ok(())
}
fn argv(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}
fn digest_part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}
fn line(bytes: &[u8]) -> ScmResult<String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| ScmError::Protocol)?
        .strip_suffix('\n')
        .unwrap_or(std::str::from_utf8(bytes).map_err(|_| ScmError::Protocol)?);
    if text.is_empty() || has_control(text.as_bytes()) {
        return Err(ScmError::Protocol);
    }
    Ok(text.into())
}
fn lines(bytes: &[u8]) -> ScmResult<Vec<String>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    std::str::from_utf8(bytes)
        .map_err(|_| ScmError::Protocol)?
        .lines()
        .map(|text| {
            if text.is_empty() || has_control(text.as_bytes()) {
                Err(ScmError::Protocol)
            } else {
                Ok(text.into())
            }
        })
        .collect()
}
fn has_control(bytes: &[u8]) -> bool {
    bytes.iter().any(|byte| *byte < 32 || *byte == 127)
}
fn valid_path(path: &str) -> ScmResult<()> {
    if path.is_empty()
        || path.len() > 4096
        || has_control(path.as_bytes())
        || Path::new(path).is_absolute()
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git") || matches!(part, "" | "." | ".."))
    {
        return Err(ScmError::Invalid(
            "File path must be a literal repository-relative path".into(),
        ));
    }
    Ok(())
}
fn read_optional(path: &Path, cap: usize) -> ScmResult<Option<Vec<u8>>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let before = file.metadata()?;
    if !before.is_file() || before.len() > cap as u64 {
        return Err(ScmError::OutputLimit);
    }
    let mut bytes = Vec::new();
    (&mut file).take(cap as u64 + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() > cap {
        return Err(ScmError::OutputLimit);
    }
    if before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(ScmError::Changed);
    }
    Ok(Some(bytes))
}
fn working_bytes(repository: &GitRepository, path: &str, cap: usize) -> ScmResult<Option<Vec<u8>>> {
    use std::{
        ffi::CString,
        os::fd::{AsRawFd, FromRawFd},
    };
    valid_path(path)?;
    repository.verify()?;
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(repository.root())?;
    let components = path.split('/').collect::<Vec<_>>();
    for component in &components[..components.len() - 1] {
        let component = CString::new(*component).map_err(|_| ScmError::Protocol)?;
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(error.into());
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
    let leaf = CString::new(*components.last().ok_or(ScmError::Protocol)?)
        .map_err(|_| ScmError::Protocol)?;
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            leaf.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error.into());
    }
    if stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
        let mut bytes = vec![0u8; 4097];
        let length = unsafe {
            libc::readlinkat(
                directory.as_raw_fd(),
                leaf.as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        if length < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if length as usize >= bytes.len() {
            return Err(ScmError::OutputLimit);
        }
        bytes.truncate(length as usize);
        return Ok(Some(bytes));
    }
    if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
        return Ok(Some(
            format!("directory:{}:{}", stat.st_dev, stat.st_ino).into_bytes(),
        ));
    }
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if !before.is_file() || before.len() > cap as u64 {
        return Err(ScmError::OutputLimit);
    }
    let mut bytes = Vec::new();
    (&mut file).take(cap as u64 + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() > cap {
        return Err(ScmError::OutputLimit);
    }
    if before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(ScmError::Changed);
    }
    let mut current: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            leaf.as_ptr(),
            &mut current,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
        || current.st_dev as u64 != before.dev()
        || current.st_ino as u64 != before.ino()
    {
        return Err(ScmError::Changed);
    }
    repository.verify()?;
    Ok(Some(bytes))
}

fn bounded_text(bytes: &[u8], cap: usize) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(cap)]);
    text.chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        .collect()
}
