//! Fixed libgit2 read path. Never invokes GitEngine's command transport.
//! Unsupported repositories fail explicitly; there is no CLI fallback.
use super::*;
use git2::{BranchType, ErrorCode, Repository, Status, StatusOptions};
use std::{collections::BTreeSet, time::Instant};
#[path = "source_control_native_read_diff.rs"]
mod diff;
#[path = "source_control_native_read_entries.rs"]
mod entry_states;
#[path = "source_control_native_read_metadata.rs"]
mod metadata;

#[path = "source_control_native_commit.rs"]
mod commit;
#[path = "source_control_native_worktree_records.rs"]
mod worktree_records;

#[path = "source_control_native_history.rs"]
mod history;
#[path = "source_control_native_publication.rs"]
mod publication;
pub use publication::{
    NativePublicationCapture, NativePublicationGitData, PublicationFile, PublicationGitCommit,
    PublicationGitDataManifest, PublicationGitIdentity, PublicationGitObject,
    PublicationGitTreeEntry, PublicationSnapshot,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeGitRead;
impl NativeGitRead {
    pub fn open(&self, path: &Path) -> ScmResult<GitRepository> {
        metadata::open(path)
    }
    pub fn list_working_copies(
        &self,
        repository: &GitRepository,
    ) -> ScmResult<Vec<ScmWorkingCopy>> {
        let before = metadata::open(repository.root())?;
        if before.id != repository.id {
            return Err(ScmError::Changed);
        }
        let first = metadata::copies(repository)?;
        if metadata::copies(repository)? != first
            || metadata::open(repository.root())?.id != repository.id
        {
            return Err(ScmError::Changed);
        }
        Ok(first)
    }
    pub fn status(&self, repository: &GitRepository) -> ScmResult<ScmStatus> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let before = metadata::open(repository.root())?;
        if before.id != repository.id {
            return Err(ScmError::Changed);
        }
        let first = observe(repository, deadline)?;
        let second = observe(repository, deadline)?;
        if first.state_token != second.state_token
            || metadata::open(repository.root())?.id != repository.id
        {
            return Err(ScmError::Changed);
        }
        check_deadline(deadline)?;
        Ok(second)
    }
    pub fn diff(
        &self,
        repository: &GitRepository,
        token: &str,
        path: &str,
        layer: ScmLayer,
    ) -> ScmResult<ScmDiff> {
        diff::read(self, repository, token, path, layer)
    }
}
fn unsupported() -> ScmError {
    ScmError::Invalid(
        "This repository needs a Git feature that this view does not support yet.".into(),
    )
}
fn git(error: git2::Error) -> ScmError {
    // Native error messages may contain filesystem/config content. Preserve a
    // fixed unavailable classification rather than exporting arbitrary bytes.
    match error.code() {
        ErrorCode::NotFound | ErrorCode::UnbornBranch => unsupported(),
        _ => ScmError::Protocol,
    }
}
fn check_deadline(deadline: Instant) -> ScmResult<()> {
    if Instant::now() >= deadline {
        Err(ScmError::OutputLimit)
    } else {
        Ok(())
    }
}
fn text(bytes: &[u8]) -> ScmResult<String> {
    let value = std::str::from_utf8(bytes).map_err(|_| unsupported())?;
    if value.len() > 4096 || has_control(bytes) {
        return Err(unsupported());
    }
    Ok(value.to_owned())
}
fn observe(repository: &GitRepository, deadline: Instant) -> ScmResult<ScmStatus> {
    let repo = metadata::repository(repository)?;
    metadata::preflight(&repo, repository, deadline)?;
    let mut conflicts = entry_states::conflicts(&repo, deadline)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .include_unmodified(false)
        .include_unreadable(true)
        .exclude_submodules(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false)
        .no_refresh(true)
        .update_index(false);
    let entries = repo.statuses(Some(&mut options)).map_err(git)?;
    check_deadline(deadline)?;
    if entries.len() > MAX_FILES {
        return Err(ScmError::OutputLimit);
    }
    let mut files = Vec::with_capacity(entries.len());
    for item in entries.iter() {
        check_deadline(deadline)?;
        let flags = item.status();
        if flags.contains(Status::IGNORED) || flags.is_empty() {
            continue;
        }
        if flags.intersects(Status::INDEX_RENAMED | Status::WT_RENAMED | Status::WT_UNREADABLE) {
            return Err(unsupported());
        }
        let path = text(item.path_bytes())?;
        valid_path(&path)?;
        let (index_status, worktree_status) = if flags.contains(Status::CONFLICTED) {
            conflicts.remove(&path).ok_or_else(unsupported)?
        } else if conflicts.contains_key(&path) {
            return Err(ScmError::Changed);
        } else if flags.contains(Status::WT_NEW) {
            ("?", "?")
        } else {
            (status_code(flags, true), status_code(flags, false))
        };
        files.push(ScmFileEntry {
            path,
            old_path: None,
            index_status: index_status.into(),
            worktree_status: worktree_status.into(),
            conflicted: flags.contains(Status::CONFLICTED),
        });
    }
    if !conflicts.is_empty() {
        return Err(ScmError::Changed);
    }
    // Unique exact object/mode pairs only. Edited or ambiguous pairs remain
    // truthful separate entries instead of making the whole repository fail.
    entry_states::exact_renames(&repo, &mut files, deadline)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let head_ref = match repo.head() {
        Ok(head) => Some(head),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git(error)),
    };
    let head = head_ref
        .as_ref()
        .and_then(|h| h.target())
        .map(|id| id.to_string());
    let branch = if repo.head_detached().map_err(git)? {
        None
    } else {
        match repo
            .find_reference("HEAD")
            .map_err(git)?
            .symbolic_target_bytes()
        {
            Some(name) => Some(text(
                name.strip_prefix(b"refs/heads/").ok_or_else(unsupported)?,
            )?),
            None => return Err(unsupported()),
        }
    };
    let mut branches = Vec::new();
    for item in repo.branches(Some(BranchType::Local)).map_err(git)? {
        check_deadline(deadline)?;
        if branches.len() >= MAX_FILES {
            return Err(ScmError::OutputLimit);
        }
        let (value, _) = item.map_err(git)?;
        let name = text(value.name_bytes().map_err(git)?)?;
        branches.push(ScmBranch {
            current: branch.as_ref() == Some(&name),
            name,
        });
    }
    branches.sort_by(|a, b| a.name.cmp(&b.name));
    let names = repo.remotes().map_err(git)?;
    if names.len() > 128 {
        return Err(ScmError::OutputLimit);
    }
    let mut remotes = names
        .iter_bytes()
        .map(text)
        .collect::<ScmResult<Vec<_>>>()?;
    remotes.sort();
    let (mut upstream, mut ahead, mut behind) = (None, 0, 0);
    if let (Some(name), Some(head_ref)) = (&branch, &head_ref) {
        let branch_ref = repo.find_branch(name, BranchType::Local).map_err(git)?;
        match branch_ref.upstream() {
            Ok(value) => {
                upstream = Some(text(value.name_bytes().map_err(git)?)?);
                let local = ancestors(&repo, head_ref.target().ok_or_else(unsupported)?, deadline)?;
                let remote = ancestors(
                    &repo,
                    value.get().target().ok_or_else(unsupported)?,
                    deadline,
                )?;
                ahead = local.difference(&remote).count() as u64;
                behind = remote.difference(&local).count() as u64;
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git(error)),
        }
    }
    let mut status = ScmStatus {
        root_path: repository.root().to_string_lossy().into_owned(),
        branch,
        head,
        state_token: String::new(),
        entries: files,
        branches,
        remotes,
        upstream,
        ahead,
        behind,
        working_copies: metadata::copies(repository)?,
    };
    status.state_token = token(repository, &status, deadline)?;
    check_deadline(deadline)?;
    Ok(status)
}
fn status_code(flags: Status, index: bool) -> &'static str {
    let choices = if index {
        [
            (Status::INDEX_NEW, "A"),
            (Status::INDEX_DELETED, "D"),
            (Status::INDEX_TYPECHANGE, "T"),
            (Status::INDEX_MODIFIED, "M"),
        ]
    } else {
        [
            (Status::WT_DELETED, "D"),
            (Status::WT_TYPECHANGE, "T"),
            (Status::WT_MODIFIED, "M"),
            (Status::WT_UNREADABLE, "U"),
        ]
    };
    choices
        .into_iter()
        .find(|(flag, _)| flags.contains(*flag))
        .map_or(".", |(_, code)| code)
}
fn token(repository: &GitRepository, status: &ScmStatus, deadline: Instant) -> ScmResult<String> {
    let mut hash = Sha256::new();
    digest_part(&mut hash, b"codeswitch.native-git-read.v1");
    digest_part(&mut hash, repository.id.as_bytes());
    let bytes = serde_json::to_vec(status).map_err(|_| ScmError::Protocol)?;
    if bytes.len() > MAX_OUTPUT {
        return Err(ScmError::OutputLimit);
    }
    digest_part(&mut hash, &bytes);
    for path in [
        repository.git_dir().join("index"),
        repository.common_dir().join("config"),
        repository.git_dir().join("config.worktree"),
    ] {
        check_deadline(deadline)?;
        digest_part(
            &mut hash,
            &read_optional(&path, 32 * 1024 * 1024)?.unwrap_or_default(),
        );
    }
    let mut consumed = 0usize;
    for entry in &status.entries {
        check_deadline(deadline)?;
        let bytes = working_bytes(repository, &entry.path, MAX_FILE)?;
        consumed = consumed
            .checked_add(bytes.as_ref().map_or(0, Vec::len))
            .ok_or(ScmError::OutputLimit)?;
        if consumed > MAX_CONTENT {
            return Err(ScmError::OutputLimit);
        }
        digest_part(&mut hash, entry.path.as_bytes());
        hash.update([u8::from(bytes.is_some())]);
        if let Some(bytes) = bytes {
            digest_part(&mut hash, &bytes);
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn ancestors(
    repo: &Repository,
    start: git2::Oid,
    deadline: Instant,
) -> ScmResult<BTreeSet<git2::Oid>> {
    let odb = repo.odb().map_err(git)?;
    let mut queue = vec![start];
    let mut seen = BTreeSet::new();
    let mut bytes = 0usize;
    while let Some(id) = queue.pop() {
        check_deadline(deadline)?;
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > MAX_FILES {
            return Err(ScmError::OutputLimit);
        }
        let (size, kind) = odb.read_header(id).map_err(git)?;
        bytes = bytes.checked_add(size).ok_or(ScmError::OutputLimit)?;
        if kind != git2::ObjectType::Commit || size > 1024 * 1024 || bytes > MAX_OUTPUT {
            return Err(ScmError::OutputLimit);
        }
        let commit = repo.find_commit(id).map_err(git)?;
        if commit.parent_count() > 128 {
            return Err(ScmError::OutputLimit);
        }
        queue.extend(commit.parent_ids());
        if queue.len() > MAX_FILES {
            return Err(ScmError::OutputLimit);
        }
    }
    Ok(seen)
}

#[cfg(test)]
#[path = "source_control_native_read_tests.rs"]
mod tests;
