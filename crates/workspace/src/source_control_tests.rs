use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Barrier,
    },
};
use tempfile::TempDir;

fn git_path() -> PathBuf {
    let fallback = Path::new("/Users/suryasriramduvvuri/.cache/codex-runtimes/codex-primary-runtime/dependencies/bin/fallback/git");
    if fallback.is_file() {
        fallback.into()
    } else {
        GitEngine::discover().unwrap().executable
    }
}
fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new(git_path())
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().into()
}
struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    engine: GitEngine,
    repo: GitRepository,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repository");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "SCM Test"]);
        git(&root, &["config", "user.email", "scm@example.test"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        git(
            &root,
            &[
                "config",
                "core.hooksPath",
                root.join(".git/hooks").to_str().unwrap(),
            ],
        );
        let engine = GitEngine::with_executable(git_path()).unwrap();
        let repo = engine.open(&root).unwrap();
        Self {
            _temp: temp,
            root,
            engine,
            repo,
        }
    }
    fn status(&self) -> ScmStatus {
        self.engine.status(&self.repo).unwrap()
    }
    fn action(&self, action: ScmAction) -> ScmActionOutcome {
        self.engine
            .execute(&self.repo, &self.status().state_token, &action)
            .unwrap_or_else(|error| panic!("original fixture action {action:?} failed: {error:?}"))
    }
    fn succeed(&self, action: ScmAction) {
        let out = self.action(action);
        assert!(out.succeeded, "{out:?}");
    }
    fn write(&self, path: &str, value: impl AsRef<[u8]>) {
        fs::write(self.root.join(path), value).unwrap();
    }
    fn commit(&self) {
        let paths = self
            .status()
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        self.succeed(ScmAction::Stage { paths });
        self.succeed(ScmAction::Commit {
            message: "fixture commit".into(),
        });
    }
    fn hook(&self, script: &str) {
        let hook = self.repo.git_dir().join("hooks/pre-commit");
        fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
    }
}
fn paths(value: &str) -> Vec<String> {
    vec![value.into()]
}

#[test]
fn unborn_literal_stage_unstage_commit_and_layered_diff() {
    let f = Fixture::new();
    f.write("literal [x]*.txt", "initial\n");
    f.write("literal x-other.txt", "other\n");
    let initial = f.status();
    assert!(initial.head.is_none());
    assert_eq!(initial.entries.len(), 2);
    f.succeed(ScmAction::Stage {
        paths: paths("literal [x]*.txt"),
    });
    assert_eq!(
        f.status()
            .entries
            .iter()
            .filter(|entry| entry.index_status == "A")
            .count(),
        1
    );
    f.succeed(ScmAction::Unstage {
        paths: paths("literal [x]*.txt"),
    });
    assert!(f.root.join("literal [x]*.txt").exists());
    assert!(f
        .status()
        .entries
        .iter()
        .all(|entry| entry.index_status == "?"));
    f.commit();
    f.write("literal [x]*.txt", "staged\n");
    f.succeed(ScmAction::Stage {
        paths: paths("literal [x]*.txt"),
    });
    f.write("literal [x]*.txt", "working\n");
    let state = f.status();
    let staged = f
        .engine
        .diff(
            &f.repo,
            &state.state_token,
            "literal [x]*.txt",
            ScmLayer::Staged,
        )
        .unwrap();
    assert_eq!(staged.before.as_deref(), Some("initial\n"));
    assert_eq!(staged.after.as_deref(), Some("staged\n"));
    let working = f
        .engine
        .diff(
            &f.repo,
            &state.state_token,
            "literal [x]*.txt",
            ScmLayer::Working,
        )
        .unwrap();
    assert_eq!(working.before.as_deref(), Some("staged\n"));
    assert_eq!(working.after.as_deref(), Some("working\n"));
}

