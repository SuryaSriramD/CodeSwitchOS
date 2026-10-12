//! Bounded committed-tree capture for publication review. No command, hook,
//! credential helper, repository mutation or network is reachable here.
use super::*;
use serde::{Deserialize, Serialize};
const MAX_COMMIT_CHANGES: usize = 128;
const MAX_PATCH_BYTES: usize = 256 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub old_blob: String,
    pub new_blob: String,
    pub old_mode: u32,
    pub new_mode: u32,
    /// Binary content is identified by exact blob IDs, not rendered as text.
    pub binary_content_omitted: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicationSnapshot {
    pub repository_id: String,
    pub state_token: String,
    pub commit: String,
    pub tree: String,
    pub base_commit: String,
    pub base_tree: String,
    pub files: Vec<PublicationFile>,
    pub patch: String,
    pub patch_digest: String,
}
/// This is original native read custody, not serialized publication authority.
/// Keep it while preparing exact approval; the current source must revalidate.
pub struct NativePublicationCapture {
    repository: GitRepository,
    snapshot: PublicationSnapshot,
}
impl NativePublicationCapture {
    pub fn snapshot(&self) -> &PublicationSnapshot {
        &self.snapshot
    }
    pub fn revalidate(&self) -> ScmResult<()> {
        let current =
            NativeGitRead.capture_publication(&self.repository, &self.snapshot.base_commit)?;
        if current.snapshot != self.snapshot {
            return Err(ScmError::Changed);
        }
        Ok(())
    }
}
impl NativeGitRead {
    pub fn capture_publication(
        &self,
        repository: &GitRepository,
        base: &str,
    ) -> ScmResult<NativePublicationCapture> {
        let deadline = Instant::now() + Duration::from_secs(10);
        if base.len() != 40
            || !base
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(unsupported());
        }
        let before = self.status(repository)?;
        if !before.entries.is_empty() {
            return Err(ScmError::Changed);
        }
        let repo = metadata::repository(repository)?;
        metadata::preflight(&repo, repository, deadline)?;
        let head = before.head.as_ref().ok_or_else(unsupported)?;
        let commit = repo
            .find_commit(git2::Oid::from_str(head).map_err(git)?)
            .map_err(git)?;
        let base = repo
            .find_commit(git2::Oid::from_str(base).map_err(git)?)
            .map_err(git)?;
        if commit.id() == base.id() || !bounded_ancestor(&repo, commit.id(), base.id(), deadline)? {
            return Err(unsupported());
        }
        let tree = commit.tree().map_err(git)?;
        let base_tree = base.tree().map_err(git)?;
        let mut options = git2::DiffOptions::new();
        options
            .include_typechange(true)
            .context_lines(3)
            .id_abbrev(40);
        let diff = repo
            .diff_tree_to_tree(Some(&base_tree), Some(&tree), Some(&mut options))
            .map_err(git)?;
        check_deadline(deadline)?;
        if diff.deltas().len() == 0 || diff.deltas().len() > MAX_COMMIT_CHANGES {
            return Err(ScmError::OutputLimit);
        }
        let mut patch = Vec::new();
        let mut bounded = true;
        let printed = diff.print(git2::DiffFormat::Patch, |_, _, line| {
            if Instant::now() >= deadline
                || patch
                    .len()
                    .saturating_add(line.content().len())
                    .saturating_add(1)
                    > MAX_PATCH_BYTES
            {
                bounded = false;
                return false;
            }
            if matches!(line.origin(), '+' | '-' | ' ') {
                patch.push(line.origin() as u8);
            }
            patch.extend_from_slice(line.content());
            true
        });
        if !bounded {
            return Err(ScmError::OutputLimit);
        }
        printed.map_err(git)?;
        let mut files = Vec::new();
        for delta in diff.deltas() {
            check_deadline(deadline)?;
            let old = delta.old_file();
            let new = delta.new_file();
            // Submodules and special objects require a separate publication codec.
            if [old.mode(), new.mode()]
                .iter()
                .any(|mode| matches!(mode, git2::FileMode::Commit | git2::FileMode::Tree))
            {
                return Err(unsupported());
            }
            let path = text(
                new.path_bytes()
                    .or_else(|| old.path_bytes())
                    .ok_or_else(unsupported)?,
            )?;
            valid_path(&path)?;
            let previous_path = old
                .path_bytes()
                .map(text)
                .transpose()?
                .filter(|old| old != &path);
            if let Some(old) = &previous_path {
                valid_path(old)?;
            }
            files.push(PublicationFile {
                path,
                previous_path,
                old_blob: old.id().to_string(),
                new_blob: new.id().to_string(),
                old_mode: old.mode().into(),
                new_mode: new.mode().into(),
                binary_content_omitted: delta.flags().contains(git2::DiffFlags::BINARY),
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        if files.windows(2).any(|w| w[0].path == w[1].path) {
            return Err(unsupported());
        }
        let patch_digest = format!("{:x}", Sha256::digest(&patch));
        let patch = String::from_utf8(patch).map_err(|_| unsupported())?;
        check_deadline(deadline)?;
        if self.status(repository)? != before {
            return Err(ScmError::Changed);
        }
        check_deadline(deadline)?;
        let snapshot = PublicationSnapshot {
            repository_id: repository.id().into(),
            state_token: before.state_token,
            commit: commit.id().to_string(),
            tree: tree.id().to_string(),
            base_commit: base.id().to_string(),
            base_tree: base_tree.id().to_string(),
            files,
            patch,
            patch_digest,
        };
        Ok(NativePublicationCapture {
            repository: repository.clone(),
            snapshot,
        })
    }
}

fn bounded_ancestor(
    repo: &git2::Repository,
    head: git2::Oid,
    base: git2::Oid,
    deadline: Instant,
) -> ScmResult<bool> {
    let mut pending = std::collections::VecDeque::from([head]);
    let mut seen = std::collections::BTreeSet::new();
    let odb = repo.odb().map_err(git)?;
    while let Some(id) = pending.pop_front() {
        check_deadline(deadline)?;
        if id == base {
            return Ok(true);
        }
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > 4096 {
            return Err(ScmError::OutputLimit);
        }
        let (size, kind) = odb.read_header(id).map_err(git)?;
        if size > 1024 * 1024 || kind != git2::ObjectType::Commit {
            return Err(ScmError::OutputLimit);
        }
        let commit = repo.find_commit(id).map_err(git)?;
        if commit.parent_count() > 64 {
            return Err(ScmError::OutputLimit);
        }
        for parent in commit.parent_ids() {
            if pending.len() >= 4096 {
                return Err(ScmError::OutputLimit);
            }
            pending.push_back(parent);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn commit(repo: &git2::Repository, root: &Path, content: impl AsRef<[u8]>) -> String {
        std::fs::write(root.join("file.txt"), content).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("file.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let who = git2::Signature::now("Publication fixture", "fixture@example.invalid").unwrap();
        let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
        let parents = parent.iter().collect::<Vec<_>>();
        repo.commit(Some("HEAD"), &who, &who, "Fixture commit", &tree, &parents)
            .unwrap()
            .to_string()
    }
    #[test]
    fn exact_commit_tree_diff_and_original_repository_are_revalidated_without_git_processes() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(directory.path()).unwrap();
        let base = commit(&repo, directory.path(), "before\n");
        let expected = commit(&repo, directory.path(), "after\n");
        let launches = GitLaunchObservation::begin();
        let repository = NativeGitRead.open(directory.path()).unwrap();
        let capture = NativeGitRead
            .capture_publication(&repository, &base)
            .unwrap();
        assert_eq!(capture.snapshot().commit, expected);
        assert_eq!(capture.snapshot().base_commit, base);
        assert_eq!(capture.snapshot().files.len(), 1);
        assert_eq!(capture.snapshot().files[0].path, "file.txt");
        assert!(capture.snapshot().patch.contains("+after"));
        assert!(!capture.snapshot().files[0].binary_content_omitted);
        capture.revalidate().unwrap();
        assert!(launches.finish().is_some());
        std::fs::write(directory.path().join("file.txt"), "uncommitted").unwrap();
        assert!(capture.revalidate().is_err());
        assert!(NativeGitRead
            .capture_publication(&repository, &base)
            .is_err());
    }
    #[test]
    fn changed_head_wrong_base_and_replaced_repository_cannot_reuse_review() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("copy");
        std::fs::create_dir(&path).unwrap();
        let repo = git2::Repository::init(&path).unwrap();
        let base = commit(&repo, &path, "before\n");
        let expected = commit(&repo, &path, "after\n");
        let repository = NativeGitRead.open(&path).unwrap();
        let capture = NativeGitRead
            .capture_publication(&repository, &base)
            .unwrap();
        assert!(NativeGitRead
            .capture_publication(&repository, &expected)
            .is_err());
        assert!(NativeGitRead
            .capture_publication(&repository, "HEAD~1")
            .is_err());
        assert!(NativeGitRead
            .capture_publication(&repository, &"a".repeat(40))
            .is_err());
        commit(&repo, &path, "new head\n");
        assert!(capture.revalidate().is_err());
        drop(repo);
        std::fs::rename(&path, directory.path().join("original-copy")).unwrap();
        git2::Repository::init(&path).unwrap();
        assert!(capture.revalidate().is_err());
    }
    #[test]
    fn binary_changes_have_explicit_omissions_and_exact_blob_ids() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(directory.path()).unwrap();
        let base = commit(&repo, directory.path(), b"before\0binary");
        commit(&repo, directory.path(), b"after\0binary");
        let repository = NativeGitRead.open(directory.path()).unwrap();
        let capture = NativeGitRead
            .capture_publication(&repository, &base)
            .unwrap();
        assert!(capture.snapshot().files[0].binary_content_omitted);
        assert_ne!(
            capture.snapshot().files[0].old_blob,
            capture.snapshot().files[0].new_blob
        );
        capture.revalidate().unwrap();
    }
}
