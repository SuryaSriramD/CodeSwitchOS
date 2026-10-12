//! Bounded committed-tree capture for publication review. No command, hook,
//! credential helper, repository mutation or network is reachable here.
use super::*;
use serde::{Deserialize, Serialize};
#[path = "source_control_native_publication_git_data.rs"]
mod git_data;
pub use git_data::{
    NativePublicationGitData, PublicationGitCommit, PublicationGitDataManifest,
    PublicationGitIdentity, PublicationGitObject, PublicationGitTreeEntry,
};
const MAX_COMMIT_CHANGES: usize = 128;
const MAX_PATCH_BYTES: usize = 256 * 1024;
const MAX_BLOB_OBJECT: usize = 1024 * 1024;
const MAX_TREE_OBJECT: usize = 256 * 1024;
const MAX_OBJECT_BYTES: usize = 64 * 1024 * 1024;
const MAX_TREE_ENTRIES: usize = 20_000;
const MAX_TREES: usize = 2048;
const MAX_TREE_DEPTH: usize = 64;
#[cfg(test)]
thread_local! { static DIFF_EXPANSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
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
    /// Compare every regular file's exact path, bytes and executable mode against
    /// authenticated immutable merge data. A Git SHA is never a merge digest.
    /// This read creates no check, approval or writer authority.
    pub fn matches_merged_tree(&self, merged: &crate::MergedSnapshotTree) -> ScmResult<bool> {
        self.matches_files(merged.files())
    }
    fn matches_files<'a>(
        &self,
        files: impl Iterator<Item = (&'a str, &'a [u8], bool)>,
    ) -> ScmResult<bool> {
        self.revalidate()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut expected = std::collections::BTreeMap::new();
        let mut bytes = 0usize;
        for (path, data, executable) in files {
            check_deadline(deadline)?;
            valid_path(path)?;
            bytes = bytes.checked_add(data.len()).ok_or(ScmError::OutputLimit)?;
            if expected.len() >= MAX_TREE_ENTRIES
                || bytes > MAX_OBJECT_BYTES
                || data.len() > MAX_BLOB_OBJECT
                || expected.insert(path, (data, executable)).is_some()
            {
                return Err(ScmError::OutputLimit);
            }
        }
        let repo = metadata::repository(&self.repository)?;
        let tree_id = git2::Oid::from_str(&self.snapshot.tree).map_err(git)?;
        let mut budget = ObjectBudget {
            deadline,
            bytes: 0,
            entries: 0,
            trees: 0,
        };
        preflight_tree(&repo, tree_id, &mut budget)?;
        let mut pending = vec![(tree_id, String::new())];
        let mut equal = true;
        while let Some((id, prefix)) = pending.pop() {
            check_deadline(deadline)?;
            let tree = repo.find_tree(id).map_err(git)?;
            // Empty nested Git trees have no equivalent in the regular-file codec.
            if !prefix.is_empty() && tree.is_empty() {
                return Err(unsupported());
            }
            for entry in tree.iter() {
                check_deadline(deadline)?;
                let name = text(entry.name_bytes())?;
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                match entry.filemode() {
                    0o040000 => pending.push((entry.id(), path)),
                    0o100644 | 0o100755 => {
                        let blob = repo.find_blob(entry.id()).map_err(git)?;
                        match expected.remove(path.as_str()) {
                            Some((data, executable))
                                if data == blob.content()
                                    && executable == (entry.filemode() == 0o100755) => {}
                            _ => equal = false,
                        }
                    }
                    // Symlinks/submodules cannot silently become ordinary files.
                    _ => return Err(unsupported()),
                }
            }
        }
        check_deadline(deadline)?;
        self.revalidate()?;
        Ok(equal && expected.is_empty())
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
    /// Bounded immutable baseline for a new local issue task. Only a clean,
    /// committed source is supported; no executable, hook, filter or credential
    /// helper is reached. The returned bytes confer no copy/writer authority.
    pub fn capture_clean_agent_baseline(
        &self,
        repository: &GitRepository,
    ) -> ScmResult<crate::agent_copy::AgentBaseline> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let repo = metadata::repository(repository)?;
        metadata::preflight(&repo, repository, deadline)?;
        let head = repo.head().map_err(git)?.target().ok_or_else(unsupported)?;
        let mut budget = ObjectBudget {
            deadline,
            bytes: 0,
            entries: 0,
            trees: 0,
        };
        budget.header(&repo, head, git2::ObjectType::Commit, MAX_TREE_OBJECT)?;
        let commit = repo.find_commit(head).map_err(git)?;
        preflight_tree(&repo, commit.tree_id(), &mut budget)?;
        let before = self.status(repository)?;
        if before.head.as_deref() != Some(head.to_string().as_str()) || !before.entries.is_empty() {
            return Err(ScmError::Changed);
        }
        check_deadline(deadline)?;
        let snapshot = crate::snapshot::capture_at_head(
            repository.root(),
            &[],
            crate::SnapshotLimits {
                max_file_bytes: MAX_BLOB_OBJECT as u64,
                max_total_bytes: MAX_OBJECT_BYTES as u64,
                max_files: MAX_TREE_ENTRIES,
            },
            Some(&head.to_string()),
        )
        .map_err(|_| unsupported())?;
        if snapshot.source_head() != Some(head.to_string().as_str())
            || self.status(repository)? != before
            || metadata::open(repository.root())?.id != repository.id
            || !snapshot
                .verify_source()
                .map_err(|_| unsupported())?
                .is_clean()
        {
            return Err(ScmError::Changed);
        }
        check_deadline(deadline)?;
        Ok(crate::agent_copy::AgentBaseline::native_clean(
            snapshot,
            before.state_token,
            repository.id().into(),
        ))
    }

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
        let repo = metadata::repository(repository)?;
        metadata::preflight(&repo, repository, deadline)?;
        // Inspect the exact HEAD/base object declarations before status or diff
        // can expand trees or historical blobs that the workdir preflight cannot see.
        let head = repo.head().map_err(git)?.target().ok_or_else(unsupported)?;
        let base_id = git2::Oid::from_str(base).map_err(git)?;
        let mut budget = ObjectBudget {
            deadline,
            bytes: 0,
            entries: 0,
            trees: 0,
        };
        budget.header(&repo, head, git2::ObjectType::Commit, MAX_TREE_OBJECT)?;
        budget.header(&repo, base_id, git2::ObjectType::Commit, MAX_TREE_OBJECT)?;
        let commit = repo.find_commit(head).map_err(git)?;
        let base = repo.find_commit(base_id).map_err(git)?;
        preflight_tree(&repo, commit.tree_id(), &mut budget)?;
        preflight_tree(&repo, base.tree_id(), &mut budget)?;
        if commit.id() == base.id()
            || !bounded_ancestor(&repo, commit.id(), base.id(), &mut budget)?
        {
            return Err(unsupported());
        }
        let before = self.status(repository)?;
        if before.head.as_deref() != Some(head.to_string().as_str()) || !before.entries.is_empty() {
            return Err(ScmError::Changed);
        }
        let tree = commit.tree().map_err(git)?;
        let base_tree = base.tree().map_err(git)?;
        check_deadline(deadline)?;
        #[cfg(test)]
        DIFF_EXPANSIONS.with(|count| count.set(count.get() + 1));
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