#[test]
fn rename_binary_packed_refs_and_objects() {
    let f = Fixture::new();
    f.write("before.txt", "unchanged content\n");
    f.write("binary.bin", [0, 1, 2]);
    f.commit();
    git(&f.root, &["gc", "--prune=now"]);
    git(&f.root, &["pack-refs", "--all"]);
    git(&f.root, &["mv", "before.txt", "after.txt"]);
    let state = f.status();
    let renamed = state
        .entries
        .iter()
        .find(|entry| entry.path == "after.txt")
        .unwrap();
    assert_eq!(renamed.old_path.as_deref(), Some("before.txt"));
    let diff = f
        .engine
        .diff(&f.repo, &state.state_token, "after.txt", ScmLayer::Staged)
        .unwrap();
    assert_eq!(diff.before, diff.after);
    f.succeed(ScmAction::Unstage {
        paths: paths("after.txt"),
    });
    assert!(f
        .status()
        .entries
        .iter()
        .all(|entry| entry.index_status == "." || entry.index_status == "?"));
    f.write("binary.bin", [0, 3, 4]);
    let state = f.status();
    let diff = f
        .engine
        .diff(&f.repo, &state.state_token, "binary.bin", ScmLayer::Working)
        .unwrap();
    assert!(diff.binary);
    assert!(diff.before.is_none());
    assert!(diff.after.is_none());
}

#[test]
fn stale_content_index_head_and_denied_preflight_never_dispatch() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    f.write("file", "one!\n");
    let observed = f.status();
    f.write("file", "two!\n");
    let called = AtomicBool::new(false);
    assert!(matches!(
        f.engine.execute_with_preflight(
            &f.repo,
            &observed.state_token,
            &ScmAction::Stage {
                paths: paths("file")
            },
            || {
                called.store(true, Ordering::SeqCst);
                Ok(())
            }
        ),
        Err(ScmError::Changed)
    ));
    assert!(!called.load(Ordering::SeqCst));
    let observed = f.status();
    git(&f.root, &["add", "file"]);
    assert!(matches!(
        f.engine.execute(
            &f.repo,
            &observed.state_token,
            &ScmAction::Commit {
                message: "stale".into()
            }
        ),
        Err(ScmError::Changed)
    ));
    let observed = f.status();
    assert!(matches!(
        f.engine.execute_with_preflight(
            &f.repo,
            &observed.state_token,
            &ScmAction::Commit {
                message: "denied".into()
            },
            || Err::<(), _>("revoked".into())
        ),
        Err(ScmError::Admission(_))
    ));
    git(&f.root, &["commit", "-m", "external"]);
    assert!(matches!(
        f.engine.execute(
            &f.repo,
            &observed.state_token,
            &ScmAction::Commit {
                message: "stale".into()
            }
        ),
        Err(ScmError::Changed)
    ));
}

#[test]
fn linked_worktrees_share_lock_and_independent_identity() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    let linked = f._temp.path().join("linked");
    git(
        &f.root,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );
    let copy = f.engine.open(&linked).unwrap();
    assert_eq!(f.repo.common_dir(), copy.common_dir());
    assert_ne!(f.repo.id(), copy.id());
    let status = f.engine.status(&copy).unwrap();
    assert_eq!(status.working_copies.len(), 2);
    assert!(status
        .working_copies
        .iter()
        .any(|copy| copy.kind == "worktree"));
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(f.repo.common_dir().join("codeswitchos-scm.guard"))
        .unwrap();
    lock.lock_exclusive().unwrap();
    assert!(matches!(
        f.engine.execute(
            &copy,
            &status.state_token,
            &ScmAction::CreateBranch {
                name: "blocked".into()
            }
        ),
        Err(ScmError::Busy)
    ));
    drop(lock);
    let barrier = Arc::new(Barrier::new(2));
    let first_barrier = barrier.clone();
    let engine = f.engine.clone();
    let repository = f.repo.clone();
    let state = f.status().state_token;
    let worker = std::thread::spawn(move || {
        engine.execute_with_preflight(
            &repository,
            &state,
            &ScmAction::CreateBranch {
                name: "winner".into(),
            },
            || {
                first_barrier.wait();
                // Retain ownership until the competing attempt actually returned.
                // A fixed sleep races with its read-only repository verification.
                first_barrier.wait();
                Ok(())
            },
        )
    });
    barrier.wait();
    let competing = f.engine.execute(
        &copy,
        &status.state_token,
        &ScmAction::CreateBranch {
            name: "loser".into(),
        },
    );
    // Always release and join the owner before asserting, including on failure.
    barrier.wait();
    let winner = worker.join().unwrap().unwrap();
    assert!(matches!(competing, Err(ScmError::Busy)), "{competing:?}");
    assert!(winner.succeeded);
}

