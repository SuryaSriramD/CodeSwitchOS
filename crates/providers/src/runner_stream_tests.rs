use super::*;

const TAIL_BYTES: usize = STREAM_QUEUE_BYTES * 2;

fn closing_writer(root: &std::path::Path) -> NativeRunner {
    let script = format!(
        r#"
import os,pathlib,signal,time
payload=b'x'*{TAIL_BYTES}
def finish(signum,frame):
 signal.signal(signal.SIGTERM,signal.SIG_IGN)
 remaining=payload
 while remaining:remaining=remaining[os.write(1,remaining):]
 pathlib.Path('tail-written').write_text(str(len(payload)))
 os._exit(0)
signal.signal(signal.SIGTERM,finish)
signal.alarm(5)
pathlib.Path('ready').write_text('handler and payload ready')
# Avoid entering an unbounded pause after the C-level handler queued a signal.
# The Python handler still emits the tail only in response to actual SIGTERM.
while True:time.sleep(.001)
"#
    );
    let spec = CommandSpec {
        program: "/usr/bin/python3".into(),
        args: vec!["-c".into(), script.into()],
        cwd: root.into(),
        environment: BTreeMap::new(),
        // Stream delivery must not depend on retained diagnostic capture size.
        max_output_bytes: 1024,
    };
    let mut runner = NativeRunner::spawn_duplex(&spec).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !root.join("ready").exists() {
        assert!(runner.poll().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "closing writer did not become ready"
        );
        thread::sleep(Duration::from_millis(2));
    }
    runner
}

#[test]
fn termination_grace_pumps_a_tail_larger_than_the_bounded_stream_queue() {
    let dir = tempfile::tempdir().unwrap();
    let runner = closing_writer(dir.path());
    let mut delivered = 0;
    let outcome = runner
        .stop_with_stream(Duration::from_millis(100), &mut |chunk| {
            assert_eq!(chunk.stream, ProcessStream::Stdout);
            assert!(chunk.bytes.len() <= 8192);
            assert!(chunk.bytes.iter().all(|byte| *byte == b'x'));
            delivered += chunk.bytes.len();
            Ok(())
        })
        .unwrap();
    assert!(outcome.status.success(), "{}", outcome.status);
    assert_eq!(delivered, TAIL_BYTES);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("tail-written")).unwrap(),
        TAIL_BYTES.to_string()
    );
    assert_eq!(outcome.output.stdout.len(), 1024);
    assert!(outcome.output.discarded_bytes > 0);
    let stream = outcome.stream.unwrap();
    assert!(stream.complete);
    assert_eq!(stream.stdout_bytes, TAIL_BYTES as u64);
}

#[test]
fn first_sink_error_fences_callbacks_but_does_not_backpressure_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let runner = closing_writer(dir.path());
    let mut callbacks = 0;
    let outcome = runner
        .stop_with_stream(Duration::from_millis(100), &mut |_| {
            callbacks += 1;
            Err(io::ErrorKind::InvalidData.into())
        })
        .unwrap();
    assert_eq!(callbacks, 1);
    assert!(outcome.status.success(), "{}", outcome.status);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("tail-written")).unwrap(),
        TAIL_BYTES.to_string()
    );
    let stream = outcome.stream.unwrap();
    assert!(!stream.complete);
    assert_eq!(stream.stdout_bytes, TAIL_BYTES as u64);
}

#[test]
fn grace_deadline_preserves_queued_bytes_for_post_kill_drain() {
    let dir = tempfile::tempdir().unwrap();
    let mut runner = closing_writer(dir.path());
    // Directly exercise the bounded delivery phase with deterministic queued
    // chunks. A slow first callback cannot authorize a second past its deadline.
    let stream = runner.stream.as_mut().unwrap();
    stream.chunks = VecDeque::from([
        OutputChunk {
            stream: ProcessStream::Stdout,
            bytes: b"first".to_vec(),
        },
        OutputChunk {
            stream: ProcessStream::Stdout,
            bytes: b"second".to_vec(),
        },
    ]);
    stream.queued_bytes = 11;
    let mut callbacks = 0;
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut sink = |_: OutputChunk| {
        callbacks += 1;
        thread::sleep(Duration::from_millis(110));
        Ok(())
    };
    runner.deliver_stream(deadline, &mut Some(&mut sink));
    assert_eq!(callbacks, 1);
    let remaining = runner.take_stream_chunks();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining.front().unwrap().bytes, b"second");
    // No provider contract is inferred from this synthetic queue observation.
    drop(runner);
}
