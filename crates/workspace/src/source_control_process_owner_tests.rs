use super::*;
use std::time::{Duration, Instant};
fn spawn(script: &str) -> OwnedChild {
    OwnedChild::new(
        Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap(),
    )
}
fn exited(child: &mut OwnedChild) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !child.original_exit().unwrap() {
        assert!(
            Instant::now() < deadline,
            "original Git fixture child deadline"
        );
        thread::sleep(Duration::from_millis(2));
    }
}
fn external_wait(child: &OwnedChild) {
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(child.child.id() as i32, &mut status, 0) },
        child.child.id() as i32
    );
}
#[test]
fn observed_echild_permanently_refuses_group_leader_and_drop_signals() {
    let mut original = spawn("exit 0");
    exited(&mut original);
    external_wait(&original);
    let before = signal_observer::count();
    assert_eq!(
        original.original_exit().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert!(original.signal_group().is_err());
    assert!(original.signal_leader().is_err());
    drop(original);
    assert_eq!(signal_observer::count(), before);
}
#[test]
fn actual_final_wait_echild_fences_drop_without_a_later_successful_observation() {
    let mut original = spawn("exit 0");
    exited(&mut original);
    external_wait(&original);
    let before = signal_observer::count();
    assert_eq!(
        original.reap().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(original);
    assert_eq!(signal_observer::count(), before);
}
#[test]
fn unreaped_zombie_anchors_original_cleanup_but_reaped_status_never_does() {
    let mut original = spawn("exit 0");
    exited(&mut original);
    let before = signal_observer::count();
    // The kernel retains the exact original group leader even after its exit.
    let _ = original.signal_group();
    assert_eq!(signal_observer::count(), before + 1);
    assert!(original.reap().unwrap().success());
    let after = signal_observer::count();
    assert!(original.signal_group().is_err());
    drop(original);
    assert_eq!(signal_observer::count(), after);
}
#[test]
fn fresh_unrelated_child_cannot_reauthorize_reaped_original_group() {
    let mut original = spawn("exit 0");
    exited(&mut original);
    external_wait(&original);
    let mut other = spawn("read value");
    assert!(!other.original_exit().unwrap());
    let before = signal_observer::count();
    assert!(original.signal_group().is_err());
    drop(original);
    assert_eq!(signal_observer::count(), before);
    other.signal_group().unwrap();
    let _ = other.reap().unwrap();
}
