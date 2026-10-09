use super::*;
use crate::{NewEvent, ProjectionGuard, ProjectionUpdate, Store};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::{symlink, PermissionsExt},
        process::ExitStatusExt,
    },
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, Arc},
};
const KEY: [u8; 32] = [105; 32];

#[test]
fn held_gate_commits_claim_without_holding_sqlite_transaction_or_blocking_reads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let reader = Store::open(&path, &KEY).unwrap();
    let unrelated = Store::open(directory.path().join("other.db"), &KEY).unwrap();
    let guard = store.dispatch_guard().unwrap();
    let claim = json!({"state":"claimed","simulation":true});
    let receipt = store
        .commit_guarded_with_dispatch(&guard, "claim", 0, "claim-once", &claim, &[], &[])
        .unwrap();
    assert_eq!(receipt.revision, 1);
    assert!(store.lock().unwrap().is_autocommit());
    assert_eq!(
        reader.load_projection("claim").unwrap().unwrap().value,
        claim
    );
    unrelated
        .commit("independent", 0, "other-database", &json!({}), &[])
        .unwrap();
    let duplicate = store
        .commit_guarded_with_dispatch(&guard, "claim", 0, "claim-once", &claim, &[], &[])
        .unwrap();
    assert!(duplicate.duplicate);
    store
        .commit_with_updates_with_dispatch(
            &guard,
            "claim",
            1,
            "finish-bookkeeping",
            &json!({"state":"observed"}),
            &[],
            &[ProjectionUpdate {
                key: "companion".into(),
                expected_revision: 0,
                value: json!({"updated":true}),
            }],
            &[],
        )
        .unwrap();
    assert!(store.lock().unwrap().is_autocommit());
    drop(guard);
    assert!(
        store
            .commit("claim", 0, "claim-once", &claim, &[])
            .unwrap()
            .duplicate
    );
    assert_eq!(
        reader.load_projection("claim").unwrap().unwrap().revision,
        2
    );
    assert_eq!(
        reader
            .load_projection("companion")
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}

#[test]
fn guard_is_bound_to_exact_store_and_guarded_errors_leave_no_partial_commit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let same_database = Store::open(&path, &KEY).unwrap();
    let other_database = Store::open(directory.path().join("other.db"), &KEY).unwrap();
    let guard = store.dispatch_guard().unwrap();
    for foreign in [&same_database, &other_database] {
        assert!(matches!(
            foreign.commit_guarded_with_dispatch(
                &guard,
                "state",
                0,
                "foreign",
                &json!({}),
                &[],
                &[]
            ),
            Err(Error::DispatchGuardMismatch)
        ));
        assert!(matches!(
            foreign.commit_with_updates_with_dispatch(
                &guard,
                "state",
                0,
                "foreign",
                &json!({}),
                &[],
                &[],
                &[]
            ),
            Err(Error::DispatchGuardMismatch)
        ));
        assert!(foreign.load_projection("state").unwrap().is_none());
    }
    assert!(matches!(
        store.commit_guarded_with_dispatch(
            &guard,
            "state",
            0,
            "stale",
            &json!({}),
            &[],
            &[ProjectionGuard {
                key: "authority".into(),
                expected_revision: 1
            }]
        ),
        Err(Error::GuardConflict { .. })
    ));
    assert!(store
        .load_command_projection("state", "stale")
        .unwrap()
        .is_none());
}