#[test]
fn branches_clean_switch_and_original_root_replacement() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    f.succeed(ScmAction::CreateBranch {
        name: "feature".into(),
    });
    f.succeed(ScmAction::SwitchBranch {
        name: "feature".into(),
    });
    assert_eq!(f.status().branch.as_deref(), Some("feature"));
    f.write("file", "dirty\n");
    let state = f.status();
    assert!(matches!(
        f.engine.execute(
            &f.repo,
            &state.state_token,
            &ScmAction::SwitchBranch {
                name: "main".into()
            }
        ),
        Err(ScmError::Invalid(_))
    ));
    let original = f.root.with_extension("old");
    fs::rename(&f.root, &original).unwrap();
    fs::create_dir(&f.root).unwrap();
    assert!(matches!(f.repo.verify(), Err(ScmError::Changed)));
}

#[test]
fn hooks_signing_failures_timeout_and_output_limit_are_visible() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.succeed(ScmAction::Stage {
        paths: paths("file"),
    });
    f.hook("echo policy-blocked >&2\nexit 1");
    let failed = f.action(ScmAction::Commit {
        message: "blocked".into(),
    });
    assert!(!failed.succeeded && !failed.unknown);
    assert!(failed.output.contains("policy-blocked"));
    f.hook("exit 0");
    git(&f.root, &["config", "commit.gpgsign", "true"]);
    git(
        &f.root,
        &["config", "gpg.program", "/nonexistent-codeswitch-test-gpg"],
    );
    let failed = f.action(ScmAction::Commit {
        message: "must sign".into(),
    });
    assert!(!failed.succeeded && !failed.unknown);
    // Unknown outcomes deliberately retain unresolved effects. These are
    // independent failure-classification cases, not an authorization to reuse
    // a repository whose timed-out original has not been settled.
    let mut f = Fixture::new();
    f.write("file", "base\n");
    f.succeed(ScmAction::Stage {
        paths: paths("file"),
    });
    f.hook("sleep 5");
    f.engine.timeout = Duration::from_millis(500);
    let timed = f.action(ScmAction::Commit {
        message: "timed".into(),
    });
    assert!(timed.unknown);
    let mut f = Fixture::new();
    f.write("file", "base\n");
    f.succeed(ScmAction::Stage {
        paths: paths("file"),
    });
    f.engine.timeout = Duration::from_secs(10);
    f.engine.max_output = 4096;
    f.hook("i=0; while [ \"$i\" -lt 2000 ]; do echo overflow-line; i=$((i+1)); done");
    let overflow = f.action(ScmAction::Commit {
        message: "output".into(),
    });
    assert!(overflow.unknown);
}

