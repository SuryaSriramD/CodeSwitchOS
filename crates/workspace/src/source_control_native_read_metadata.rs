use super::*;
use git2::WorktreeLockStatus;

pub(super) fn open(path: &Path) -> ScmResult<GitRepository> {
    let root = DirectoryIdentity::open(path)?;
    if has_control(root.path.as_os_str().as_bytes()) {
        return Err(unsupported());
    }
    let repo = Repository::open(&root.path).map_err(git)?;
    if repo.is_bare() || repo.workdir().ok_or_else(unsupported)?.canonicalize()? != root.path {
        return Err(unsupported());
    }
    let git_dir = DirectoryIdentity::open(repo.path())?;
    let common = DirectoryIdentity::open(repo.commondir())?;
    let mut hash = Sha256::new();
    for item in [&root, &git_dir, &common] {
        digest_part(&mut hash, item.path.as_os_str().as_bytes());
        hash.update(item.dev.to_le_bytes());
        hash.update(item.ino.to_le_bytes());
    }
    Ok(GitRepository {
        root,
        git: git_dir,
        common,
        id: format!("{:x}", hash.finalize()),
    })
}
pub(super) fn repository(expected: &GitRepository) -> ScmResult<Repository> {
    expected.verify()?;
    if open(expected.root())?.id != expected.id {
        return Err(ScmError::Changed);
    }
    Repository::open(expected.root()).map_err(git)
}
pub(super) fn copies(repository: &GitRepository) -> ScmResult<Vec<ScmWorkingCopy>> {
    let repo = self::repository(repository)?;
    let main = Repository::open(repo.commondir()).map_err(git)?;
    let root = main.workdir().ok_or_else(unsupported)?;
    let mut paths = vec![(root.to_path_buf(), false)];
    let names = main.worktrees().map_err(git)?;
    if names.len() > 127 {
        return Err(ScmError::OutputLimit);
    }
    for name in names.iter_bytes() {
        let name = text(name)?;
        let worktree = main.find_worktree(&name).map_err(git)?;
        worktree.validate().map_err(git)?;
        paths.push((
            worktree.path().to_path_buf(),
            !matches!(
                worktree.is_locked().map_err(git)?,
                WorktreeLockStatus::Unlocked
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(paths.len());
    for (path, locked) in paths {
        // Unsupported/missing registered paths stay unavailable, never become
        // a guessed writable copy or an unverified CLI discovery fallback.
        let copy = open(&path)?;
        if copy.common != repository.common || !seen.insert(copy.id.clone()) {
            return Err(ScmError::Changed);
        }
        let name = copy
            .root()
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(unsupported)?
            .to_owned();
        result.push(ScmWorkingCopy {
            id: copy.id.clone(),
            working_copy_id: None,
            name,
            path: copy.root().to_string_lossy().into_owned(),
            kind: if copy.git == copy.common {
                "original"
            } else {
                "worktree"
            }
            .into(),
            writable: !locked,
            blocked_reason: locked.then(|| "Git worktree is locked".into()),
        });
    }
    // Keep the main project first, matching the existing Git catalog/UI.
    // Linked entries remain deterministic by canonical path, regardless of
    // which working copy the caller currently selected.
    result.sort_by(|a, b| (a.kind != "original", &a.path).cmp(&(b.kind != "original", &b.path)));
    Ok(result)
}
/// Conservative preflight before libgit2's list-building routines. Limits are
/// checked again afterward. This does not claim cancellation inside libgit2.
pub(super) fn preflight(
    repo: &Repository,
    repository: &GitRepository,
    deadline: Instant,
) -> ScmResult<()> {
    for path in [
        repository.git_dir().join("index"),
        repository.common_dir().join("config"),
        repository.git_dir().join("config.worktree"),
    ] {
        check_deadline(deadline)?;
        read_optional(&path, 32 * 1024 * 1024)?;
    }
    // This reader does not reconstruct alternate ancestry semantics or a
    // sparse/submodule view. Refuse rather than publish different graph counts.
    for path in [
        repository.root().join(".gitmodules"),
        repository.common_dir().join("shallow"),
        repository.common_dir().join("info/grafts"),
    ] {
        if read_optional(&path, 1024 * 1024)?.is_some() {
            return Err(unsupported());
        }
    }
    if let Some(replacement) = repo.references_glob("refs/replace/*").map_err(git)?.next() {
        replacement.map_err(git)?;
        return Err(unsupported());
    }
    let config = repo.config().map_err(git)?.snapshot().map_err(git)?;
    let mut entries = config.entries(None).map_err(git)?;
    let mut config_bytes = 0usize;
    let mut config_count = 0usize;
    while let Some(entry) = entries.next() {
        check_deadline(deadline)?;
        let entry = entry.map_err(git)?;
        config_count += 1;
        config_bytes = config_bytes
            .checked_add(entry.name_bytes().len())
            .and_then(|n| n.checked_add(entry.value_bytes().len()))
            .ok_or(ScmError::OutputLimit)?;
        if config_count > MAX_FILES || config_bytes > MAX_OUTPUT {
            return Err(ScmError::OutputLimit);
        }
        // This first path does not approximate external clean/smudge results or
        // repository extensions with changed object/index interpretation.
        if entry.name_bytes().starts_with(b"extensions.")
            || entry
                .name_bytes()
                .eq_ignore_ascii_case(b"core.sparsecheckout")
        {
            return Err(unsupported());
        }
    }
    let index = repo.index().map_err(git)?;
    if index.len() > MAX_FILES {
        return Err(unsupported());
    }
    let mut tracked = BTreeSet::new();
    let mut file_bytes = 0u64;
    for entry in index.iter() {
        check_deadline(deadline)?;
        if entry.mode == 0o160000 || entry.path.len() > 4096 {
            return Err(unsupported());
        }
        let name = text(&entry.path)?;
        valid_path(&name)?;
        tracked.insert(PathBuf::from(&name));
        // Tracked files remain relevant even if a later ignore rule matches
        // their parent. Check them independently before list construction.
        let bytes = working_bytes(repository, &name, MAX_FILE)?;
        file_bytes = file_bytes
            .checked_add(bytes.as_ref().map_or(0, |b| b.len()) as u64)
            .ok_or(ScmError::OutputLimit)?;
        if file_bytes > MAX_CONTENT as u64 {
            return Err(ScmError::OutputLimit);
        }
        filter_supported(
            repo,
            Path::new(std::str::from_utf8(&entry.path).map_err(|_| unsupported())?),
        )?;
    }
    let mut queue = vec![(repository.root().to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((directory, depth)) = queue.pop() {
        if depth > 128 {
            return Err(ScmError::OutputLimit);
        }
        for item in std::fs::read_dir(directory)? {
            check_deadline(deadline)?;
            let item = item?;
            let path = item.path();
            let relative = path
                .strip_prefix(repository.root())
                .map_err(|_| unsupported())?;
            if relative == Path::new(".git") {
                continue;
            }
            visited += 1;
            if visited > MAX_FILES {
                return Err(ScmError::OutputLimit);
            }
            let relative_text = text(relative.as_os_str().as_bytes())?;
            valid_path(&relative_text)?;
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                if !repo.status_should_ignore(relative).map_err(git)? {
                    queue.push((path, depth + 1));
                }
            } else if !metadata.is_file() && !metadata.file_type().is_symlink() {
                return Err(unsupported());
            } else if !tracked.contains(relative)
                && !repo.status_should_ignore(relative).map_err(git)?
            {
                filter_supported(repo, relative)?;
                file_bytes = file_bytes
                    .checked_add(metadata.len())
                    .ok_or(ScmError::OutputLimit)?;
                if metadata.len() > MAX_FILE as u64 || file_bytes > MAX_CONTENT as u64 {
                    return Err(ScmError::OutputLimit);
                }
            }
        }
    }
    check_deadline(deadline)
}

// Default libgit2 does not execute external clean/smudge commands. Refuse an
// actually selected custom filter rather than silently displaying CLI-inexact
// status; unrelated global filter definitions (for example LFS) are harmless.
fn filter_supported(repo: &Repository, path: &Path) -> ScmResult<()> {
    let value = repo
        .get_attr_bytes(path, "filter", git2::AttrCheckFlags::FILE_THEN_INDEX)
        .map_err(git)?;
    match git2::AttrValue::from_bytes(value) {
        git2::AttrValue::Unspecified | git2::AttrValue::False => Ok(()),
        _ => Err(unsupported()),
    }
}