#[test]
fn independent_store_handles_and_all_normal_commit_variants_wait_for_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let writers: Vec<_> = (0..3).map(|_| Store::open(&path, &KEY).unwrap()).collect();
    let guard = store.dispatch_guard().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let threads: Vec<_> = writers
        .into_iter()
        .enumerate()
        .map(|(index, writer)| {
            let ready = ready_tx.clone();
            let done = done_tx.clone();
            std::thread::spawn(move || {
                ready.send(()).unwrap();
                let key = format!("state-{index}");
                let result = match index {
                    0 => writer.commit(&key, 0, &key, &json!({"safe":true}), &[]),
                    1 => writer.commit_guarded(&key, 0, &key, &json!({"safe":true}), &[], &[]),
                    _ => writer.commit_with_updates(
                        &key,
                        0,
                        &key,
                        &json!({"safe":true}),
                        &[],
                        &[ProjectionUpdate {
                            key: "companion".into(),
                            expected_revision: 0,
                            value: json!({}),
                        }],
                        &[],
                    ),
                };
                done.send(result).unwrap();
            })
        })
        .collect();
    for _ in 0..3 {
        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    }
    assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
    for index in 0..3 {
        assert!(store
            .load_projection(&format!("state-{index}"))
            .unwrap()
            .is_none());
    }
    drop(guard);
    for _ in 0..3 {
        assert!(done_rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_ok());
    }
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn same_store_threads_and_outbox_writes_share_dispatch_exclusion() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(directory.path().join("gate.db"), &KEY).unwrap());
    store
        .commit(
            "state",
            0,
            "event",
            &json!({}),
            &[NewEvent::new("project", "fixture", json!({}))],
        )
        .unwrap();
    let delivery = store.pending_outbox(1).unwrap()[0].id.clone();
    let guard = store.dispatch_guard().unwrap();
    let (sender, receiver) = mpsc::channel();
    let worker = store.clone();
    let thread = std::thread::spawn(move || {
        sender.send(worker.acknowledge_outbox(&delivery)).unwrap();
    });
    assert!(receiver.recv_timeout(Duration::from_millis(100)).is_err());
    assert_eq!(store.pending_outbox(1).unwrap().len(), 1);
    drop(guard);
    assert!(receiver
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .unwrap());
    thread.join().unwrap();
}

#[test]
fn recursive_acquisition_is_bounded_and_dropping_guard_releases_gate() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("gate.db"), &KEY).unwrap();
    let guard = store.dispatch_guard().unwrap();
    let start = Instant::now();
    assert!(matches!(
        store
            .dispatch_gate
            .acquire_with_timeout(Duration::from_millis(50)),
        Err(Error::DispatchBusy)
    ));
    assert!(start.elapsed() < Duration::from_secs(1));
    drop(guard);
    assert!(store
        .dispatch_gate
        .acquire_with_timeout(Duration::from_millis(100))
        .is_ok());
}

#[test]
fn private_lock_paths_reject_symlinks_permissions_replacement_and_hardlink_aliases() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("untrusted");
    fs::create_dir(&target).unwrap();
    symlink(&target, directory.path().join(DIRECTORY)).unwrap();
    assert!(Store::open(directory.path().join("symlink.db"), &KEY).is_err());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    fs::remove_file(directory.path().join(DIRECTORY)).unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let gate_dir = directory.path().join(DIRECTORY);
    let lock_path = gate_dir.join(store.dispatch_gate.lock_name.to_string_lossy().as_ref());
    assert_eq!(fs::metadata(&gate_dir).unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&lock_path).unwrap().mode() & 0o777, 0o600);
    fs::set_permissions(&gate_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(store.dispatch_guard().is_err());
    fs::set_permissions(&gate_dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::hard_link(&path, directory.path().join("alias.db")).unwrap();
    assert!(store.dispatch_guard().is_err());
    assert!(Store::open(directory.path().join("alias.db"), &KEY).is_err());
    fs::remove_file(directory.path().join("alias.db")).unwrap();
    let guard = store.dispatch_guard().unwrap();
    fs::rename(&lock_path, gate_dir.join("old.lock")).unwrap();
    let replacement = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .unwrap();
    assert!(matches!(
        store.commit_guarded_with_dispatch(
            &guard,
            "state",
            0,
            "changed-lock",
            &json!({}),
            &[],
            &[]
        ),
        Err(Error::DispatchIdentityChanged)
    ));
    drop(replacement);
    drop(guard);
    assert!(store.dispatch_guard().is_err());
}

#[test]
fn database_path_replacement_and_system_parent_aliases_are_detected() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let canonical = path.canonicalize().unwrap();
    let alias_store = Store::open(&canonical, &KEY).unwrap();
    let guard = store.dispatch_guard().unwrap();
    assert!(matches!(
        alias_store
            .dispatch_gate
            .acquire_with_timeout(Duration::from_millis(50)),
        Err(Error::DispatchBusy)
    ));
    fs::rename(&path, directory.path().join("old.db")).unwrap();
    File::create(&path).unwrap();
    assert!(matches!(
        store.commit_guarded_with_dispatch(&guard, "state", 0, "changed-db", &json!({}), &[], &[]),
        Err(Error::DispatchIdentityChanged)
    ));
}

