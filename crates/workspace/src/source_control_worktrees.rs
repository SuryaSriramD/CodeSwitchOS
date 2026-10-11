//! Worktree ownership receipts are private Git metadata, never files in the
//! working tree. Unknown creation keeps its intent for inspection, not retry.
use super::*;
use std::io::Write;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedWorktree {
    pub path: String,
    pub branch: String,
    pub base: String,
    pub phase: String,
    pub(super) device: Option<u64>,
    pub(super) inode: Option<u64>,
}
impl GitEngine {
    /// Discover registered working copies without observing their file content.
    /// Git metadata and physical repository identities are still verified before
    /// and after the read; write admission continues to use full status tokens.
    pub fn list_working_copies(&self, repo: &GitRepository) -> ScmResult<Vec<ScmWorkingCopy>> {
        self.verify_repository(repo)?;
        let args = ["worktree", "list", "--porcelain", "-z"];
        let raw = self.read(repo.root(), &args)?;
        let copies = self.working_copies(repo, &raw)?;
        for copy in &copies {
            if let Ok(opened) = self.open(Path::new(&copy.path)) {
                if opened.common_dir() != repo.common_dir() || opened.id() != copy.id {
                    return Err(ScmError::Changed);
                }
                opened.verify()?;
            } else if copy.writable {
                return Err(ScmError::Changed);
            }
        }
        if self.read(repo.root(), &args)? != raw {
            return Err(ScmError::Changed);
        }
        self.verify_repository(repo)?;
        Ok(copies)
    }

