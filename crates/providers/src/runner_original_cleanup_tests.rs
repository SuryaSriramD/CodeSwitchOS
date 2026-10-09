use super::*;
fn shell(script: &str) -> NativeRunner {
    NativeRunner::spawn_duplex(&CommandSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: "/".into(),
        environment: BTreeMap::new(),
        max_output_bytes: 4096,
    })
    .unwrap()
}
fn external_reap(runner: &NativeRunner) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let mut status = 0;
        let result = unsafe { libc::waitpid(runner.id() as i32, &mut status, libc::WNOHANG) };
        if result == runner.id() as i32 {
            return;
        }
        assert_eq!(result, 0, "disposable original wait failed");
        assert!(Instant::now() < end, "disposable original did not exit");
        thread::yield_now();
    }
}
#[test]
fn every_cleanup_entry_refuses_known_and_newly_detected_external_reaping_before_signal() {
    for already_observed in [false, true] {
        for entry in 0..5 {
            let mut original = shell("printf retained; exit 0");
            external_reap(&original);
            if already_observed {
                assert_eq!(
                    original.poll().unwrap_err().raw_os_error(),
                    Some(libc::ECHILD)
                );
                assert!(original.reaped);
            }
            let observer = SignalAttempts::begin();
            let mut callbacks = 0;
            let result = match entry {
                0 => original.stop(Duration::from_millis(10)).map(|_| ()),
                1 => original
                    .stop_with_stream(Duration::from_millis(10), &mut |_| {
                        callbacks += 1;
                        Ok(())
                    })
                    .map(|_| ()),
                2 => original
                    .finish_exited_with_stream(&mut |_| {
                        callbacks += 1;
                        Ok(())
                    })
                    .map(|_| ()),
                3 => original.finish(false, false, None).map(|_| ()),
                4 => {
                    drop(original);
                    Ok(())
                }
                _ => unreachable!(),
            };
            if entry != 4 {
                assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ECHILD));
            }
            assert_eq!(
                observer.count(),
                0,
                "entry {entry} attempted a signal after lost original ownership"
            );
            assert_eq!(callbacks, 0);
        }
    }
}
#[test]
fn original_echild_is_sticky_despite_retained_pipe_bytes_and_another_live_process() {
    let mut original = shell("printf old-output; exit 0");
    external_reap(&original);
    assert_eq!(
        original
            .verify_unreaped_running()
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    let mut replacement = shell("read line");
    assert!(replacement.verify_unreaped_running().is_ok());
    let observer = SignalAttempts::begin();
    assert_eq!(
        original.poll().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert!(!original.take_stream_chunks().is_empty());
    assert_eq!(
        original
            .signal_original_group(libc::SIGTERM)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    assert_eq!(
        original
            .verify_unreaped_running()
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(original);
    assert_eq!(observer.count(), 0);
    drop(observer);
    // The separately retained actual replacement remains independently stoppable.
    assert!(
        replacement
            .stop(Duration::from_millis(10))
            .unwrap()
            .cancelled
    );
}
#[test]
fn unreaped_zombie_still_anchors_negative_group_cleanup_without_settlement_claim() {
    let mut original = shell("printf original; exit 0");
    let end = Instant::now() + Duration::from_secs(3);
    while original.poll().unwrap().is_none() {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert!(!original.reaped);
    let observer = SignalAttempts::begin();
    let outcome = original
        .stop_with_stream(Duration::from_millis(10), &mut |_| Ok(()))
        .unwrap();
    assert!(observer.count() >= 2);
    assert!(outcome.status.success() && outcome.cancelled);
    assert_eq!(outcome.output.stdout, b"original");
    assert!(outcome.stream.unwrap().complete);
}
#[test]
fn actual_running_original_stop_remains_bounded_and_signals_its_original_group() {
    let original = shell("read line");
    let observer = SignalAttempts::begin();
    let start = Instant::now();
    let outcome = original.stop(Duration::from_millis(10)).unwrap();
    assert!(outcome.cancelled && !outcome.timed_out);
    assert!(observer.count() >= 2);
    assert!(start.elapsed() < Duration::from_secs(3));
}