#[test]
fn parent_directory_rebinding_cannot_split_the_database_gate() {
    let outer = tempfile::tempdir().unwrap();
    let original = outer.path().join("original");
    fs::create_dir(&original).unwrap();
    let store = Store::open(original.join("gate.db"), &KEY).unwrap();
    let guard = store.dispatch_guard().unwrap();
    let moved = outer.path().join("moved");
    fs::rename(&original, &moved).unwrap();
    symlink(&moved, &original).unwrap();
    assert!(matches!(
        store.commit_guarded_with_dispatch(
            &guard,
            "state",
            0,
            "parent-moved",
            &json!({}),
            &[],
            &[]
        ),
        Err(Error::DispatchIdentityChanged)
    ));
    drop(guard);
    assert!(store.dispatch_guard().is_err());
}

#[test]
fn a_symlink_at_the_lock_leaf_is_never_followed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let lock = directory
        .path()
        .join(DIRECTORY)
        .join(store.dispatch_gate.lock_name.to_string_lossy().as_ref());
    fs::remove_file(&lock).unwrap();
    let target = directory.path().join("must-not-open");
    fs::write(&target, b"sentinel").unwrap();
    let mode = fs::metadata(&target).unwrap().mode();
    symlink(&target, &lock).unwrap();
    assert!(store.dispatch_guard().is_err());
    assert!(Store::open(&path, &KEY).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"sentinel");
    assert_eq!(fs::metadata(&target).unwrap().mode(), mode);
}

struct FixtureChild {
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<String>,
}
impl FixtureChild {
    fn start(path: &Path, mode: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "dispatch_gate::tests::child_process",
                "--nocapture",
            ])
            .env("CODESWITCH_DISPATCH_FIXTURE_DB", path)
            .env("CODESWITCH_DISPATCH_FIXTURE_MODE", mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, messages) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            messages,
        }
    }
    fn expect(&self, marker: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let line = self
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("child marker timeout");
            if line == marker {
                break;
            }
        }
    }
    fn send(&mut self) {
        self.stdin.write_all(b"continue\n").unwrap();
        self.stdin.flush().unwrap();
    }
    fn finish(&mut self) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "child failed to exit");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for FixtureChild {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.finish();
        }
    }
}

#[test]
fn separate_process_commit_waits_until_dispatch_finishes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let mut child = FixtureChild::start(&path, "commit");
    child.expect("READY");
    let guard = store.dispatch_guard().unwrap();
    child.send();
    child.expect("ATTEMPTING");
    child.expect("BLOCKED");
    assert!(child
        .messages
        .recv_timeout(Duration::from_millis(150))
        .is_err());
    assert!(store.load_projection("child").unwrap().is_none());
    drop(guard);
    child.expect("COMMITTED");
    assert!(child.finish().success());
    assert_eq!(store.load_projection("child").unwrap().unwrap().revision, 1);
}

#[test]
fn actual_sigkill_releases_gate_but_retains_committed_claim() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gate.db");
    let store = Store::open(&path, &KEY).unwrap();
    let mut child = FixtureChild::start(&path, "hold");
    child.expect("READY");
    child.send();
    child.expect("CLAIMED");
    assert!(matches!(
        store
            .dispatch_gate
            .acquire_with_timeout(Duration::from_millis(50)),
        Err(Error::DispatchBusy)
    ));
    assert_eq!(
        store.load_projection("child").unwrap().unwrap().value["state"],
        "claimed"
    );
    child.child.kill().unwrap();
    assert_eq!(child.finish().signal(), Some(libc::SIGKILL));
    let guard = store
        .dispatch_gate
        .acquire_with_timeout(Duration::from_secs(1))
        .unwrap();
    assert_eq!(store.load_projection("child").unwrap().unwrap().revision, 1);
    store
        .commit_guarded_with_dispatch(
            &guard,
            "child",
            1,
            "recover-bookkeeping",
            &json!({"state":"reconciliationRequired"}),
            &[],
            &[],
        )
        .unwrap();
}

