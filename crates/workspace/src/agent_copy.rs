//! Immutable on-disk project checkpoints for independent peer repositories.
//! These data helpers grant no writer, process, or deletion authority.
use crate::source_control::GitEngine;
use crate::{
    capture, materialize, reopen_baseline, Error, ManagedRepository, Result, Snapshot,
    SnapshotLimits,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
};

#[path = "agent_copy_retained.rs"]
mod retained;
pub use retained::RetainedAgentCopy;

/// Fresh materialization provenance; cannot be reconstructed from JSON or a
/// saved receipt. The caller still obtains writer admission independently.
pub struct NewAgentCopy {
    repository: ManagedRepository,
    directory: File,
}
impl NewAgentCopy {
    pub fn repository(&self) -> &ManagedRepository {
        &self.repository
    }
    pub fn directory(&self) -> BorrowedFd<'_> {
        self.directory.as_fd()
    }
}

/// Contains source bytes: persist only through the encrypted application store.
#[derive(Clone, Serialize, Deserialize)]
pub struct AgentBaseline {
    snapshot: Snapshot,
    source_state_token: String,
    repository_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_source_format: Option<u32>,
}
impl AgentBaseline {
    pub(crate) fn native_clean(
        snapshot: Snapshot,
        state_token: String,
        repository_id: String,
    ) -> Self {
        Self {
            snapshot,
            source_state_token: state_token,
            repository_id,
            native_source_format: Some(1),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn source_state_token(&self) -> &str {
        &self.source_state_token
    }
    pub fn repository_id(&self) -> &str {
        &self.repository_id
    }
    /// Includes index/HEAD changes and newly created untracked files, in addition
    /// to the captured paths checked by Snapshot::verify_source.
    pub fn verify_source(&self) -> Result<()> {
        self.snapshot.verify_integrity()?;
        if let Some(format) = self.native_source_format {
            if format != 1 {
                return Err(Error::Integrity);
            }
            let reader = crate::source_control::NativeGitRead;
            let repo = reader
                .open(self.snapshot.source_root())
                .map_err(git_error)?;
            let current = reader
                .capture_clean_agent_baseline(&repo)
                .map_err(git_error)?;
            if current.repository_id != self.repository_id
                || current.source_state_token != self.source_state_token
                || current.snapshot.id() != self.snapshot.id()
            {
                return Err(Error::SourceChanged);
            }
            return Ok(());
        }
        let engine = GitEngine::discover().map_err(git_error)?;
        let repo = engine
            .open(self.snapshot.source_root())
            .map_err(git_error)?;
        if repo.id() != self.repository_id
            || engine.status(&repo).map_err(git_error)?.state_token != self.source_state_token
            || !self.snapshot.verify_source()?.is_clean()
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
}
fn git_error(error: impl std::fmt::Display) -> Error {
    Error::Unsupported(error.to_string())
}

/// Capture the visible saved project without changing HEAD, index, files, hooks
/// or credentials. Ignored untracked files are excluded by Git status. Unsaved
/// editor buffers must be resolved by the caller before this native operation.
pub fn capture_baseline(source: &Path, limits: SnapshotLimits) -> Result<AgentBaseline> {
    let engine = GitEngine::discover().map_err(git_error)?;
    let repo = engine.open(source).map_err(git_error)?;
    let before = engine.status(&repo).map_err(git_error)?;
    if before.entries.iter().any(|entry| entry.conflicted) {
        return Err(Error::Unsupported(
            "Resolve Git conflicts before creating an agent copy".into(),
        ));
    }
    let mut selected = BTreeSet::new();
    for entry in &before.entries {
        selected.insert(PathBuf::from(&entry.path));
        if let Some(old) = &entry.old_path {
            selected.insert(PathBuf::from(old));
        }
    }
    // Paths absent both from HEAD and working files (an index-only addition
    // subsequently deleted) are not a visible source file and need no overlay.
    let source_repo = git2::Repository::open(repo.root())?;
    let head_tree = source_repo
        .head()
        .ok()
        .and_then(|head| head.peel_to_tree().ok());
    selected.retain(|path| {
        repo.root().join(path).symlink_metadata().is_ok()
            || head_tree
                .as_ref()
                .is_some_and(|tree| tree.get_path(path).is_ok())
    });
    let snapshot = capture(
        repo.root(),
        &selected.into_iter().collect::<Vec<_>>(),
        limits,
    )?;
    let baseline = AgentBaseline {
        snapshot,
        source_state_token: before.state_token,
        repository_id: repo.id().into(),
        native_source_format: None,
    };
    baseline.verify_source()?;
    Ok(baseline)
}

/// Destination parent is created/owned by the native lifecycle journal. No
/// existing directory is replaced; the result is verified before registration.
pub fn materialize_copy(baseline: &AgentBaseline, destination: &Path) -> Result<ManagedRepository> {
    let managed = materialize(&baseline.snapshot, destination)?;
    reopen_baseline(&baseline.snapshot, &managed.root)
}

pub fn provision_copy(baseline: &AgentBaseline, destination: &Path) -> Result<NewAgentCopy> {
    let repository = materialize_copy(baseline, destination)?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&repository.root)?;
    reopen_baseline(baseline.snapshot(), &repository.root)?;
    Ok(NewAgentCopy {
        repository,
        directory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    fn git(root: &Path, args: &[&str]) {
        assert!(Command::new("/usr/bin/git")
            .arg("-C")
            .arg(root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap()
            .success());
    }
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("source");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.name", "Fixture"]);
        git(&root, &["config", "user.email", "fixture@example.invalid"]);
        fs::write(root.join("tracked.txt"), "original\n").unwrap();
        fs::write(root.join("delete.txt"), "remove\n").unwrap();
        fs::write(root.join("rename.txt"), "rename\n").unwrap();
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&root, &["add", "."]);
        git(
            &root,
            &["-c", "commit.gpgsign=false", "commit", "-qm", "baseline"],
        );
        (dir, root)
    }
    #[test]
    fn dirty_baseline_is_identical_in_independent_copies_without_source_mutation() {
        let (dir, root) = fixture();
        fs::write(root.join("tracked.txt"), "staged\n").unwrap();
        git(&root, &["add", "tracked.txt"]);
        fs::write(root.join("tracked.txt"), "saved unstaged\n").unwrap();
        fs::remove_file(root.join("delete.txt")).unwrap();
        git(&root, &["mv", "rename.txt", "renamed.txt"]);
        fs::write(root.join("new.bin"), [0, 1, 255]).unwrap();
        fs::write(root.join("ignored.txt"), "private ignored\n").unwrap();
        let index = fs::read(root.join(".git/index")).unwrap();
        let head = fs::read(root.join(".git/HEAD")).unwrap();
        let baseline = capture_baseline(&root, SnapshotLimits::default()).unwrap();
        let one = materialize_copy(&baseline, &dir.path().join("worker-one")).unwrap();
        let two = materialize_copy(&baseline, &dir.path().join("worker-two")).unwrap();
        for copy in [&one, &two] {
            assert_eq!(
                fs::read_to_string(copy.root.join("tracked.txt")).unwrap(),
                "saved unstaged\n"
            );
            assert!(!copy.root.join("delete.txt").exists());
            assert!(!copy.root.join("rename.txt").exists());
            assert!(copy.root.join("renamed.txt").exists());
            assert_eq!(fs::read(copy.root.join("new.bin")).unwrap(), [0, 1, 255]);
            assert!(!copy.root.join("ignored.txt").exists());
            assert!(!copy.root.join(".git/objects/info/alternates").exists());
        }
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
        assert_eq!(fs::read(root.join(".git/HEAD")).unwrap(), head);
        fs::write(one.root.join("tracked.txt"), "worker edit").unwrap();
        assert_eq!(
            fs::read_to_string(two.root.join("tracked.txt")).unwrap(),
            "saved unstaged\n"
        );
        baseline.verify_source().unwrap();
        fs::write(root.join("late.txt"), "external change").unwrap();
        assert!(baseline.verify_source().is_err());
    }
    #[test]
    fn packed_linked_worktree_capture_and_existing_destination_are_safe() {
        let (dir, root) = fixture();
        git(&root, &["gc", "--prune=now"]);
        let linked = dir.path().join("linked");
        git(
            &root,
            &[
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        );
        fs::write(linked.join("tracked.txt"), "linked dirty\n").unwrap();
        let baseline = capture_baseline(&linked, SnapshotLimits::default()).unwrap();
        let copy = materialize_copy(&baseline, &dir.path().join("worker")).unwrap();
        assert_eq!(
            fs::read_to_string(copy.root.join("tracked.txt")).unwrap(),
            "linked dirty\n"
        );
        assert!(materialize_copy(&baseline, &copy.root).is_err());
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "original\n"
        );
    }
}
