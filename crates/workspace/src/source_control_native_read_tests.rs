use super::*;
use std::{
    collections::BTreeMap,
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repository");
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(&root, &options).unwrap();
        let mut config = repo.config().unwrap();
        config.set_bool("core.autocrlf", false).unwrap();
        config.set_bool("commit.gpgsign", false).unwrap();
        config.set_str("user.name", "Native read fixture").unwrap();
        config
            .set_str("user.email", "read@example.invalid")
            .unwrap();
        Self { temp, root }
    }
    fn repo(&self) -> Repository {
        Repository::open(&self.root).unwrap()
    }
    fn native(&self) -> GitRepository {
        NativeGitRead.open(&self.root).unwrap()
    }
    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.root.join(path), bytes).unwrap();
    }
    fn stage(&self, path: &str) {
        let repo = self.repo();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }
    fn commit(&self) {
        let repo = self.repo();
        let mut index = repo.index().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Native read fixture", "read@example.invalid").unwrap();
        let parent = repo.head().ok().map(|h| h.peel_to_commit().unwrap());
        let parents: Vec<_> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &parents)
            .unwrap();
    }
}
fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    let mut queue = vec![root.to_path_buf()];
    while let Some(path) = queue.pop() {
        for item in fs::read_dir(path).unwrap() {
            let path = item.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                queue.push(path);
            } else {
                assert!(metadata.is_file());
                result.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    result
}
#[test]
fn actual_unborn_and_layered_content_launch_nothing_and_leave_metadata_exact() {
    let f = Fixture::new();
    f.write("literal [x]*.txt", "original\n");
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let repository = f.native();
    let first = NativeGitRead.status(&repository).unwrap();
    assert_eq!(first.branch.as_deref(), Some("main"));
    assert!(first.head.is_none());
    assert_eq!(first.entries[0].index_status, "?");
    let untracked = NativeGitRead
        .diff(
            &repository,
            &first.state_token,
            "literal [x]*.txt",
            ScmLayer::Working,
        )
        .unwrap();
    assert!(untracked.patch.contains("new file mode"));
    assert!(untracked.patch.contains("--- /dev/null"));
    assert!(untracked.before.is_none());
    assert_eq!(untracked.after.as_deref(), Some("original\n"));
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
    f.stage("literal [x]*.txt");
    f.commit();
    f.write("literal [x]*.txt", "staged\n");
    f.stage("literal [x]*.txt");
    f.write("literal [x]*.txt", "working\n");
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let status = NativeGitRead.status(&repository).unwrap();
    assert_eq!(
        (
            status.entries[0].index_status.as_str(),
            status.entries[0].worktree_status.as_str()
        ),
        ("M", "M")
    );
    let staged = NativeGitRead
        .diff(
            &repository,
            &status.state_token,
            "literal [x]*.txt",
            ScmLayer::Staged,
        )
        .unwrap();
    assert_eq!(staged.before.as_deref(), Some("original\n"));
    assert_eq!(staged.after.as_deref(), Some("staged\n"));
    let working = NativeGitRead
        .diff(
            &repository,
            &status.state_token,
            "literal [x]*.txt",
            ScmLayer::Working,
        )
        .unwrap();
    assert_eq!(working.before.as_deref(), Some("staged\n"));
    assert_eq!(working.after.as_deref(), Some("working\n"));
    assert!(working.patch.contains("+working"));
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
}
#[test]
fn exact_linked_worktree_and_locked_catalog_need_no_git_process() {
    let f = Fixture::new();
    f.write("a", "base\n");
    f.stage("a");
    f.commit();
    let path = f.temp.path().join("linked");
    let repo = f.repo();
    let worktree = repo.worktree("linked", &path, None).unwrap();
    worktree.lock(Some("fixture lock")).unwrap();
    let before = files(&f.root);
    let linked_before = files(&path);
    let interval = GitLaunchObservation::begin();
    let original = f.native();
    let linked = NativeGitRead.open(&path).unwrap();
    assert_eq!(original.common_dir(), linked.common_dir());
    assert_ne!(original.id(), linked.id());
    let copies = NativeGitRead.list_working_copies(&linked).unwrap();
    assert_eq!(copies.len(), 2);
    assert!(copies.iter().any(|v| v.id == linked.id()
        && !v.writable
        && v.blocked_reason.as_deref() == Some("Git worktree is locked")));
    assert!(NativeGitRead.status(&linked).unwrap().entries.is_empty());
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
    assert_eq!(files(&path), linked_before);
}
#[test]
fn external_filter_hook_pager_and_credentials_never_run_or_gain_a_cli_fallback() {
    let f = Fixture::new();
    f.write("a", "base\n");
    f.stage("a");
    f.commit();
    f.write("a", "changed\n");
    let marker = f.temp.path().join("external-ran");
    let command = format!("touch '{}'", marker.display());
    let repo = f.repo();
    let mut config = repo.config().unwrap();
    for key in [
        "filter.fixture.clean",
        "filter.fixture.smudge",
        "core.pager",
        "credential.helper",
        "diff.fixture.command",
        "diff.fixture.textconv",
    ] {
        config.set_str(key, &command).unwrap();
    }
    let hooks = f.root.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    fs::write(
        hooks.join("post-index-change"),
        format!("#!/bin/sh\n{command}\n"),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        hooks.join("post-index-change"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let interval = GitLaunchObservation::begin();
    let repository = f.native();
    // Merely installed filter definitions do not disable unrelated native reads.
    let status = NativeGitRead.status(&repository).unwrap();
    NativeGitRead
        .diff(&repository, &status.state_token, "a", ScmLayer::Working)
        .unwrap();
    assert!(interval.finish().is_some());
    assert!(!marker.exists());
    f.write(".gitattributes", "a filter=fixture diff=fixture\n");
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    assert!(matches!(
        NativeGitRead.status(&repository),
        Err(ScmError::Invalid(_))
    ));
    assert!(interval.finish().is_some());
    assert!(!marker.exists());
    assert_eq!(files(&f.root), before);
}
#[test]
fn native_tokens_and_legacy_tokens_both_reach_exact_existing_mutation_guard() {
    let f = Fixture::new();
    f.write("a", "base\n");
    f.stage("a");
    f.commit();
    f.write("a", "changed\n");
    let repo = f.native();
    let native = NativeGitRead.status(&repo).unwrap();
    let engine = GitEngine::discover().unwrap();
    let legacy = engine.status(&repo).unwrap();
    assert_ne!(native.state_token, legacy.state_token);
    assert_eq!(
        engine
            .status_for_token(&repo, &legacy.state_token)
            .unwrap()
            .state_token,
        legacy.state_token
    );
    let out = engine
        .execute(
            &repo,
            &native.state_token,
            &ScmAction::Stage {
                paths: vec!["a".into()],
            },
        )
        .unwrap();
    assert!(out.succeeded && !out.unknown);
    assert_eq!(
        NativeGitRead.status(&repo).unwrap().entries[0].index_status,
        "M"
    );
    let current = NativeGitRead.status(&repo).unwrap();
    f.write("a", "replacement\n");
    let entered = AtomicBool::new(false);
    assert!(matches!(
        engine.execute_with_preflight(
            &repo,
            &current.state_token,
            &ScmAction::Stage {
                paths: vec!["a".into()]
            },
            || {
                entered.store(true, Ordering::SeqCst);
                Ok(())
            }
        ),
        Err(ScmError::Changed)
    ));
    assert!(!entered.load(Ordering::SeqCst));
}
#[test]
fn exact_rename_and_large_preview_preserve_bounded_native_semantics() {
    let f = Fixture::new();
    f.write("old", "base\n");
    f.stage("old");
    f.commit();
    fs::rename(f.root.join("old"), f.root.join("new")).unwrap();
    let repo = f.repo();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new("old")).unwrap();
    index.add_path(Path::new("new")).unwrap();
    index.write().unwrap();
    let interval = GitLaunchObservation::begin();
    let repository = f.native();
    let status = NativeGitRead.status(&repository).unwrap();
    assert_eq!(status.entries.len(), 1);
    assert_eq!(status.entries[0].path, "new");
    assert_eq!(status.entries[0].old_path.as_deref(), Some("old"));
    assert_eq!(status.entries[0].index_status, "R");
    let diff = NativeGitRead
        .diff(&repository, &status.state_token, "new", ScmLayer::Staged)
        .unwrap();
    assert_eq!(diff.before, diff.after);
    assert!(diff.patch.contains("rename from old"));
    assert!(interval.finish().is_some());
    let f = Fixture::new();
    f.write("large", vec![b'x'; MAX_PREVIEW + 1]);
    let repository = f.native();
    let status = NativeGitRead.status(&repository).unwrap();
    let interval = GitLaunchObservation::begin();
    assert!(matches!(
        NativeGitRead.diff(&repository, &status.state_token, "large", ScmLayer::Working),
        Err(ScmError::OutputLimit)
    ));
    assert!(interval.finish().is_some());
}
#[test]
fn deletion_and_binary_keep_original_side_presence_without_writing_index() {
    let f = Fixture::new();
    f.write("text", "base\n");
    f.write("binary", [0, 1]);
    f.stage("text");
    f.stage("binary");
    f.commit();
    fs::remove_file(f.root.join("text")).unwrap();
    f.write("binary", [0, 2]);
    let before = files(&f.root);
    let interval = GitLaunchObservation::begin();
    let repo = f.native();
    let status = NativeGitRead.status(&repo).unwrap();
    let text = NativeGitRead
        .diff(&repo, &status.state_token, "text", ScmLayer::Working)
        .unwrap();
    assert_eq!(text.before.as_deref(), Some("base\n"));
    assert!(text.after.is_none());
    assert!(text.patch.contains("deleted file mode"));
    assert!(text.patch.contains("+++ /dev/null"));
    let binary = NativeGitRead
        .diff(&repo, &status.state_token, "binary", ScmLayer::Working)
        .unwrap();
    assert!(binary.binary);
    assert!(binary.before.is_none() && binary.after.is_none());
    assert!(interval.finish().is_some());
    assert_eq!(files(&f.root), before);
}

#[path = "source_control_native_read_entries_tests.rs"]
mod entries;

#[test]
fn native_copy_catalog_keeps_original_first_from_every_selected_worktree() {
    let f = Fixture::new();
    f.write("a", "base\n");
    f.stage("a");
    f.commit();
    let early = f.temp.path().join("a-linked");
    let late = f.temp.path().join("z-linked");
    let repo = f.repo();
    // Deliberately create in reverse path order. The current selection and
    // discovery order must not replace the original-project-first contract.
    repo.worktree("z-linked", &late, None)
        .unwrap()
        .lock(Some("fixture"))
        .unwrap();
    repo.worktree("a-linked", &early, None).unwrap();
    let expected_paths = [&f.root, &early, &late]
        .into_iter()
        .map(|path| path.canonicalize().unwrap().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let engine = GitEngine::discover().unwrap();
    for selected in [&f.root, &late] {
        let legacy = engine
            .list_working_copies(&engine.open(selected).unwrap())
            .unwrap();
        let before = [files(&f.root), files(&early), files(&late)];
        let interval = GitLaunchObservation::begin();
        let actual = NativeGitRead
            .list_working_copies(&NativeGitRead.open(selected).unwrap())
            .unwrap();
        assert!(interval.finish().is_some());
        assert_eq!(
            actual
                .iter()
                .map(|copy| copy.path.clone())
                .collect::<Vec<_>>(),
            expected_paths
        );
        assert_eq!(actual[0].kind, "original");
        assert_eq!(
            actual, legacy,
            "all original identities, names and lock fields remain exact"
        );
        assert_eq!([files(&f.root), files(&early), files(&late)], before);
    }
}

#[path = "source_control_native_history_tests.rs"]
mod history_tests;

#[path = "source_control_native_commit_tests.rs"]
mod commit_tests;