#[test]
fn local_bare_remote_shallow_fetch_fast_forward_pull_and_ordinary_push() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    let bare = f._temp.path().join("remote.git");
    git(
        f._temp.path(),
        &["init", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    git(
        &f.root,
        &["remote", "add", "origin", bare.to_str().unwrap()],
    );
    f.succeed(ScmAction::Push {
        remote: "origin".into(),
        branch: "main".into(),
        set_upstream: true,
    });
    let clone = f._temp.path().join("shallow");
    let url = format!("file://{}", bare.display());
    git(
        f._temp.path(),
        &["clone", "--depth=1", &url, clone.to_str().unwrap()],
    );
    let shallow = f.engine.open(&clone).unwrap();
    assert_eq!(
        f.engine.status(&shallow).unwrap().upstream.as_deref(),
        Some("origin/main")
    );
    assert!(shallow.git_dir().join("shallow").exists());
    f.write("file", "advanced\n");
    f.commit();
    f.succeed(ScmAction::Push {
        remote: "origin".into(),
        branch: "main".into(),
        set_upstream: false,
    });
    let token = f.engine.status(&shallow).unwrap().state_token;
    assert!(
        f.engine
            .execute(
                &shallow,
                &token,
                &ScmAction::Fetch {
                    remote: "origin".into()
                }
            )
            .unwrap()
            .succeeded
    );
    let status = f.engine.status(&shallow).unwrap();
    assert_eq!(status.behind, 1);
    assert!(
        f.engine
            .execute(&shallow, &status.state_token, &ScmAction::Pull)
            .unwrap()
            .succeeded
    );
    assert_eq!(
        fs::read_to_string(clone.join("file")).unwrap(),
        "advanced\n"
    );
    // A configured mirror must not turn this single-branch push into ref deletion.
    git(&f.root, &["config", "remote.origin.mirror", "true"]);
    f.succeed(ScmAction::CreateBranch {
        name: "private-local".into(),
    });
    f.succeed(ScmAction::Push {
        remote: "origin".into(),
        branch: "main".into(),
        set_upstream: false,
    });
    assert!(!git(&bare, &["for-each-ref", "--format=%(refname)"]).contains("private-local"));
}

#[test]
fn symlink_content_is_target_text_and_external_diff_is_disabled() {
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    std::os::unix::fs::symlink("/etc/passwd", f.root.join("link")).unwrap();
    let status = f.status();
    let diff = f
        .engine
        .diff(&f.repo, &status.state_token, "link", ScmLayer::Working)
        .unwrap();
    assert_eq!(diff.after.as_deref(), Some("/etc/passwd"));
    git(
        &f.root,
        &[
            "config",
            "diff.external",
            "/nonexistent-codeswitch-test-diff",
        ],
    );
    f.write("file", "updated\n");
    let state = f.status();
    assert!(f
        .engine
        .diff(&f.repo, &state.state_token, "file", ScmLayer::Working)
        .unwrap()
        .patch
        .contains("updated"));
    assert!(valid_path("a/./b").is_err());
    assert!(valid_path("../outside").is_err());
}

#[test]
fn explicit_stage_of_human_resolved_conflict_and_commit() {
    let f = Fixture::new();
    f.write("conflict.txt", "base\n");
    f.commit();
    git(&f.root, &["checkout", "-b", "other"]);
    f.write("conflict.txt", "other\n");
    f.commit();
    git(&f.root, &["checkout", "main"]);
    f.write("conflict.txt", "main\n");
    f.commit();
    let output = Command::new(git_path())
        .current_dir(&f.root)
        .args(["merge", "other"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(f.status().entries[0].conflicted);
    f.write("conflict.txt", "human resolution\n");
    f.succeed(ScmAction::Stage {
        paths: paths("conflict.txt"),
    });
    assert!(!f.status().entries[0].conflicted);
    f.succeed(ScmAction::Commit {
        message: "resolve explicit conflict".into(),
    });
    assert!(f.status().entries.is_empty());
    assert_eq!(
        git(&f.root, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
}

#[test]
fn tracked_deletion_working_and_staged_diffs_then_unstage() {
    let f = Fixture::new();
    f.write("deleted.txt", "content before deletion\n");
    f.commit();
    fs::remove_file(f.root.join("deleted.txt")).unwrap();
    let status = f.status();
    assert_eq!(status.entries.len(), 1);
    assert_eq!(status.entries[0].worktree_status, "D");
    let working = f
        .engine
        .diff(
            &f.repo,
            &status.state_token,
            "deleted.txt",
            ScmLayer::Working,
        )
        .unwrap();
    assert_eq!(working.before.as_deref(), Some("content before deletion\n"));
    assert!(working.after.is_none());
    assert!(working.patch.contains("deleted file mode"));
    f.succeed(ScmAction::Stage {
        paths: paths("deleted.txt"),
    });
    let staged = f.status();
    assert_eq!(staged.entries[0].index_status, "D");
    let diff = f
        .engine
        .diff(
            &f.repo,
            &staged.state_token,
            "deleted.txt",
            ScmLayer::Staged,
        )
        .unwrap();
    assert_eq!(diff.before.as_deref(), Some("content before deletion\n"));
    assert!(diff.after.is_none());
    f.succeed(ScmAction::Unstage {
        paths: paths("deleted.txt"),
    });
    let unstaged = f.status();
    assert_eq!(unstaged.entries[0].index_status, ".");
    assert_eq!(unstaged.entries[0].worktree_status, "D");
    assert!(!f.root.join("deleted.txt").exists());
    assert_eq!(
        git(&f.root, &["show", ":deleted.txt"]),
        "content before deletion"
    );
}

#[test]
fn synthetic_ssh_authentication_rejection_is_confirmed_failure_without_network() {
    // The configured helper below is the only transport. Refuse an environment
    // override rather than risk invoking the machine's real SSH command.
    for key in ["GIT_SSH", "GIT_SSH_COMMAND"] {
        assert!(
            std::env::var_os(key).is_none(),
            "This hermetic fixture requires {key} to be unset"
        );
    }
    let f = Fixture::new();
    f.write("file", "base\n");
    f.commit();
    let helper = f._temp.path().join("reject-ssh");
    let marker = f._temp.path().join("auth-helper-called");
    fs::write(&helper, format!(
        "#!/bin/sh\n: > '{}'\nprintf '%s\\n' 'git@codeswitch-auth.invalid: Permission denied (publickey).' >&2\nexit 255\n",
        marker.display()
    )).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    git(
        &f.root,
        &[
            "config",
            "core.sshCommand",
            &format!("'{}'", helper.display()),
        ],
    );
    git(
        &f.root,
        &[
            "remote",
            "add",
            "auth-rejected",
            "ssh://git@codeswitch-auth.invalid/repository",
        ],
    );
    let before = f.status();
    let fetch = f.action(ScmAction::Fetch {
        remote: "auth-rejected".into(),
    });
    assert!(marker.exists());
    assert!(!fetch.succeeded && !fetch.unknown, "{fetch:?}");
    assert!(fetch.output.contains("Permission denied (publickey)"));
    let push = f.action(ScmAction::Push {
        remote: "auth-rejected".into(),
        branch: "main".into(),
        set_upstream: false,
    });
    assert!(!push.succeeded && !push.unknown, "{push:?}");
    assert!(push.output.contains("Permission denied (publickey)"));
    assert_eq!(f.status().head, before.head);
    assert!(f.status().entries.is_empty());
}

#[test]
fn metadata_history_and_worktrees_never_request_status_or_hash_dirty_files() {
    let f = Fixture::new();
    let wrapper = f._temp.path().join("metadata-git");
    let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    fs::write(&wrapper, format!(
        "#!/bin/sh\nfor arg do\n  if [ \"$arg\" = status ]; then echo 'full status forbidden for metadata' >&2; exit 97; fi\ndone\nexec {} \"$@\"\n",
        quote(&git_path())
    )).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let reader = GitEngine::with_executable(wrapper).unwrap();
    assert!(reader
        .history_page(&f.repo, None, 100)
        .unwrap()
        .commits
        .is_empty());
    assert_eq!(reader.list_working_copies(&f.repo).unwrap().len(), 1);
    f.write("tracked.txt", "baseline\n");
    f.commit();
    let linked = f._temp.path().join("linked");
    git(
        &f.root,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );
    git(&f.root, &["gc", "--prune=now"]);
    // Sparse fixtures exceed full-status inspection limits without allocating
    // or hashing their content. Both copies must remain inspectable.
    for root in [&f.root, &linked] {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join("large-untracked.bin"))
            .unwrap()
            .set_len(MAX_FILE as u64 + 1)
            .unwrap();
        fs::write(root.join("tracked.txt"), "dirty content\n").unwrap();
        let repo = reader.open(root).unwrap();
        assert_eq!(
            reader.history_page(&repo, None, 100).unwrap().commits.len(),
            1
        );
        assert_eq!(reader.list_working_copies(&repo).unwrap().len(), 2);
    }
    assert!(matches!(
        f.engine.status(&f.repo),
        Err(ScmError::OutputLimit)
    ));
    assert!(
        matches!(reader.status(&f.repo), Err(ScmError::GitFailed(message)) if message.contains("full status forbidden"))
    );
}

#[test]
fn metadata_history_keeps_detached_shallow_and_unborn_ref_history() {
    let f = Fixture::new();
    f.write("file.txt", "first\n");
    f.commit();
    f.write("file.txt", "second\n");
    f.commit();
    let clone = f._temp.path().join("shallow");
    git(
        f._temp.path(),
        &[
            "clone",
            "--depth=1",
            &format!("file://{}", f.root.display()),
            clone.to_str().unwrap(),
        ],
    );
    git(&clone, &["checkout", "--detach"]);
    let repo = f.engine.open(&clone).unwrap();
    assert_eq!(
        f.engine
            .history_page(&repo, None, 100)
            .unwrap()
            .commits
            .len(),
        1
    );
    // An unborn checkout can still inspect commits retained by other refs.
    git(&f.root, &["checkout", "--orphan", "new-branch"]);
    assert_eq!(
        f.engine
            .history_page(&f.repo, None, 100)
            .unwrap()
            .commits
            .len(),
        2
    );
}

#[test]
fn structured_history_pages_parent_diffs_and_stale_refs_are_verified() {
    let f = Fixture::new();
    assert!(f
        .engine
        .history_page(&f.repo, None, 2)
        .unwrap()
        .commits
        .is_empty());
    f.write("old.txt", "before\n");
    f.commit();
    let first = f.status().head.unwrap();
    git(&f.root, &["mv", "old.txt", "renamed.txt"]);
    f.commit();
    f.write("binary.bin", [0, 255]);
    f.commit();
    git(&f.root, &["gc", "--prune=now"]);
    let page = f.engine.history_page(&f.repo, None, 2).unwrap();
    assert_eq!(page.commits.len(), 2);
    let older = f
        .engine
        .history_page(&f.repo, page.next_cursor.as_ref(), 2)
        .unwrap();
    assert_eq!(older.commits[0].id, first);
    let rename = &page.commits[1];
    let files = f.engine.commit_files(&f.repo, &rename.id, None).unwrap();
    assert_eq!(files.files[0].old_path.as_deref(), Some("old.txt"));
    assert_eq!(files.files[0].path, "renamed.txt");
    let diff = f
        .engine
        .commit_diff(&f.repo, &rename.id, None, "renamed.txt")
        .unwrap();
    assert_eq!(diff.before.as_deref(), Some("before\n"));
    assert_eq!(diff.after, diff.before);
    let binary = f
        .engine
        .commit_diff(&f.repo, &page.commits[0].id, None, "binary.bin")
        .unwrap();
    assert!(binary.binary);
    assert!(f
        .engine
        .commit_files(&f.repo, &rename.id, Some(&page.commits[0].id))
        .is_err());
    f.succeed(ScmAction::CreateBranch {
        name: "later-ref".into(),
    });
    assert!(f
        .engine
        .history_page(&f.repo, page.next_cursor.as_ref(), 2)
        .is_err());
}

#[test]
fn managed_worktree_removal_preserves_dirty_ignored_and_external_directories() {
    let f = Fixture::new();
    f.write("file.txt", "baseline\n");
    f.commit();
    let path = f._temp.path().join("managed");
    f.succeed(ScmAction::CreateWorktree {
        name: "feature/managed".into(),
        base: f.status().head.unwrap(),
        path: path.to_string_lossy().into_owned(),
    });
    assert_eq!(
        f.engine.managed_worktrees(&f.repo).unwrap()[0].phase,
        "ready"
    );
    fs::write(path.join("file.txt"), "dirty\n").unwrap();
    assert!(f
        .engine
        .execute(
            &f.repo,
            &f.status().state_token,
            &ScmAction::RemoveWorktree {
                path: path.to_string_lossy().into_owned()
            }
        )
        .is_err());
    fs::write(path.join("file.txt"), "baseline\n").unwrap();
    fs::write(path.join("local.cache"), "keep\n").unwrap();
    git(
        &path,
        &[
            "config",
            "core.excludesFile",
            f._temp.path().join("ignore").to_str().unwrap(),
        ],
    );
    fs::write(f._temp.path().join("ignore"), "local.cache\n").unwrap();
    assert!(f
        .engine
        .execute(
            &f.repo,
            &f.status().state_token,
            &ScmAction::RemoveWorktree {
                path: path.to_string_lossy().into_owned()
            }
        )
        .is_err());
    fs::remove_file(path.join("local.cache")).unwrap();
    f.succeed(ScmAction::RemoveWorktree {
        path: path.to_string_lossy().into_owned(),
    });
    assert!(!path.exists());
    assert!(f
        .status()
        .branches
        .iter()
        .any(|branch| branch.name == "feature/managed"));
    let external = f._temp.path().join("external");
    git(
        &f.root,
        &[
            "worktree",
            "add",
            "--detach",
            external.to_str().unwrap(),
            "HEAD",
        ],
    );
    assert!(f
        .engine
        .execute(
            &f.repo,
            &f.status().state_token,
            &ScmAction::RemoveWorktree {
                path: external.to_string_lossy().into_owned()
            }
        )
        .is_err());
    assert!(external.exists());
}

#[test]
fn interrupted_worktree_intent_is_inspectable_and_never_replayed() {
    let f = Fixture::new();
    f.write("file.txt", "baseline\n");
    f.commit();
    let destination = f._temp.path().join("not-launched");
    let request = ScmAction::CreateWorktree {
        name: "interrupted".into(),
        base: f.status().head.unwrap(),
        path: destination.to_string_lossy().into_owned(),
    };
    assert!(f
        .engine
        .execute_with_preflight(&f.repo, &f.status().state_token, &request, || Err::<(), _>(
            "Native owner ended".into()
        ))
        .is_err());
    assert!(!destination.exists());
    let records = f.engine.managed_worktrees(&f.repo).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].phase, "missing");
    assert!(f
        .engine
        .execute(&f.repo, &f.status().state_token, &request)
        .is_err());
}

#[path = "source_control_reconciliation_tests.rs"]
mod reconciliation_tests;
