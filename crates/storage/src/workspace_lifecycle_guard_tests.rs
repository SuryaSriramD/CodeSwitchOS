//! Advisory owner liveness only. Durable reservations survive guard/process loss.
use super::*;
use crate::Store;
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
use uuid::Uuid;

const KEY: [u8; 32] = [113; 32];

fn operation() -> String {
    Uuid::new_v4().to_string()
}

#[test]
fn same_operation_excludes_handles_and_threads_without_blocking_other_work() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lifecycle.db");
    let store = Arc::new(Store::open(&path, &KEY).unwrap());
    let other = Store::open(&path, &KEY).unwrap();
    let unrelated = Store::open(directory.path().join("unrelated.db"), &KEY).unwrap();
    let id = operation();
    let guard = store.workspace_lifecycle_guard(&id).unwrap();
    guard.validate().unwrap();
    let started = Instant::now();
    for contender in [&*store, &other] {
        assert!(matches!(
            contender.workspace_lifecycle_guard(&id),
            Err(Error::DispatchBusy)
        ));
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "operation conflicts must not wait for the database dispatch timeout"
    );
    let worker = store.clone();
    let worker_id = id.clone();
    let thread = std::thread::spawn(move || {
        assert!(matches!(
            worker.workspace_lifecycle_guard(&worker_id),
            Err(Error::DispatchBusy)
        ));
    });
    thread.join().unwrap();

    let other_id = operation();
    let independent = other.workspace_lifecycle_guard(&other_id).unwrap();
    independent.validate().unwrap();
    let separate_database = unrelated.workspace_lifecycle_guard(&id).unwrap();
    separate_database.validate().unwrap();
    store
        .commit("progress", 0, "first", &json!({"step":1}), &[])
        .unwrap();
    other
        .commit("progress", 1, "second", &json!({"step":2}), &[])
        .unwrap();
    assert_eq!(
        store.load_projection("progress").unwrap().unwrap().revision,
        2
    );
    assert!(store.lock().unwrap().is_autocommit());
    guard.validate().unwrap();
}

#[test]
fn guard_drop_releases_only_the_advisory_lock_and_keeps_durable_reservation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lifecycle.db");
    let store = Store::open(&path, &KEY).unwrap();
    let id = operation();
    let reservation =
        json!({"operationId":id,"state":"pending","writerReserved":true,"effects":"unknown"});
    store
        .commit("operation", 0, "reserve", &reservation, &[])
        .unwrap();
    let before = store.load_projection("operation").unwrap().unwrap();
    let guard = store.workspace_lifecycle_guard(&id).unwrap();
    guard.validate().unwrap();
    drop(guard);
    let reopened = Store::open(&path, &KEY).unwrap();
    let next_owner = reopened.workspace_lifecycle_guard(&id).unwrap();
    next_owner.validate().unwrap();
    assert_eq!(
        reopened.load_projection("operation").unwrap().unwrap(),
        before
    );
    assert_eq!(
        reopened
            .load_command_projection("operation", "reserve")
            .unwrap()
            .unwrap(),
        reservation
    );
    assert!(reopened.pending_outbox(10).unwrap().is_empty());
}

#[test]
fn validation_rejects_replaced_operation_lock_directory_and_database() {
    for replaced in ["lock", "directory", "database", "symlink", "permissions"] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lifecycle.db");
        let store = Store::open(&path, &KEY).unwrap();
        let guard = store.workspace_lifecycle_guard(&operation()).unwrap();
        let lock_dir = directory.path().join(DIRECTORY);
        let lock_path = lock_dir.join(guard.name.to_string_lossy().as_ref());
        assert_eq!(fs::metadata(&lock_dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&lock_path).unwrap().mode() & 0o777, 0o600);
        let sentinel = directory.path().join("sentinel");
        match replaced {
            "lock" => {
                fs::rename(&lock_path, lock_dir.join("old-operation-lock")).unwrap();
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&lock_path)
                    .unwrap();
            }
            "directory" => {
                fs::rename(&lock_dir, directory.path().join("old-locks")).unwrap();
                fs::create_dir(&lock_dir).unwrap();
                fs::set_permissions(&lock_dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
            "database" => {
                fs::rename(&path, directory.path().join("old.db")).unwrap();
                File::create(&path).unwrap();
            }
            "symlink" => {
                fs::rename(&lock_path, lock_dir.join("old-operation-lock")).unwrap();
                fs::write(&sentinel, b"must remain unchanged").unwrap();
                symlink(&sentinel, &lock_path).unwrap();
            }
            "permissions" => {
                fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            guard.validate().is_err(),
            "{replaced} replacement must invalidate the old owner"
        );
        if replaced == "symlink" {
            assert_eq!(fs::read(sentinel).unwrap(), b"must remain unchanged");
        }
    }
}

#[test]
fn invalid_nil_and_noncanonical_operation_ids_create_no_lock_files() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("lifecycle.db"), &KEY).unwrap();
    let lock_dir = directory.path().join(DIRECTORY);
    let before = fs::read_dir(&lock_dir).unwrap().count();
    for id in [
        "",
        "not-a-uuid",
        "../outside",
        "\0",
        "00000000-0000-0000-0000-000000000000",
        "ABCDEFAB-CDEF-4ABC-8DEF-ABCDEFABCDEF",
        "abcdefabcdef4abc8defabcdefabcdef",
    ] {
        assert!(
            matches!(
                store.workspace_lifecycle_guard(id),
                Err(Error::InvalidInput)
            ),
            "invalid operation {id:?} was accepted"
        );
    }
    assert_eq!(fs::read_dir(&lock_dir).unwrap().count(), before);
}

