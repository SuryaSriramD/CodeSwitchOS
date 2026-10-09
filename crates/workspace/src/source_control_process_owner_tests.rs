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
    original.signal_group().unwrap();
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

#[test]
fn actual_git_read_preserves_complete_original_output_after_clean_exit() {
    let temp = tempfile::tempdir().unwrap();
    git2::Repository::init(temp.path()).unwrap();
    std::fs::write(temp.path().join("original.txt"), "original content\n").unwrap();
    let engine = GitEngine::discover().unwrap();
    // Exercise the real command -> original exit -> group cleanup -> bounded
    // drain -> read classification, not just the negative signal primitive.
    let output = engine
        .read(
            temp.path(),
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .unwrap();
    assert_eq!(output, b"?? original.txt\n");
}

#[cfg(target_os = "macos")]
#[test]
fn actual_live_group_member_cannot_classify_permission_failure_as_zombie_only() {
    let mut original = spawn("sleep 10 & exit 0");
    exited(&mut original);
    let observed = group_has_no_live_members(original.child.id(), GROUP_MEMBERS);
    let refused = original.classify_group_error(std::io::Error::from_raw_os_error(libc::EPERM));
    // Actual negative cleanup always uses the retained original group, never
    // the observed member PID. No escaped descendant settlement is asserted.
    let cleanup = original.signal_group();
    let status = original.reap();
    assert!(!observed);
    assert_eq!(refused.unwrap_err().raw_os_error(), Some(libc::EPERM));
    cleanup.unwrap();
    status.unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn actual_truncated_group_inventory_stays_unknown_and_never_reauthorizes_echild() {
    let mut original = spawn("exit 0");
    exited(&mut original);
    assert!(!group_has_no_live_members(original.child.id(), 1));
    assert!(group_has_no_live_members(
        original.child.id(),
        GROUP_MEMBERS
    ));
    original
        .classify_group_error(std::io::Error::from_raw_os_error(libc::EPERM))
        .unwrap();
    external_wait(&original);
    let before = signal_observer::count();
    assert_eq!(
        original
            .classify_group_error(std::io::Error::from_raw_os_error(libc::EPERM))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    assert!(original.signal_group().is_err());
    drop(original);
    assert_eq!(signal_observer::count(), before);
}