struct ObjectBudget {
    deadline: Instant,
    bytes: usize,
    entries: usize,
    trees: usize,
}
impl ObjectBudget {
    fn header(
        &mut self,
        repo: &git2::Repository,
        id: git2::Oid,
        expected: git2::ObjectType,
        ceiling: usize,
    ) -> ScmResult<usize> {
        check_deadline(self.deadline)?;
        let (size, kind) = repo.odb().map_err(git)?.read_header(id).map_err(git)?;
        if kind != expected || size > ceiling {
            return Err(ScmError::OutputLimit);
        }
        self.bytes = self.bytes.checked_add(size).ok_or(ScmError::OutputLimit)?;
        if self.bytes > MAX_OBJECT_BYTES {
            return Err(ScmError::OutputLimit);
        }
        check_deadline(self.deadline)?;
        Ok(size)
    }
}
fn preflight_tree(
    repo: &git2::Repository,
    root: git2::Oid,
    budget: &mut ObjectBudget,
) -> ScmResult<()> {
    let mut pending = vec![(root, 0usize, String::new())];
    while let Some((id, depth, prefix)) = pending.pop() {
        if depth > MAX_TREE_DEPTH {
            return Err(ScmError::OutputLimit);
        }
        budget.trees = budget.trees.checked_add(1).ok_or(ScmError::OutputLimit)?;
        if budget.trees > MAX_TREES {
            return Err(ScmError::OutputLimit);
        }
        budget.header(repo, id, git2::ObjectType::Tree, MAX_TREE_OBJECT)?;
        let tree = repo.find_tree(id).map_err(git)?;
        budget.entries = budget
            .entries
            .checked_add(tree.len())
            .ok_or(ScmError::OutputLimit)?;
        if budget.entries > MAX_TREE_ENTRIES {
            return Err(ScmError::OutputLimit);
        }
        for entry in tree.iter() {
            check_deadline(budget.deadline)?;
            let name = text(entry.name_bytes())?;
            if name.contains('/') {
                return Err(unsupported());
            }
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            valid_path(&path)?;
            match entry.filemode() {
                0o040000 => {
                    if pending.len() >= MAX_TREES {
                        return Err(ScmError::OutputLimit);
                    }
                    pending.push((entry.id(), depth + 1, path));
                }
                0o100644 | 0o100755 | 0o120000 => {
                    budget.header(repo, entry.id(), git2::ObjectType::Blob, MAX_BLOB_OBJECT)?;
                }
                _ => return Err(unsupported()),
            }
        }
    }
    Ok(())
}
fn bounded_ancestor(
    repo: &git2::Repository,
    head: git2::Oid,
    base: git2::Oid,
    budget: &mut ObjectBudget,
) -> ScmResult<bool> {
    let mut pending = std::collections::VecDeque::from([head]);
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop_front() {
        check_deadline(budget.deadline)?;
        if id == base {
            return Ok(true);
        }
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > 4096 {
            return Err(ScmError::OutputLimit);
        }
        budget.header(repo, id, git2::ObjectType::Commit, MAX_TREE_OBJECT)?;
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
    fn clean_issue_baseline_is_process_free_and_refuses_dirty_or_oversized_sources() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(directory.path()).unwrap();
        commit(&repo, directory.path(), "original\n");
        let repository = NativeGitRead.open(directory.path()).unwrap();
        let index = std::fs::read(repo.path().join("index")).unwrap();
        let head = std::fs::read(repo.path().join("HEAD")).unwrap();
        let launches = GitLaunchObservation::begin();
        let baseline = NativeGitRead
            .capture_clean_agent_baseline(&repository)
            .unwrap();
        assert_eq!(
            baseline.snapshot().read_captured_file("file.txt"),
            Some(b"original\n".as_slice())
        );
        baseline.verify_source().unwrap();
        let restored: crate::agent_copy::AgentBaseline =
            serde_json::from_slice(&serde_json::to_vec(&baseline).unwrap()).unwrap();
        restored.verify_source().unwrap();
        assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index);
        assert_eq!(std::fs::read(repo.path().join("HEAD")).unwrap(), head);
        std::fs::write(directory.path().join("file.txt"), "dirty").unwrap();
        assert!(baseline.verify_source().is_err());
        assert!(NativeGitRead
            .capture_clean_agent_baseline(&repository)
            .is_err());
        commit(&repo, directory.path(), vec![b'x'; MAX_BLOB_OBJECT + 1]);
        assert!(matches!(
            NativeGitRead.capture_clean_agent_baseline(&repository),
            Err(ScmError::OutputLimit)
        ));
        assert!(launches.finish().is_some());
    }

    #[test]
    fn replacement_head_is_refused_before_snapshot_object_expansion() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(directory.path()).unwrap();
        let expected = commit(&repo, directory.path(), "preflighted\n");
        commit(&repo, directory.path(), vec![b'x'; MAX_BLOB_OBJECT + 1]);
        // This is the exact entry used after native header/tree preflight. A
        // replacement must be rejected before any snapshot object is loaded.
        assert!(matches!(
            crate::snapshot::capture_at_head(
                directory.path(),
                &[],
                crate::SnapshotLimits {
                    max_file_bytes: MAX_BLOB_OBJECT as u64,
                    max_total_bytes: MAX_OBJECT_BYTES as u64,
                    max_files: MAX_TREE_ENTRIES
                },
                Some(&expected)
            ),
            Err(crate::Error::SourceChanged)
        ));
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
    #[test]
    fn complete_tree_equality_rejects_unrelated_files_bytes_modes_and_stale_head() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(directory.path()).unwrap();
        let base = commit(&repo, directory.path(), b"before\n");
        commit(&repo, directory.path(), b"after\n");
        let repository = NativeGitRead.open(directory.path()).unwrap();
        let capture = NativeGitRead
            .capture_publication(&repository, &base)
            .unwrap();
        let exact = [("file.txt", b"after\n".as_slice(), false)];
        assert!(capture.matches_files(exact.into_iter()).unwrap());
        for files in [
            vec![],
            vec![("other.txt", b"after\n".as_slice(), false)],
            vec![("file.txt", b"wrong\n".as_slice(), false)],
            vec![("file.txt", b"after\n".as_slice(), true)],
            vec![
                ("file.txt", b"after\n".as_slice(), false),
                ("extra", b"".as_slice(), false),
            ],
        ] {
            assert!(!capture.matches_files(files.into_iter()).unwrap());
        }
        commit(&repo, directory.path(), b"later\n");
        assert!(capture.matches_files(exact.into_iter()).is_err());
    }
    #[test]
    fn historical_object_limits_refuse_before_libgit2_diff_expansion() {
        for damage in 0..5 {
            let directory = tempfile::tempdir().unwrap();
            let repo = git2::Repository::init(directory.path()).unwrap();
            let current = commit(&repo, directory.path(), "small current file\n");
            let current = repo
                .find_commit(git2::Oid::from_str(&current).unwrap())
                .unwrap();
            let blob_bytes = if damage == 0 {
                vec![b'x'; MAX_BLOB_OBJECT + 1]
            } else {
                b"small historical file".to_vec()
            };
            let blob = repo.blob(&blob_bytes).unwrap();
            let mut tree = repo.treebuilder(None).unwrap();
            if damage == 1 {
                for n in 0..9000 {
                    tree.insert(format!("historical-{n:05}"), blob, 0o100644)
                        .unwrap();
                }
            } else if damage == 3 {
                let large = repo.blob(&vec![b'x'; MAX_BLOB_OBJECT]).unwrap();
                for n in 0..65 {
                    tree.insert(format!("historical-{n}"), large, 0o100644)
                        .unwrap();
                }
            } else {
                tree.insert("old-file", blob, 0o100644).unwrap();
            }
            let mut tree_id = tree.write().unwrap();
            if damage == 2 {
                for _ in 0..=MAX_TREE_DEPTH {
                    let mut parent = repo.treebuilder(None).unwrap();
                    parent.insert("nested", tree_id, 0o040000).unwrap();
                    tree_id = parent.write().unwrap();
                }
            }
            let who = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
            let message = if damage == 4 {
                "x".repeat(MAX_TREE_OBJECT + 1)
            } else {
                "Historical base".into()
            };
            let base = repo
                .commit(
                    None,
                    &who,
                    &who,
                    &message,
                    &repo.find_tree(tree_id).unwrap(),
                    &[],
                )
                .unwrap();
            let changed = repo
                .commit(
                    None,
                    &who,
                    &who,
                    "Current small tree",
                    &current.tree().unwrap(),
                    &[&repo.find_commit(base).unwrap()],
                )
                .unwrap();
            let branch = repo.head().unwrap().name().unwrap().to_string();
            repo.reference(&branch, changed, true, "bounded fixture")
                .unwrap();
            let repository = NativeGitRead.open(directory.path()).unwrap();
            DIFF_EXPANSIONS.with(|count| count.set(0));
            assert!(
                matches!(
                    NativeGitRead.capture_publication(&repository, &base.to_string()),
                    Err(ScmError::OutputLimit)
                ),
                "damage {damage}"
            );
            DIFF_EXPANSIONS.with(|count| {
                assert_eq!(
                    count.get(),
                    0,
                    "historical object expanded for damage {damage}"
                )
            });
        }
    }
}