    fn worktree_receipt(&self, repo: &GitRepository, path: &Path) -> PathBuf {
        let hash = Sha256::digest(path.as_os_str().as_bytes());
        repo.common_dir()
            .join(format!("codeswitchos-worktree-{:x}.json", hash))
    }
    fn destination(&self, repo: &GitRepository, value: &str) -> ScmResult<PathBuf> {
        let path = Path::new(value);
        if !path.is_absolute() || value.len() > 4096 || has_control(value.as_bytes()) {
            return Err(ScmError::Invalid(
                "Choose an absolute worktree destination".into(),
            ));
        }
        let name = path
            .file_name()
            .ok_or_else(|| ScmError::Invalid("Choose a new child folder".into()))?;
        if !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        ) {
            return Err(ScmError::Invalid("Invalid worktree folder name".into()));
        }
        let parent = path.parent().ok_or(ScmError::Protocol)?.canonicalize()?;
        let path = parent.join(name);
        if path.starts_with(repo.common_dir())
            || repo.common_dir().starts_with(&path)
            || self
                .status(repo)?
                .working_copies
                .iter()
                .any(|c| path.starts_with(&c.path) || Path::new(&c.path).starts_with(&path))
        {
            return Err(ScmError::Invalid(
                "Choose a folder outside existing working copies and Git metadata".into(),
            ));
        }
        Ok(path)
    }
    pub fn managed_worktrees(&self, repo: &GitRepository) -> ScmResult<Vec<ManagedWorktree>> {
        self.verify_repository(repo)?;
        let mut result = vec![];
        for entry in std::fs::read_dir(repo.common_dir())? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("codeswitchos-worktree-") || !name.ends_with(".json") {
                continue;
            }
            if result.len() >= 128 {
                return Err(ScmError::OutputLimit);
            }
            let bytes = read_optional(&entry.path(), 16384)?.ok_or(ScmError::Changed)?;
            let mut record: ManagedWorktree =
                serde_json::from_slice(&bytes).map_err(|_| ScmError::Protocol)?;
            if self.worktree_receipt(repo, Path::new(&record.path)) != entry.path() {
                return Err(ScmError::Protocol);
            }
            let exists = std::fs::symlink_metadata(&record.path);
            record.phase = match exists {
                Ok(meta)
                    if meta.is_dir()
                        && !meta.file_type().is_symlink()
                        && record.device == Some(meta.dev())
                        && record.inode == Some(meta.ino()) =>
                {
                    record.phase
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing".into(),
                _ => "needsInspection".into(),
            };
            result.push(record);
        }
        result.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(result)
    }
    pub(super) fn worktree_action(
        &self,
        repo: &GitRepository,
        action: &ScmAction,
    ) -> ScmResult<Vec<OsString>> {
        match action {
            ScmAction::CreateWorktree { name, base, path } => {
                self.branch_name(repo, name)?;
                if !matches!(base.len(), 40 | 64) || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(ScmError::Invalid("Choose an exact base commit".into()));
                }
                self.read(
                    repo.root(),
                    &["cat-file", "-e", &format!("{base}^{{commit}}")],
                )?;
                let destination = self.destination(repo, path)?;
                if std::fs::symlink_metadata(&destination).is_ok()
                    || self.worktree_receipt(repo, &destination).exists()
                {
                    return Err(ScmError::Invalid("Destination or retained worktree intent already exists. Inspect it before choosing another operation.".into()));
                }
                Ok(argv(&[
                    "worktree",
                    "add",
                    "-b",
                    name,
                    "--",
                    destination.to_str().ok_or(ScmError::Protocol)?,
                    base,
                ]))
            }
            ScmAction::RemoveWorktree { path } => {
                let root = Path::new(path).canonicalize()?;
                let record = self
                    .managed_worktrees(repo)?
                    .into_iter()
                    .find(|r| Path::new(&r.path) == root && r.phase == "ready")
                    .ok_or_else(|| {
                        ScmError::Invalid(
                            "Only an intact worktree created by CodeSwitchOS can be removed here"
                                .into(),
                        )
                    })?;
                if root == repo.root() {
                    return Err(ScmError::Invalid(
                        "Switch to another working copy before removing this one".into(),
                    ));
                }
                let target = self.open(&root)?;
                if target.common_dir() != repo.common_dir() {
                    return Err(ScmError::Changed);
                }
                let status = self.status(&target)?;
                require_clean(&status)?;
                let ignored = self.read(
                    &root,
                    &[
                        "ls-files",
                        "--others",
                        "--ignored",
                        "--exclude-standard",
                        "-z",
                    ],
                )?;
                if !ignored.is_empty() {
                    return Err(ScmError::Invalid("This worktree contains ignored files. Preserve or remove those files before deleting its folder.".into()));
                }
                if status.branch.as_deref() != Some(record.branch.as_str()) {
                    return Err(ScmError::Changed);
                }
                Ok(argv(&[
                    "worktree",
                    "remove",
                    "--",
                    root.to_str().ok_or(ScmError::Protocol)?,
                ]))
            }
            _ => Err(ScmError::Protocol),
        }
    }
    pub(super) fn begin_worktree_action(
        &self,
        repo: &GitRepository,
        action: &ScmAction,
    ) -> ScmResult<()> {
        if let ScmAction::CreateWorktree { name, base, path } = action {
            let destination = self.destination(repo, path)?;
            if std::fs::symlink_metadata(&destination).is_ok() {
                return Err(ScmError::Changed);
            }
            let record = ManagedWorktree {
                path: destination.to_string_lossy().into_owned(),
                branch: name.clone(),
                base: base.clone(),
                phase: "intent".into(),
                device: None,
                inode: None,
            };
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(self.worktree_receipt(repo, &destination))?;
            file.write_all(&serde_json::to_vec(&record).map_err(|_| ScmError::Protocol)?)?;
            file.sync_all()?;
        }
        Ok(())
    }
    pub(super) fn finish_worktree_action(
        &self,
        repo: &GitRepository,
        action: &ScmAction,
    ) -> ScmResult<()> {
        match action {
            ScmAction::CreateWorktree { name, base, path } => {
                let target = self.open(Path::new(path))?;
                if target.common_dir() != repo.common_dir() {
                    return Err(ScmError::Changed);
                }
                let status = self.status(&target)?;
                if status.branch.as_deref() != Some(name) || status.head.as_deref() != Some(base) {
                    return Err(ScmError::Changed);
                }
                let record = ManagedWorktree {
                    path: target.root().to_string_lossy().into_owned(),
                    branch: name.clone(),
                    base: base.clone(),
                    phase: "ready".into(),
                    device: Some(target.root.dev),
                    inode: Some(target.root.ino),
                };
                let receipt = self.worktree_receipt(repo, target.root());
                let mut file = OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(receipt)?;
                file.write_all(&serde_json::to_vec(&record).map_err(|_| ScmError::Protocol)?)?;
                file.sync_all()?;
            }
            ScmAction::RemoveWorktree { path } => {
                if std::fs::symlink_metadata(path).is_ok() {
                    return Err(ScmError::Changed);
                }
                let requested = Path::new(path);
                let canonical = requested
                    .parent()
                    .ok_or(ScmError::Protocol)?
                    .canonicalize()?
                    .join(requested.file_name().ok_or(ScmError::Protocol)?);
                std::fs::remove_file(self.worktree_receipt(repo, &canonical))?;
            }
            _ => {}
        }
        Ok(())
    }
}
