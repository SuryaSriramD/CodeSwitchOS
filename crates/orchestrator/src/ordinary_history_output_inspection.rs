//! Read-only facts about one held batch. The report is never accepted by a
//! publication, parser, process, ACK, or resource-release operation.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeOrdinaryOutputInspection {
    pub original: RequestIdentity,
    pub batch_sequence: u64,
    pub examined_frames: u64,
    pub expected_children: u64,
    pub authenticated_children: u64,
    pub unverified_children: u64,
    /// None means later framing was not examined after an unsupported action.
    pub partial_stdout_bytes: Option<usize>,
    pub stderr_bytes: usize,
    /// Later stdout has not been examined when an unsupported action is found.
    pub unresolved_frame: Option<u64>,
    /// Transport observations remain independent of child receipt observations.
    pub transport: OrdinaryStartupCleanup,
    pub exit_code: Option<i32>,
}

pub(super) fn inspect(
    batch: &NativeOrdinaryOutputBatch,
    session: &str,
    selected: &[(u64, u64, Uuid)],
) -> Result<NativeOrdinaryOutputInspection> {
    ensure(selected.len() <= 16 && batch.retained_bytes() <= 2 * RESERVE)?;
    for (i, selected_child) in selected.iter().enumerate() {
        ensure(!selected[..i].iter().any(|v| {
            (v.0, v.1) == (selected_child.0, selected_child.1) || v.2 == selected_child.2
        }))?;
    }
    let stderr_bytes = batch
        .output()
        .chunks
        .iter()
        .filter(|chunk| chunk.stream == ProcessStream::Stderr)
        .try_fold(0usize, |n, chunk| n.checked_add(chunk.bytes.len()))
        .ok_or_else(|| invalid(INVALID))?;
    let mut report = NativeOrdinaryOutputInspection {
        original: batch.original().clone(),
        batch_sequence: batch.sequence(),
        examined_frames: 0,
        expected_children: 0,
        authenticated_children: 0,
        unverified_children: 0,
        partial_stdout_bytes: None,
        stderr_bytes,
        unresolved_frame: None,
        transport: batch.output().cleanup,
        exit_code: batch.output().exit_status.and_then(|status| status.code()),
    };
    let mut decoder = JsonLineDecoder::default();
    let mut turn = None;
    'chunks: for chunk in &batch.output().chunks {
        if chunk.stream != ProcessStream::Stdout {
            continue;
        }
        for slice in chunk.bytes.chunks(8192) {
            ensure(
                decoder
                    .retained_bytes()
                    .checked_add(8192 * 64)
                    .is_some_and(|n| n <= RESERVE),
            )?;
            let frames = decoder.push(slice).map_err(persist)?;
            ensure(decoder.pending_bytes() <= 256 * 1024)?;
            let held = frames
                .capacity()
                .checked_mul(std::mem::size_of::<Vec<u8>>())
                .and_then(|n| n.checked_add(decoder.retained_bytes()))
                .and_then(|n| {
                    frames
                        .iter()
                        .try_fold(n, |n, f| n.checked_add(f.capacity()))
                })
                .ok_or_else(|| invalid(INVALID))?;
            for bytes in &frames {
                ensure(bytes.len() <= 256 * 1024 && report.examined_frames < 65536)?;
                let value = budget::parse(bytes, held).map_err(|e| invalid(&e))?;
                ensure(value.is_object())?;
                let (count, unresolved) =
                    inspect_frame(&value, session, &mut turn).map_err(|e| invalid(&e))?;
                report.examined_frames += 1;
                report.expected_children = report
                    .expected_children
                    .checked_add(count)
                    .ok_or_else(|| invalid(INVALID))?;
                for &(frame, effect, original) in selected {
                    if frame == report.examined_frames {
                        ensure(effect < count)?;
                        ensure(source_uuid(batch, frame, effect, bytes)? == original)?;
                        report.authenticated_children += 1;
                    }
                }
                if unresolved {
                    report.unresolved_frame = Some(report.examined_frames);
                    break 'chunks;
                }
            }
        }
    }
    // A selected child beyond a blocked/missing frame cannot be reported as
    // inspected merely because its receipt was authenticated independently.
    ensure(report.authenticated_children == selected.len() as u64)?;
    report.unverified_children = report
        .expected_children
        .checked_sub(report.authenticated_children)
        .ok_or_else(|| invalid(INVALID))?;
    // On an unsupported frame the remainder is unexamined, including framing;
    // only an exhausted scan can describe a trailing partial frame.
    if report.unresolved_frame.is_none() {
        report.partial_stdout_bytes = Some(decoder.pending_bytes());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Parser-only fixtures. No actual process, qualification, Store, archive
    // receipts, or release capability is created by this synthetic allocation.
    fn batch(stdout: &[u8], stderr: &[u8]) -> NativeOrdinaryOutputBatch {
        let original = RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "ab".repeat(32),
        };
        let chunks = [
            OutputChunk {
                stream: ProcessStream::Stdout,
                bytes: stdout.to_vec(),
            },
            OutputChunk {
                stream: ProcessStream::Stderr,
                bytes: stderr.to_vec(),
            },
        ]
        .into_iter()
        .collect();
        NativeOrdinaryOutputBatch {
            retained: Arc::new(RetainedOutput {
                control: NativeOrdinarySendControl::new(original.clone(), ArchiveProvider::Codex),
                original,
                core: (Uuid::new_v4(), 1),
                sequence: 1,
                output: OrdinaryStartupOutput {
                    chunks,
                    exit_status: None,
                    cleanup: OrdinaryStartupCleanup::Pending,
                },
                bytes: stdout.len() + stderr.len() + 1024,
            }),
        }
    }
    const START: &[u8] = b"{\"id\":4,\"result\":{\"turn\":{\"id\":\"turn\"}}}\n";
    #[test]
    fn incomplete_frame_and_stderr_remain_explicit_observations() {
        let mut bytes = START.to_vec();
        bytes.extend_from_slice(b"{\"method\":\"unfinished");
        let batch = batch(&bytes, b"native stderr");
        let report = inspect(&batch, "session", &[]).unwrap();
        assert_eq!(report.examined_frames, 1);
        assert_eq!(report.unverified_children, 1);
        assert_eq!(report.partial_stdout_bytes, Some(bytes.len() - START.len()));
        assert_eq!(report.stderr_bytes, b"native stderr".len());
        assert_eq!(report.transport, OrdinaryStartupCleanup::Pending);
    }
    #[test]
    fn unsupported_action_stops_before_the_unexamined_tail() {
        let mut bytes = START.to_vec();
        bytes.extend_from_slice(b"{\"method\":\"item/tool/call\",\"id\":77,\"params\":{\"threadId\":\"session\",\"turnId\":\"turn\"}}\nmalformed trailing output\n");
        let batch = batch(&bytes, b"");
        let report = inspect(&batch, "session", &[]).unwrap();
        assert_eq!(report.unresolved_frame, Some(2));
        assert_eq!(report.partial_stdout_bytes, None);
        assert_eq!(report.unverified_children, 2);
        assert!(inspect(&batch, "session", &[(3, 0, Uuid::new_v4())]).is_err());
    }
    #[test]
    fn malformed_complete_frames_and_decoder_amplification_are_refused() {
        assert!(inspect(&batch(b"not JSON\n", b""), "session", &[]).is_err());
        let bytes = format!("{{\"array\":[{}]}}\n", vec!["0"; 5000].join(","));
        assert!(inspect(&batch(bytes.as_bytes(), b""), "session", &[]).is_err());
    }
    #[test]
    fn selected_child_identity_cannot_be_counted_twice_or_crossed() {
        let batch = batch(START, b"");
        let original = source_uuid(&batch, 1, 0, &START[..START.len() - 1]).unwrap();
        assert!(inspect(&batch, "session", &[(1, 0, original), (1, 0, original)]).is_err());
        assert!(inspect(&batch, "session", &[(1, 1, original)]).is_err());
        assert!(inspect(&batch, "session", &[(1, 0, Uuid::new_v4())]).is_err());
        assert!(inspect(&batch, "session", &vec![(1, 0, original); 17]).is_err());
    }
    #[test]
    fn partial_frames_use_the_same_exact_limit_as_complete_frames() {
        let limit = 256 * 1024;
        let exact = batch(&vec![b'a'; limit], b"");
        assert_eq!(
            inspect(&exact, "session", &[])
                .unwrap()
                .partial_stdout_bytes,
            Some(limit)
        );
        let oversized = batch(&vec![b'a'; limit + 1], b"");
        assert!(inspect(&oversized, "session", &[]).is_err());
    }
}
