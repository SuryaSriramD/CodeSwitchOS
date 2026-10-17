use super::*;
#[cfg(test)]
use crate::projects::ProjectSelectionFixture as _;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;
use std::os::unix::fs::{symlink, PermissionsExt};

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) backend: Backend,
    pub(super) scope: Scope,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(dir.path().join("state.db"), &[71; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "In-app IDE fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let scope = Scope {
            expected_project_id: state.project.unwrap().id.parse().unwrap(),
            expected_project_revision: state.revision,
            working_copy: None,
        };
        let lock = File::create(dir.path().join("application.lock")).unwrap();
        Self {
            _dir: dir,
            root,
            backend: Backend {
                service,
                session,
                _lock: lock.into(),
            },
            scope,
        }
    }
    pub(super) fn backend(&self) -> Backend {
        Backend {
            service: Arc::clone(&self.backend.service),
            session: Arc::clone(&self.backend.session),
            _lock: self.backend._lock.try_clone().unwrap(),
        }
    }
}

#[test]
fn file_save_detects_external_changes_preserves_permissions_and_does_not_follow_symlinks() {
    let f = Fixture::new();
    let path = f.root.join("file.ts");
    std::fs::write(&path, "const old = 1;\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let original = read_file(&f.root, f.scope.expected_project_id, "file.ts".into()).unwrap();
    std::fs::write(&path, "external change\n").unwrap();
    let request = SaveRequest {
        scope: f.scope.clone(),
        path: "file.ts".into(),
        content: "new draft\n".into(),
        expected_version: original.version,
    };
    assert!(save_file(&f.root, request)
        .unwrap_err()
        .contains("changed on disk"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external change\n");
    let current = read_file(&f.root, f.scope.expected_project_id, "file.ts".into()).unwrap();
    let result = save_file(
        &f.root,
        SaveRequest {
            scope: f.scope.clone(),
            path: "file.ts".into(),
            content: "new draft\n".into(),
            expected_version: current.version,
        },
    )
    .unwrap();
    assert_eq!(result.content, "new draft\n");
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o755);
    let outside = f._dir.path().join("outside");
    std::fs::write(&outside, "private").unwrap();
    symlink(&outside, f.root.join("link")).unwrap();
    assert!(read_file(&f.root, f.scope.expected_project_id, "link".into()).is_err());
    for bad in ["../outside", "/etc/passwd", ".git/config"] {
        assert!(read_file(&f.root, f.scope.expected_project_id, bad.into()).is_err());
    }
}

#[test]
fn pinned_parent_descriptor_remains_safe_when_replaced_with_outside_symlink() {
    let f = Fixture::new();
    let nested = f.root.join("src");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join("a"), "inside").unwrap();
    let outside = f._dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("a"), "outside").unwrap();
    let (dir, name) = parent(&f.root, "src/a").unwrap();
    std::fs::rename(&nested, f.root.join("moved")).unwrap();
    symlink(&outside, &nested).unwrap();
    assert_eq!(read_text(&dir, &name).unwrap(), "inside");
    assert!(read_file(&f.root, f.scope.expected_project_id, "src/a".into()).is_err());
    assert!(save_file(
        &f.root,
        SaveRequest {
            scope: f.scope.clone(),
            path: "src/a".into(),
            content: "bad".into(),
            expected_version: version("outside")
        }
    )
    .is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("a")).unwrap(),
        "outside"
    );
}

