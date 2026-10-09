use super::*;
use crate::ide_workspace::tests::Fixture;
fn original(f: &Fixture, mode: &str) -> Arc<Owner> {
    let owner = Owner::fixture(
        f.backend(),
        ServiceStart {
            scope: f.scope.clone(),
            mode: mode.into(),
        },
    );
    if mode == "language" {
        prepare(&owner);
    }
    owner
}
fn prepare(owner: &Owner) {
    let resolved = owner.backend.resolve(&owner.request.scope).unwrap();
    owner.prepare_input(&resolved.binding).unwrap();
}
fn command(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}
fn until(mut check: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(4);
    while !check() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
}
struct StopOnDrop(Arc<Owner>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::SeqCst);
        let _ = self.0.cleanup();
    }
}
#[test]
fn externally_reaped_original_never_signals_any_numeric_group() {
    let f = Fixture::new();
    let owner = original(&f, "language");
    let _cleanup = StopOnDrop(Arc::clone(&owner));
    owner
        .spawn_process(&mut command(Path::new("/bin/sh"), &["-c", "exit 0"]))
        .unwrap();
    until(|| {
        owner
            .process
            .lock()
            .unwrap()
            .original_exit()
            .unwrap()
            .is_some()
    });
    let id = owner.process.lock().unwrap().child.as_ref().unwrap().id() as i32;
    let mut status = 0;
    assert_eq!(unsafe { libc::waitpid(id, &mut status, 0) }, id);
    let before = signal_observer::count();
    let mut process = owner.process.lock().unwrap();
    assert!(process.signal(libc::SIGKILL).is_err());
    assert!(process.original_exit().is_err());
    assert!(process.signal(libc::SIGTERM).is_err());
    assert!(process.reaped && process.uncertain);
    drop(process);
    assert_eq!(signal_observer::count(), before);
}
#[test]
fn negative_stop_signals_original_group_and_retains_the_reaped_child() {
    let f = Fixture::new();
    let owner = original(&f, "language");
    let _cleanup = StopOnDrop(Arc::clone(&owner));
    owner
        .spawn_process(&mut command(Path::new("/bin/sh"), &["-c", "read value"]))
        .unwrap();
    let before = signal_observer::count();
    owner.stop.store(true, Ordering::SeqCst);
    let result = owner.cleanup();
    assert!(result.is_ok(), "{result:?}");
    assert!(signal_observer::count() > before);
    let mut process = owner.process.lock().unwrap();
    assert!(process.reaped && process.child.is_some());
    let after = signal_observer::count();
    assert!(process.signal(libc::SIGKILL).is_err());
    assert_eq!(signal_observer::count(), after);
}
#[test]
fn original_group_stop_cannot_settle_actual_escaped_descendant_or_tools_writer() {
    let f = Fixture::new();
    let owner = original(&f, "tools");
    let _cleanup = StopOnDrop(Arc::clone(&owner));
    *owner.writer.lock().unwrap() = Some(owner.backend.reserve(&f.scope).unwrap());
    prepare(&owner);
    let marker = f.root.join("escaped-finished");
    let code = "const {spawn}=require('child_process'); const child=spawn(process.execPath,['-e','setTimeout(()=>{require(\"fs\").writeFileSync(process.argv[1],\"escaped\")},600)',process.argv[1]],{detached:true,stdio:'ignore'}); child.unref(); process.stdout.write('ready\\n'); process.stdin.resume();";
    let node = installed_node().unwrap();
    owner
        .spawn_process(&mut command(&node, &["-e", code, marker.to_str().unwrap()]))
        .unwrap();
    let mut stdout = owner
        .process
        .lock()
        .unwrap()
        .child
        .as_mut()
        .unwrap()
        .stdout
        .take()
        .unwrap();
    let flags = unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    let mut bytes = Vec::new();
    until(|| {
        let mut b = [0u8; 32];
        if let Ok(n) = stdout.read(&mut b) {
            bytes.extend_from_slice(&b[..n]);
        }
        bytes.ends_with(b"ready\n")
    });
    owner.stop.store(true, Ordering::SeqCst);
    let result = owner.cleanup();
    // The escaped fixture naturally terminates; no discovered PID is signalled.
    until(|| marker.exists());
    assert!(result.unwrap_err().contains("descendant"));
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "escaped");
    assert!(owner.writer.lock().unwrap().is_some());
    assert!(owner.process.lock().unwrap().uncertain);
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
}
#[test]
fn fallible_pipe_setup_keeps_exact_child_for_negative_cleanup() {
    let f = Fixture::new();
    let owner = original(&f, "language");
    let _cleanup = StopOnDrop(Arc::clone(&owner));
    let mut process = command(Path::new("/bin/sh"), &["-c", "sleep 1"]);
    process.stdin(Stdio::null());
    owner.spawn_process(&mut process).unwrap();
    let missing_input = owner
        .process
        .lock()
        .unwrap()
        .child
        .as_mut()
        .unwrap()
        .stdin
        .take()
        .is_none();
    owner.stop.store(true, Ordering::SeqCst);
    let _ = owner.cleanup();
    assert!(missing_input);
    assert!(owner.process.lock().unwrap().child.is_some());
    assert!(owner
        .spawn_process(&mut command(Path::new("/bin/true"), &[]))
        .is_err());
}