/// Internal exact-executable fixture entry point. No provider or app-owned key is used.
#[test]
#[ignore]
fn child_process() {
    let path = std::env::var_os("CODESWITCH_DISPATCH_FIXTURE_DB").expect("fixture database");
    let mode = std::env::var("CODESWITCH_DISPATCH_FIXTURE_MODE").expect("fixture mode");
    let store = Store::open(path, &KEY).unwrap();
    println!("READY");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    if mode == "commit" {
        println!("ATTEMPTING");
        std::io::stdout().flush().unwrap();
        assert!(matches!(
            store
                .dispatch_gate
                .acquire_with_timeout(Duration::from_millis(50)),
            Err(Error::DispatchBusy)
        ));
        println!("BLOCKED");
        std::io::stdout().flush().unwrap();
        store
            .commit(
                "child",
                0,
                "child-commit",
                &json!({"state":"committed"}),
                &[],
            )
            .unwrap();
        println!("COMMITTED");
        std::io::stdout().flush().unwrap();
    } else {
        assert_eq!(mode, "hold");
        let guard = store.dispatch_guard().unwrap();
        store
            .commit_guarded_with_dispatch(
                &guard,
                "child",
                0,
                "child-claim",
                &json!({"state":"claimed"}),
                &[],
                &[],
            )
            .unwrap();
        println!("CLAIMED");
        std::io::stdout().flush().unwrap();
        line.clear();
        std::io::stdin().read_line(&mut line).unwrap();
        drop(guard);
    }
}

#[test]
fn explicit_lock_create_then_existing_open_preserves_bytes_and_identity() {
    let directory = tempfile::tempdir().unwrap();
    let parent = open_dir(directory.path()).unwrap();
    let name = CString::new("original.lock").unwrap();
    let mut original = open_or_create_lock(&parent, &name).unwrap();
    validate_file(&original, true).unwrap();
    original.write_all(b"retained lock sentinel").unwrap();
    let existing = open_or_create_lock(&parent, &name).unwrap();
    validate_file(&existing, true).unwrap();
    assert!(Identity::of(&original).unwrap() == Identity::of(&existing).unwrap());
    assert_eq!(
        fs::read(directory.path().join("original.lock")).unwrap(),
        b"retained lock sentinel"
    );
}

#[test]
fn simultaneous_explicit_lock_creators_all_open_the_same_original_leaf() {
    let directory = Arc::new(tempfile::tempdir().unwrap());
    let start = Arc::new(std::sync::Barrier::new(8));
    let threads = (0..8)
        .map(|_| {
            let directory = Arc::clone(&directory);
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                let parent = open_dir(directory.path())?;
                let name = CString::new("raced.lock").unwrap();
                let lock = open_or_create_lock(&parent, &name)?;
                validate_file(&lock, true)?;
                Ok::<_, Error>((lock, directory))
            })
        })
        .collect::<Vec<_>>();
    // Keep every successful original descriptor and directory until every child joins.
    let outcomes = threads
        .into_iter()
        .map(|thread| thread.join())
        .collect::<Vec<_>>();
    let owners = outcomes
        .into_iter()
        .map(|result| result.unwrap().unwrap())
        .collect::<Vec<_>>();
    let original = Identity::of(&owners[0].0).unwrap();
    assert!(owners
        .iter()
        .all(|(lock, _)| Identity::of(lock).unwrap() == original));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn explicit_lock_existing_fallback_never_follows_a_symlink() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("sentinel");
    fs::write(&target, b"unchanged").unwrap();
    let before = fs::metadata(&target).unwrap();
    symlink(&target, directory.path().join("untrusted.lock")).unwrap();
    let parent = open_dir(directory.path()).unwrap();
    assert!(open_or_create_lock(&parent, &CString::new("untrusted.lock").unwrap()).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"unchanged");
    let after = fs::metadata(&target).unwrap();
    assert_eq!(
        (after.dev(), after.ino(), after.mode()),
        (before.dev(), before.ino(), before.mode())
    );
}

#[test]
fn explicit_lock_open_preserves_private_mode_and_hardlink_refusals() {
    let directory = tempfile::tempdir().unwrap();
    let parent = open_dir(directory.path()).unwrap();
    let name = CString::new("invalid.lock").unwrap();
    let original = open_or_create_lock(&parent, &name).unwrap();
    fs::set_permissions(
        directory.path().join("invalid.lock"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let reopened = open_or_create_lock(&parent, &name).unwrap();
    assert!(matches!(
        validate_file(&reopened, true),
        Err(Error::DispatchIdentityChanged)
    ));
    fs::set_permissions(
        directory.path().join("invalid.lock"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::hard_link(
        directory.path().join("invalid.lock"),
        directory.path().join("alias.lock"),
    )
    .unwrap();
    assert!(matches!(
        validate_file(&original, true),
        Err(Error::DispatchIdentityChanged)
    ));
    let reopened = open_or_create_lock(&parent, &name).unwrap();
    assert!(matches!(
        validate_file(&reopened, true),
        Err(Error::DispatchIdentityChanged)
    ));
}