#[test]
fn special_binary_and_large_files_are_rejected_without_blocking() {
    let f = Fixture::new();
    std::fs::write(f.root.join("binary"), [0, 1, 2]).unwrap();
    std::fs::write(f.root.join("large"), vec![b'x'; FILE_LIMIT + 1]).unwrap();
    let fifo = CString::new(f.root.join("fifo").as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let start = Instant::now();
    for name in ["binary", "large", "fifo"] {
        assert!(read_file(&f.root, f.scope.expected_project_id, name.into()).is_err());
    }
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn search_skips_symlink_and_generated_trees_and_reports_bounded_results() {
    assert_eq!(search_column("😀 Needle", "needle", false), Some(4));
    assert_eq!(search_column("İX", "x", false), Some(2));
    assert_eq!(search_column("😀 Needle", "Needle", true), Some(4));
    let f = Fixture::new();
    std::fs::create_dir(f.root.join("src")).unwrap();
    std::fs::write(f.root.join("src/a.ts"), "line\nNeedle here\n").unwrap();
    std::fs::create_dir(f.root.join("node_modules")).unwrap();
    std::fs::write(f.root.join("node_modules/a"), "needle").unwrap();
    let outside = f._dir.path().join("outside");
    std::fs::write(&outside, "needle").unwrap();
    symlink(&outside, f.root.join("escaped")).unwrap();
    let request = SearchRequest {
        scope: f.scope.clone(),
        query: "needle".into(),
        case_sensitive: false,
    };
    let found = search(&f.root, &request).unwrap();
    assert_eq!(found.matches.len(), 1);
    assert_eq!(found.matches[0].path, "src/a.ts");
    assert_eq!(found.matches[0].line, 2);
    assert_eq!(found.matches[0].column, 1);
    std::fs::write(f.root.join("many"), "needle\n".repeat(SEARCH_MATCHES + 1)).unwrap();
    let found = search(&f.root, &request).unwrap();
    assert_eq!(found.matches.len(), SEARCH_MATCHES);
    assert!(found.truncated);
}

#[test]
fn editor_write_gate_rejects_active_writers_and_stale_project_scope() {
    let f = Fixture::new();
    let writer = f
        .backend
        .service
        .reserve_direct_chat_writer(
            &f.backend.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    let write = || {
        f.backend.service.with_project_file_write(
            &f.backend.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            |root| {
                assert_eq!(root, f.root);
                Ok(42)
            },
        )
    };
    assert!(write().is_err());
    f.backend.finish(&writer, true).unwrap();
    assert_eq!(write().unwrap(), 42);
    let mut stale = f.scope.clone();
    stale.expected_project_revision += 1;
    assert!(f.backend.root(&stale).is_err());
    let mut wrong = f.scope.clone();
    wrong.expected_project_id = Uuid::new_v4();
    assert!(f.backend.root(&wrong).is_err());
    // Synchronous saves do not consume persistent reservation slots.
    for _ in 0..10 {
        assert_eq!(write().unwrap(), 42);
    }
}

#[test]
fn editor_gate_excludes_new_agent_admission_until_atomic_save_finishes() {
    let f = Fixture::new();
    let (entered, enter) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let backend = f.backend();
    let scope = f.scope.clone();
    let saver = std::thread::spawn(move || {
        backend.service.with_project_file_write(
            &backend.session,
            scope.expected_project_id,
            scope.expected_project_revision,
            |_| {
                entered.send(()).unwrap();
                released.recv().unwrap();
                Ok(())
            },
        )
    });
    enter.recv_timeout(Duration::from_secs(3)).unwrap();
    let backend = f.backend();
    let scope = f.scope.clone();
    let (reserved, result) = std::sync::mpsc::channel();
    let contender = std::thread::spawn(move || {
        let writer = backend.reserve(&scope).unwrap();
        reserved.send(()).unwrap();
        backend.finish(&writer, true).unwrap();
    });
    assert!(result.recv_timeout(Duration::from_millis(100)).is_err());
    release.send(()).unwrap();
    saver.join().unwrap().unwrap();
    result.recv_timeout(Duration::from_secs(3)).unwrap();
    contender.join().unwrap();
}

#[test]
fn pty_retains_output_reuses_session_scopes_input_and_releases_writer_on_stop() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let mut cmd = CommandBuilder::new("/bin/sh");
    cmd.args([
        "-c",
        "printf 'fixture-ready\\n'; read value; printf 'received:%s\\n' \"$value\"; sleep 30",
    ]);
    let original_request = Uuid::new_v4();
    let first = broker
        .start_command(
            f.backend(),
            TerminalStart {
                request_id: original_request,
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            },
            cmd,
        )
        .unwrap();
    let request = TerminalRequest {
        project_id: f.scope.expected_project_id,
        session_id: first.session_id,
        after_sequence: 0,
    };
    let terminal = broker.session(&request).unwrap();
    let second = broker
        .start(
            f.backend(),
            TerminalStart {
                request_id: original_request,
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            },
        )
        .unwrap();
    assert_eq!(first.session_id, second.session_id);
    assert!(f
        .backend
        .service
        .reserve_direct_chat_writer(
            &f.backend.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4()
        )
        .is_err());
    assert!(broker
        .session(&TerminalRequest {
            project_id: Uuid::new_v4(),
            session_id: first.session_id,
            after_sequence: 0
        })
        .is_err());
    terminal
        .pty
        .lock()
        .unwrap()
        .resize(size(32, 90).unwrap())
        .unwrap();
    terminal
        .input
        .lock()
        .unwrap()
        .write_all(b"hello\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let view = terminal.view(0).unwrap();
        if view.output.contains("received:hello") {
            let incremental = terminal.view(view.next_sequence).unwrap();
            assert_eq!(incremental.output, "");
            break;
        }
        assert!(Instant::now() < deadline, "{}", view.output);
        std::thread::sleep(Duration::from_millis(20));
    }
    terminal.stop.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(7);
    while terminal.active() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    // Metadata completion is independent of process control. Recover the exact
    // original request if its final evidence arrived after the native waiter.
    let stopped = loop {
        let recovered = broker
            .start(
                f.backend(),
                TerminalStart {
                    request_id: original_request,
                    scope: f.scope.clone(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        if recovered
            .evidence
            .as_ref()
            .is_some_and(|evidence| evidence.persistence == "retained")
        {
            break recovered;
        }
        assert!(
            Instant::now() < deadline,
            "Original final process metadata was not retained"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(stopped.phase, "exited");
    assert!(stopped.observation.ended_at_ms.is_some());
    assert!(stopped.observation.duration_ms.is_some());
    assert!(stopped.observation.signal.is_some());
    assert!(stopped.observation.exit_code.is_none());
    let writer = f.backend.reserve(&f.scope).unwrap();
    f.backend.finish(&writer, true).unwrap();
    broker.shutdown();
}

#[test]
fn output_tail_is_bounded_and_tells_old_cursors_to_reset() {
    let mut output = TerminalOutput {
        chunks: VecDeque::new(),
        bytes: 0,
        sequence: 0,
        phase: "running".into(),
        message: None,
        observation: TerminalObservation::started().unwrap(),
        evidence: None,
    };
    for _ in 0..300 {
        output.append("x".repeat(8192));
    }
    assert!(output.bytes <= OUTPUT_LIMIT);
    assert!(output.chunks.front().unwrap().0 > 1);
    assert_eq!(output.sequence, 300);
}

#[test]
fn git_history_handles_packed_repositories_and_linked_worktrees() {
    let f = Fixture::new();
    let repo = git2::Repository::init(&f.root).unwrap();
    repo.config()
        .unwrap()
        .set_str("core.hooksPath", "/dev/null")
        .unwrap();
    std::fs::write(f.root.join("a.txt"), "fixture\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("a.txt")).unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = git2::Signature::now("IDE fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "Initial fixture", &tree, &[])
        .unwrap();
    for args in [
        vec!["gc"],
        vec!["worktree", "add", "-b", "linked", "../linked"],
    ] {
        let result = std::process::Command::new("/usr/bin/git")
            .args(args)
            .current_dir(&f.root)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let original = history(&f.root, None).unwrap();
    let linked = history(&f.root.parent().unwrap().join("linked"), None).unwrap();
    assert_ne!(original.0, linked.0);
    for page in [&original.1, &linked.1] {
        assert_eq!(page.commits.len(), 1);
        assert_eq!(page.commits[0].subject, "Initial fixture");
        assert_eq!(page.commits[0].author, "IDE fixture");
        assert!(page.commits[0].parents.is_empty());
        assert!(!page.commits[0].refs.is_empty());
        assert!(page.next_cursor.is_none());
        assert!(!page.refs_token.is_empty());
    }
    let linked_root = f.root.parent().unwrap().join("linked");
    for root in [&f.root, &linked_root] {
        File::create(root.join("large-untracked.bin"))
            .unwrap()
            .set_len(65 * 1024 * 1024)
            .unwrap();
    }
    // Native discovery, binding resolution and the history read must all avoid
    // full status, whose dirty-content limit these sparse fixtures exceed.
    let copies = bound_worktrees(&f.backend, &f.scope).unwrap();
    assert_eq!(copies.working_copies.len(), 2);
    for copy in copies.working_copies {
        let copy_id = copy.working_copy_id.unwrap();
        let resolved = f
            .backend
            .service
            .resolve_working_copy(&f.backend.session, f.scope.expected_project_id, &copy_id)
            .unwrap();
        let scope = Scope {
            working_copy: Some(resolved.binding),
            ..f.scope.clone()
        };
        let page = bound_history(
            &f.backend,
            &GitHistoryRequest {
                scope: scope.clone(),
                cursor: None,
            },
        )
        .unwrap();
        assert_eq!(page.page.commits.len(), 1);
        assert_eq!(page.working_copy.working_copy_id, copy_id);
        assert_eq!(
            bound_worktrees(&f.backend, &scope)
                .unwrap()
                .working_copies
                .len(),
            2
        );
    }
}

#[test]
fn git_history_pages_are_bound_to_repository_state_and_working_copy_generation() {
    let f = Fixture::new();
    let repo = git2::Repository::init(&f.root).unwrap();
    let sig = git2::Signature::now("History fixture", "fixture@example.invalid").unwrap();
    let tree = repo
        .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
        .unwrap();
    let empty = bound_history(
        &f.backend,
        &GitHistoryRequest {
            scope: f.scope.clone(),
            cursor: None,
        },
    )
    .unwrap();
    assert!(empty.page.commits.is_empty());
    assert!(empty.page.next_cursor.is_none());
    for number in 0..102 {
        let parents = repo
            .head()
            .ok()
            .map(|head| head.peel_to_commit().unwrap())
            .into_iter()
            .collect::<Vec<_>>();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            &format!("Commit {number}"),
            &tree,
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap();
    }
    let first = bound_history(
        &f.backend,
        &GitHistoryRequest {
            scope: f.scope.clone(),
            cursor: None,
        },
    )
    .unwrap();
    assert_eq!(first.project_id, f.scope.expected_project_id);
    assert_eq!(first.working_copy.working_copy_id, "original");
    assert!(!first.working_copy.root_generation.is_empty());
    assert_eq!(first.page.commits.len(), 100);
    assert_eq!(first.page.commits[0].subject, "Commit 101");
    assert_eq!(
        first.page.commits[0].parents,
        vec![first.page.commits[1].id.clone()]
    );
    let request = GitHistoryRequest {
        scope: Scope {
            working_copy: Some(first.working_copy.clone()),
            ..f.scope.clone()
        },
        cursor: first.page.next_cursor.clone(),
    };
    assert_eq!(request.cursor.as_ref().unwrap().offset, 100);
    let second = bound_history(&f.backend, &request).unwrap();
    assert_eq!(second.repository_id, first.repository_id);
    assert_eq!(second.page.refs_token, first.page.refs_token);
    assert_eq!(
        second
            .page
            .commits
            .iter()
            .map(|commit| commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["Commit 1", "Commit 0"]
    );
    assert!(second.page.next_cursor.is_none());
    let serialized = serde_json::to_value(&first).unwrap();
    assert!(serialized.get("graph").is_none());
    assert_eq!(serialized["commits"].as_array().unwrap().len(), 100);
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "New commit", &tree, &[&parent])
        .unwrap();
    assert!(bound_history(&f.backend, &request)
        .unwrap_err()
        .contains("changed"));
    let mut wrong_scope = f.scope.clone();
    wrong_scope.working_copy = Some(first.working_copy);
    wrong_scope.working_copy.as_mut().unwrap().root_generation = "replaced-root".into();
    assert!(bound_history(
        &f.backend,
        &GitHistoryRequest {
            scope: wrong_scope,
            cursor: None
        }
    )
    .unwrap_err()
    .contains("Working copy changed"));
}

#[test]
fn files_and_terminals_follow_linked_and_managed_copy_bindings() {
    let f = Fixture::new();
    let repo = git2::Repository::init(&f.root).unwrap();
    std::fs::write(f.root.join("same.txt"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("same.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "baseline", &tree, &[])
        .unwrap();
    let linked = f._dir.path().join("linked");
    assert!(std::process::Command::new("/usr/bin/git")
        .args(["worktree", "add", "-b", "linked"])
        .arg(&linked)
        .current_dir(&f.root)
        .output()
        .unwrap()
        .status
        .success());
    let engine = codeswitch_workspace::source_control::GitEngine::discover().unwrap();
    let linked_id = engine.open(&linked).unwrap().id().to_string();
    let linked = f
        .backend
        .service
        .resolve_working_copy(&f.backend.session, f.scope.expected_project_id, &linked_id)
        .unwrap();
    let managed = f
        .backend
        .service
        .create_agent_working_copies(
            &f.backend.session,
            f.scope.expected_project_id,
            &f._dir.path().join("peers"),
            1,
        )
        .unwrap()
        .remove(0);
    for copy in [&linked, &managed] {
        let scope = Scope {
            working_copy: Some(copy.binding.clone()),
            ..f.scope.clone()
        };
        assert_eq!(f.backend.root(&scope).unwrap(), copy.root);
        let before = read_file(&copy.root, f.scope.expected_project_id, "same.txt".into()).unwrap();
        let request = SaveRequest {
            scope: scope.clone(),
            path: "same.txt".into(),
            content: format!("{} changed\n", copy.binding.working_copy_id),
            expected_version: before.version,
        };
        f.backend
            .write(&scope, |root| {
                save_file(root, request).map_err(codeswitch_orchestrator::Error::InvalidState)
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(f.root.join("same.txt")).unwrap(),
            "original\n"
        );
        let writer = f
            .backend
            .service
            .reserve_working_copy_writer(&f.backend.session, &copy.binding, Uuid::new_v4())
            .unwrap();
        assert!(f.backend.write(&scope, |_| Ok(())).is_err());
        assert!(f.backend.reserve(&scope).is_err());
        assert!(read_file(
            &f.backend.root(&scope).unwrap(),
            scope.expected_project_id,
            "same.txt".into()
        )
        .is_ok());
        f.backend.finish(&writer, true).unwrap();
        let mut changed = scope.clone();
        changed.working_copy.as_mut().unwrap().root_generation = "replaced".into();
        assert!(f.backend.root(&changed).is_err());
    }
    let broker = IdeWorkspaceBroker::default();
    let original = broker
        .start_command(
            f.backend(),
            TerminalStart {
                request_id: Uuid::new_v4(),
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            },
            CommandBuilder::new("/bin/cat"),
        )
        .unwrap();
    let peer = broker
        .start_command(
            f.backend(),
            TerminalStart {
                request_id: Uuid::new_v4(),
                scope: Scope {
                    working_copy: Some(managed.binding.clone()),
                    ..f.scope.clone()
                },
                rows: 24,
                cols: 80,
            },
            CommandBuilder::new("/bin/cat"),
        )
        .unwrap();
    assert_ne!(original.session_id, peer.session_id);
    assert_eq!(peer.binding, managed.binding);
    assert_eq!(PathBuf::from(peer.root_path), managed.root);
    broker.shutdown();
}

#[test]
fn terminal_signal_status_does_not_invent_an_exit_code_or_command_success() {
    let mut observed = TerminalObservation::started().unwrap();
    assert!(observed.ended_at_ms.is_none());
    assert!(observed.duration_ms.is_none());
    assert!(observed.exit_code.is_none());
    observed.exited(&portable_pty::ExitStatus::with_signal("SIGTERM"));
    let wire = serde_json::to_value(&observed).unwrap();
    assert_eq!(wire["signal"], "SIGTERM");
    assert!(wire["exitCode"].is_null());
    assert_eq!(wire["commandCoverage"], "unstructured");
    assert_eq!(wire["outputCoverage"], "partial");
    observed.exited(&portable_pty::ExitStatus::with_exit_code(7));
    assert_eq!(observed.exit_code, Some(7));
    assert!(observed.signal.is_none());
}

#[test]
fn pty_observes_nonzero_shell_exit_and_monotonic_duration_without_parsing_output() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let mut command = CommandBuilder::new("/bin/sh");
    command.args(["-c", "printf 'all tests passed\\n'; sleep 0.1; exit 7"]);
    let original_request = Uuid::new_v4();
    let first = broker
        .start_command(
            f.backend(),
            TerminalStart {
                request_id: original_request,
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            },
            command,
        )
        .unwrap();
    let request = TerminalRequest {
        project_id: f.scope.expected_project_id,
        session_id: first.session_id,
        after_sequence: 0,
    };
    let terminal = broker.session(&request).unwrap();
    let deadline = Instant::now() + Duration::from_secs(7);
    while terminal.active() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    let view = loop {
        let recovered = broker
            .start(
                f.backend(),
                TerminalStart {
                    request_id: original_request,
                    scope: f.scope.clone(),
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        if recovered
            .evidence
            .as_ref()
            .is_some_and(|evidence| evidence.persistence == "retained")
        {
            break recovered;
        }
        assert!(
            Instant::now() < deadline,
            "Original final process metadata was not retained"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(view.phase, "exited");
    assert_eq!(view.observation.exit_code, Some(7));
    assert!(view.observation.signal.is_none());
    assert!(view.observation.ended_at_ms.unwrap() >= view.observation.started_at_ms);
    assert!(view.observation.duration_ms.unwrap() >= 100);
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["observation"]["exitCode"], 7);
    assert_eq!(wire["observation"]["commandCoverage"], "unstructured");
    assert_eq!(wire["observation"]["outputCoverage"], "partial");
    let evidence = view.evidence.as_ref().unwrap();
    assert_eq!(evidence.persistence, "retained");
    assert_eq!(evidence.process_run_id, view.session_id);
    let history = f
        .backend
        .service
        .native_process_history(&f.backend.session, view.project_id, evidence.process_run_id)
        .unwrap();
    assert_eq!(history.intent.descriptor.program, "/bin/sh");
    assert_eq!(
        history.intent.descriptor.canonical_cwd,
        f.root.to_str().unwrap()
    );
    assert!(matches!(
        history.observations.last().unwrap().data,
        NativeProcessData::LeaderExited {
            exit_code: Some(7),
            ..
        }
    ));
    assert!(!history.execution_available);
    assert!(history
        .observations
        .iter()
        .all(|o| o.output_coverage == "omitted" && o.descendant_settlement == "unverified"));
    broker.shutdown();
}

#[test]
fn known_leader_exit_survives_unknown_descendant_settlement() {
    for (code, status, expected_exit) in [
        (libc::CLD_EXITED, 7, Some(7)),
        (libc::CLD_KILLED, libc::SIGTERM, None),
    ] {
        let mut observation = TerminalObservation::started().unwrap();
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        info.si_code = code;
        info.si_status = status;
        observation.observed_leader_exit(&info, Instant::now());
        let mut output = TerminalOutput {
            chunks: VecDeque::new(),
            bytes: 0,
            sequence: 0,
            phase: "running".into(),
            message: None,
            observation: TerminalObservation::started().unwrap(),
            evidence: None,
        };
        // Mirrors a later session scan/cleanup failure. No reap or reservation release is claimed.
        output.finish(observation, true);
        assert_eq!(output.phase, "unknown");
        assert_eq!(output.observation.exit_code, expected_exit);
        assert_eq!(
            output.observation.signal.is_some(),
            code == libc::CLD_KILLED
        );
        assert!(output.observation.ended_at_ms.is_some());
        assert!(output.observation.duration_ms.is_some());
        assert!(output.message.unwrap().contains("writes remain fenced"));
    }
}

#[test]
fn pty_request_retry_after_broker_reopen_never_reexecutes_and_changed_live_input_rejects() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let request_id = Uuid::new_v4();
    let request = || TerminalStart {
        request_id,
        scope: f.scope.clone(),
        rows: 24,
        cols: 80,
    };
    let command = || {
        let mut c = CommandBuilder::new("/bin/sh");
        c.args(["-c", "printf x >> started-count; sleep 0.1; exit 3"]);
        c
    };
    let view = broker
        .start_command(f.backend(), request(), command())
        .unwrap();
    let mut changed = CommandBuilder::new("/bin/sh");
    changed.args(["-c", "printf wrong >> started-count"]);
    assert!(broker
        .start_command(f.backend(), request(), changed)
        .is_err());
    let terminal = broker
        .session(&TerminalRequest {
            project_id: view.project_id,
            session_id: view.session_id,
            after_sequence: 0,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(7);
    while terminal.active() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(
        broker
            .start_command(f.backend(), request(), command())
            .unwrap()
            .session_id,
        view.session_id
    );
    broker.shutdown();
    drop(broker);
    let reopened = IdeWorkspaceBroker::default();
    let error = reopened
        .start_command(f.backend(), request(), command())
        .unwrap_err();
    assert!(error.contains("will not launch again"));
    assert_eq!(
        std::fs::read_to_string(f.root.join("started-count")).unwrap(),
        "x"
    );
    let history = f
        .backend
        .service
        .native_process_history(&f.backend.session, view.project_id, view.session_id)
        .unwrap();
    assert!(matches!(
        history.observations.last().unwrap().data,
        NativeProcessData::LeaderExited {
            exit_code: Some(3),
            ..
        }
    ));
}
#[test]
fn pty_conflicting_request_retains_no_launch_and_cannot_start_after_original_exits() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let original_id = Uuid::new_v4();
    let rejected_id = Uuid::new_v4();
    let request = |request_id| TerminalStart {
        request_id,
        scope: f.scope.clone(),
        rows: 24,
        cols: 80,
    };
    let original_command = || {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args([
            "-c",
            "printf x >> started-count; IFS= read -r release; exit 3",
        ]);
        command
    };
    let rejected_command = || {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "printf wrong >> unexpected-launch"]);
        command
    };
    let original = broker
        .start_command(f.backend(), request(original_id), original_command())
        .unwrap();
    let terminal = broker
        .session(&TerminalRequest {
            project_id: original.project_id,
            session_id: original.session_id,
            after_sequence: 0,
        })
        .unwrap();
    assert!(terminal.active());
    let rejection = broker
        .start_command(f.backend(), request(rejected_id), rejected_command())
        .unwrap_err();
    assert!(rejection.contains("this request was not launched"));
    assert_eq!(
        broker
            .start_command(f.backend(), request(original_id), original_command())
            .unwrap()
            .session_id,
        original.session_id
    );
    let page = f
        .backend
        .service
        .native_process_evidence_page(&f.backend.session, original.project_id, None, None, 16)
        .unwrap();
    let rejected = page
        .batches
        .iter()
        .find(|batch| batch.receipt.command_id == rejected_id)
        .unwrap();
    assert_ne!(rejected.receipt.process_run_id, original.session_id);
    assert!(!rejected.receipt.execution_available);
    let rejected_run_id = rejected.receipt.process_run_id;
    let no_launch = f
        .backend
        .service
        .native_process_history(&f.backend.session, original.project_id, rejected_run_id)
        .unwrap();
    assert_eq!(no_launch.phase, "launchNotStarted");
    assert_eq!(no_launch.observations.len(), 1);
    assert!(matches!(
        &no_launch.observations[0].data,
        NativeProcessData::LaunchNotStarted { detail }
            if detail.contains(&original.session_id.to_string())
    ));
    assert!(broker
        .start_command(f.backend(), request(rejected_id), rejected_command())
        .unwrap_err()
        .contains("will not launch again"));
    terminal
        .input
        .lock()
        .unwrap()
        .write_all(b"continue\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(7);
    while terminal.active() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(broker
        .start_command(f.backend(), request(rejected_id), rejected_command())
        .unwrap_err()
        .contains("will not launch again"));
    broker.shutdown();
    drop(broker);
    let reopened = IdeWorkspaceBroker::default();
    assert!(reopened
        .start_command(f.backend(), request(rejected_id), rejected_command())
        .unwrap_err()
        .contains("will not launch again"));
    let unchanged = f
        .backend
        .service
        .native_process_history(&f.backend.session, original.project_id, rejected_run_id)
        .unwrap();
    assert_eq!(unchanged.receipt.revision, no_launch.receipt.revision);
    assert_eq!(unchanged.observations.len(), 1);
    assert_eq!(
        std::fs::read_to_string(f.root.join("started-count")).unwrap(),
        "x"
    );
    assert!(!f.root.join("unexpected-launch").exists());
}

#[test]
fn pty_failed_spawn_retains_original_intent_and_failed_observation_without_fake_exit() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let request_id = Uuid::new_v4();
    let request = || TerminalStart {
        request_id,
        scope: f.scope.clone(),
        rows: 24,
        cols: 80,
    };
    let command = || CommandBuilder::new(f.root.join("does-not-exist"));
    assert!(broker
        .start_command(f.backend(), request(), command())
        .is_err());
    let page = f
        .backend
        .service
        .native_process_evidence_page(
            &f.backend.session,
            f.scope.expected_project_id,
            None,
            None,
            16,
        )
        .unwrap();
    assert_eq!(page.batches.len(), 3);
    assert_eq!(page.batches[0].receipt.command_id, request_id);
    let run = page.batches[0].receipt.process_run_id;
    let history = f
        .backend
        .service
        .native_process_history(&f.backend.session, f.scope.expected_project_id, run)
        .unwrap();
    assert_eq!(history.phase, "spawnFailed");
    assert!(!history
        .observations
        .iter()
        .any(|o| matches!(o.data, NativeProcessData::LeaderExited { .. })));
    assert!(broker
        .start_command(f.backend(), request(), command())
        .unwrap_err()
        .contains("will not launch again"));
    let writer = f.backend.reserve(&f.scope).unwrap();
    f.backend.finish(&writer, true).unwrap();
}
#[test]
fn pty_missing_request_identity_is_rejected_before_launch() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let mut command = CommandBuilder::new("/bin/sh");
    command.args(["-c", "printf wrong > unexpected-launch"]);
    assert!(broker
        .start_command(
            f.backend(),
            TerminalStart {
                request_id: Uuid::nil(),
                scope: f.scope.clone(),
                rows: 24,
                cols: 80
            },
            command
        )
        .is_err());
    assert!(!f.root.join("unexpected-launch").exists());
    assert!(f
        .backend
        .service
        .native_process_evidence_page(
            &f.backend.session,
            f.scope.expected_project_id,
            None,
            None,
            16
        )
        .unwrap()
        .batches
        .is_empty());
}

#[test]
fn original_terminal_inspection_bypasses_start_mutex_and_selection_without_replay() {
    let f = Fixture::new();
    let broker = Arc::new(IdeWorkspaceBroker::default());
    let request_id = Uuid::new_v4();
    let mut command = CommandBuilder::new("/bin/sh");
    command.args([
        "-c",
        "printf x >> original-launch-count; IFS= read -r value",
    ]);
    let original = || TerminalStart {
        request_id,
        scope: f.scope.clone(),
        rows: 24,
        cols: 80,
    };
    let started = broker
        .start_command(f.backend(), original(), command)
        .unwrap();
    let other = f.root.parent().unwrap().join("selected-other");
    std::fs::create_dir(&other).unwrap();
    let catalog = f
        .backend
        .service
        .project_catalog(&f.backend.session)
        .unwrap();
    f.backend
        .service
        .open_project_fixture(
            &f.backend.session,
            &codeswitch_orchestrator::service::projects::OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation:
                    codeswitch_orchestrator::service::projects::ProjectOpenOperation::Register {
                        name: "Other selection".into(),
                        root_path: other.to_str().unwrap().into(),
                    },
            },
        )
        .unwrap();
    assert!(f.backend.resolve(&f.scope).is_err());
    let gate = broker.sessions.lock().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let observing = Arc::clone(&broker);
    let backend = f.backend();
    let project_id = f.scope.expected_project_id;
    let join = std::thread::spawn(move || {
        let result = observing.inspect_request(
            &backend,
            TerminalRequestInspectInput {
                project_id,
                request_id,
            },
        );
        send.send(result).unwrap();
    });
    let observed = receive
        .recv_timeout(Duration::from_secs(2))
        .expect("Read-only inspection waited for the launch mutex")
        .unwrap();
    let terminal = broker
        .session(&TerminalRequest {
            project_id,
            session_id: started.session_id,
            after_sequence: 0,
        })
        .unwrap();
    assert_eq!(observed.terminal.unwrap().session_id, started.session_id);
    assert_eq!(
        observed.history.unwrap().intent.descriptor.request_id,
        request_id
    );
    assert!(!observed.execution_available);
    drop(gate);
    join.join().unwrap();
    assert_eq!(
        broker.start(f.backend(), original()).unwrap().session_id,
        started.session_id
    );
    let mut changed = original();
    changed.rows = 30;
    assert!(broker
        .start(f.backend(), changed)
        .unwrap_err()
        .contains("dimensions"));
    let deadline = Instant::now() + Duration::from_secs(2);
    while !f.root.join("original-launch-count").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(f.root.join("original-launch-count").exists());
    assert!(terminal.active());
    let stopped = broker
        .stop_original(TerminalRequestInspectInput {
            project_id,
            request_id,
        })
        .unwrap();
    assert!(stopped.found && stopped.stop_requested && !stopped.execution_available);
    broker.shutdown();
    assert_eq!(
        std::fs::read_to_string(f.root.join("original-launch-count")).unwrap(),
        "x"
    );
    let history = f
        .backend
        .service
        .native_process_history(&f.backend.session, project_id, started.session_id)
        .unwrap();
    assert_eq!(
        history.intent.descriptor.original_project_revision,
        f.scope.expected_project_revision
    );
}

#[test]
fn missing_or_historical_terminal_inspection_never_creates_a_live_handle() {
    let f = Fixture::new();
    let broker = IdeWorkspaceBroker::default();
    let request_id = Uuid::new_v4();
    let missing = broker
        .inspect_request(
            &f.backend,
            TerminalRequestInspectInput {
                project_id: f.scope.expected_project_id,
                request_id,
            },
        )
        .unwrap();
    assert!(missing.history.is_none());
    assert!(missing.terminal.is_none());
    assert!(!missing.execution_available);
    let resolved = f.backend.resolve(&f.scope).unwrap();
    let original = PrepareNativeProcess {
        request_id,
        project_id: f.scope.expected_project_id,
        original_project_revision: f.scope.expected_project_revision,
        binding: resolved.binding,
        kind: NativeProcessKind::PtyShell,
        canonical_cwd: resolved.root.to_str().unwrap().into(),
        program: "/bin/sh".into(),
        args: vec!["-l".into()],
        definition: None,
        native_service_session_id: None,
    };
    let retained = f
        .backend
        .service
        .prepare_native_process(&f.backend.session, &original)
        .unwrap();
    let historical = broker
        .inspect_request(
            &f.backend,
            TerminalRequestInspectInput {
                project_id: f.scope.expected_project_id,
                request_id,
            },
        )
        .unwrap();
    assert_eq!(
        historical.history.unwrap().intent.process_run_id,
        retained.receipt.process_run_id
    );
    assert!(historical.terminal.is_none());
    let error = broker
        .start(
            f.backend(),
            TerminalStart {
                request_id,
                scope: f.scope.clone(),
                rows: 24,
                cols: 80,
            },
        )
        .unwrap_err();
    assert!(error.contains("will not launch again"));
    assert!(broker.observed.lock().unwrap().is_empty());
    assert!(f
        .backend
        .service
        .native_process_history(
            &f.backend.session,
            f.scope.expected_project_id,
            retained.receipt.process_run_id
        )
        .unwrap()
        .observations
        .is_empty());
}
