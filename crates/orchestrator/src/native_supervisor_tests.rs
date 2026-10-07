use super::*;
use codeswitch_storage::Store;
#[test]
fn observation_summaries_never_serialize_stderr_or_partial_input() {
    let summary = event_summary(&TransportEvent::Stderr {
        source_sequence: 7,
        bytes: b"secret-fragment".to_vec(),
    });
    assert_eq!(summary["bytes"], 15);
    assert!(!summary.to_string().contains("secret-fragment"));
    assert_eq!(summary["sourceSequence"], 7);
}
#[test]
fn unexpected_method_names_are_hashed_and_remain_unsupported() {
    let summary = session_summary(&SessionEvent::Unsupported {
        event_type: "secret-unrecognized-event".into(),
        request_id: None,
    });
    assert_eq!(summary["kind"], "unsupported");
    assert_eq!(summary["nameDigest"].as_str().unwrap().len(), 64);
    assert!(!summary.to_string().contains("secret-unrecognized-event"));
}
#[test]
fn runner_failure_summary_is_a_fixed_category_not_process_absence() {
    let summary = runner_summary(&Err(codeswitch_runner::ClientError::ChannelFailed));
    assert_eq!(summary["kind"], "runnerFault");
    assert!(summary.get("noSpawn").is_none());
    assert!(summary.get("quiescenceVerified").is_none());
}

#[test]
fn final_launch_closure_keeps_actual_dispatch_gate_until_callback_handback() {
    // Serialization regression only: the callback launches no process and the
    // synthetic mutation does not create any qualification or admission proof.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gate.db");
    let store = Store::open(&path, &[152; 32]).unwrap();
    let other = Store::open(&path, &[152; 32]).unwrap();
    let (start_tx, start_rx) = std::sync::mpsc::sync_channel(1);
    let (trying_tx, trying_rx) = std::sync::mpsc::sync_channel(1);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    let stop = AtomicBool::new(false);
    let mut handback = None;
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            start_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            trying_tx.send(()).unwrap();
            other
                .commit(
                    "fixture.authority",
                    0,
                    "fixture-mutation",
                    &json!({"revision":1}),
                    &[],
                )
                .unwrap();
            done_tx.send(()).unwrap();
        });
        let guard = store.dispatch_guard().unwrap();
        with_prepared_launch_guard(guard, &stop, || {
            start_tx.send(()).unwrap();
            trying_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(matches!(
                done_rx.recv_timeout(Duration::from_millis(50)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            handback = Some("callback completed");
            assert!(matches!(
                done_rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            ));
            Ok(())
        })
        .unwrap();
        assert_eq!(handback, Some("callback completed"));
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        writer.join().unwrap();
    });
    assert_eq!(
        store
            .load_projection("fixture.authority")
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}
#[test]
fn launch_closure_stop_and_failure_drop_gate_without_discarding_handback() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("gate.db"), &[152; 32]).unwrap();
    let mut entered = false;
    let result = with_prepared_launch_guard(
        store.dispatch_guard().unwrap(),
        &AtomicBool::new(true),
        || {
            entered = true;
            Ok(())
        },
    );
    assert!(result.is_err());
    assert!(!entered);
    let mut handback = None;
    let result: Result<()> = with_prepared_launch_guard(
        store.dispatch_guard().unwrap(),
        &AtomicBool::new(false),
        || {
            handback = Some("synthetic retained error state");
            Err(denied("fixture setup failure"))
        },
    );
    assert!(result.is_err());
    assert_eq!(handback, Some("synthetic retained error state"));
    drop(store.dispatch_guard().unwrap());
}