struct FixtureChild {
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<String>,
}
impl FixtureChild {
    fn start(path: &Path, id: &str, mode: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "dispatch_gate::workspace_lifecycle_guard_tests::child_process",
                "--nocapture",
            ])
            .env("CODESWITCH_LIFECYCLE_FIXTURE_DB", path)
            .env("CODESWITCH_LIFECYCLE_FIXTURE_OPERATION", id)
            .env("CODESWITCH_LIFECYCLE_FIXTURE_MODE", mode)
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
    fn expect(&self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let line = self
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("lifecycle child marker timeout");
            if line == expected {
                return;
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
            assert!(Instant::now() < deadline, "lifecycle child failed to exit");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for FixtureChild {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if self.child.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[test]
fn separate_process_conflict_is_nonblocking_and_normal_commits_still_progress() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lifecycle.db");
    let store = Store::open(&path, &KEY).unwrap();
    let id = operation();
    let guard = store.workspace_lifecycle_guard(&id).unwrap();
    let mut child = FixtureChild::start(&path, &id, "probe");
    child.expect("READY");
    child.send();
    child.expect("BLOCKED");
    child.expect("COMMITTED");
    assert_eq!(
        store
            .load_projection("child-progress")
            .unwrap()
            .unwrap()
            .value["progress"],
        true
    );
    guard.validate().unwrap();
    drop(guard);
    child.send();
    child.expect("ACQUIRED");
    assert!(child.finish().success());
}

#[test]
fn actual_sigkill_releases_owner_lock_without_resolving_durable_operation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lifecycle.db");
    let store = Store::open(&path, &KEY).unwrap();
    let id = operation();
    let mut child = FixtureChild::start(&path, &id, "hold");
    child.expect("READY");
    child.send();
    child.expect("HELD");
    assert!(matches!(
        store.workspace_lifecycle_guard(&id),
        Err(Error::DispatchBusy)
    ));
    let reservation = store.load_projection("operation").unwrap().unwrap();
    assert_eq!(reservation.value["state"], "pending");
    assert_eq!(reservation.value["effects"], "unknown");
    child.child.kill().unwrap();
    assert_eq!(child.finish().signal(), Some(libc::SIGKILL));
    let guard = store.workspace_lifecycle_guard(&id).unwrap();
    guard.validate().unwrap();
    assert_eq!(
        store.load_projection("operation").unwrap().unwrap(),
        reservation
    );
    assert!(store.pending_outbox(10).unwrap().is_empty());
}

/// Internal same-executable fixture. No app-owned credentials or real helper runs.
#[test]
#[ignore]
fn child_process() {
    let path = std::env::var_os("CODESWITCH_LIFECYCLE_FIXTURE_DB").expect("fixture database");
    let id = std::env::var("CODESWITCH_LIFECYCLE_FIXTURE_OPERATION").expect("fixture operation");
    let mode = std::env::var("CODESWITCH_LIFECYCLE_FIXTURE_MODE").expect("fixture mode");
    let store = Store::open(path, &KEY).unwrap();
    println!("READY");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    if mode == "probe" {
        let started = Instant::now();
        assert!(matches!(
            store.workspace_lifecycle_guard(&id),
            Err(Error::DispatchBusy)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        println!("BLOCKED");
        std::io::stdout().flush().unwrap();
        store
            .commit(
                "child-progress",
                0,
                "progress",
                &json!({"progress":true}),
                &[],
            )
            .unwrap();
        println!("COMMITTED");
        std::io::stdout().flush().unwrap();
        line.clear();
        std::io::stdin().read_line(&mut line).unwrap();
        let guard = store.workspace_lifecycle_guard(&id).unwrap();
        guard.validate().unwrap();
        println!("ACQUIRED");
        std::io::stdout().flush().unwrap();
    } else {
        assert_eq!(mode, "hold");
        let guard = store.workspace_lifecycle_guard(&id).unwrap();
        store.commit("operation", 0, "reserve", &json!({"operationId":id,"state":"pending","writerReserved":true,"effects":"unknown"}), &[]).unwrap();
        guard.validate().unwrap();
        println!("HELD");
        std::io::stdout().flush().unwrap();
        line.clear();
        std::io::stdin().read_line(&mut line).unwrap();
        drop(guard);
    }
}
