//! Native byte-capture facts only. Counts/digests preserve provenance while raw
//! transport content is explicitly omitted. None of these facts means that a
//! model task succeeded, a command was independently checked, or a writer ended.
use super::*;
use crate::ordinary_history::{NativeOrdinaryOutputBatch, OrdinaryStartupCleanup};
use codeswitch_providers::runner::ProcessStream;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTransportStream {
    pub bytes: u64,
    pub chunks: u64,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NativeTransportCleanup {
    Pending,
    Drained {
        stream_complete: bool,
        capture_complete: bool,
        cancelled: bool,
        timed_out: bool,
    },
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTransportObservation {
    pub format: u32,
    pub batch_sequence: u64,
    pub batch_digest: String,
    pub stdout: NativeTransportStream,
    pub stderr: NativeTransportStream,
    pub exit_observed: bool,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub cleanup: NativeTransportCleanup,
}
impl NativeTransportObservation {
    pub(crate) fn capture(batch: &NativeOrdinaryOutputBatch) -> Result<Self> {
        let output = batch.output();
        let mut streams = [(0u64, 0u64, Sha256::new()), (0u64, 0u64, Sha256::new())];
        let mut ordered = Sha256::new();
        ordered.update(b"CodeSwitchOS/native-output-batch/v1\0");
        ordered.update(serde_json::to_vec(batch.original()).map_err(persist)?);
        ordered.update(batch.sequence().to_be_bytes());
        for chunk in &output.chunks {
            let index = match chunk.stream {
                ProcessStream::Stdout => 0,
                ProcessStream::Stderr => 1,
            };
            let n = u64::try_from(chunk.bytes.len()).map_err(persist)?;
            streams[index].0 = streams[index].0.checked_add(n).ok_or_else(exhausted)?;
            streams[index].1 = streams[index].1.checked_add(1).ok_or_else(exhausted)?;
            streams[index].2.update(&chunk.bytes);
            ordered.update([index as u8]);
            ordered.update(n.to_be_bytes());
            ordered.update(&chunk.bytes);
        }
        let exit_code = output
            .exit_status
            .and_then(|v| v.code())
            .filter(|v| *v >= 0);
        #[cfg(unix)]
        let exit_signal = {
            use std::os::unix::process::ExitStatusExt;
            output
                .exit_status
                .and_then(|v| v.signal())
                .filter(|v| *v > 0)
        };
        #[cfg(not(unix))]
        let exit_signal = None;
        let cleanup = match output.cleanup {
            OrdinaryStartupCleanup::Pending => NativeTransportCleanup::Pending,
            OrdinaryStartupCleanup::Failed => NativeTransportCleanup::Failed,
            OrdinaryStartupCleanup::Drained {
                stream_complete,
                capture_complete,
                cancelled,
                timed_out,
            } => NativeTransportCleanup::Drained {
                stream_complete,
                capture_complete,
                cancelled,
                timed_out,
            },
        };
        ordered.update(
            serde_json::to_vec(&(
                output.exit_status.is_some(),
                exit_code,
                exit_signal,
                &cleanup,
            ))
            .map_err(persist)?,
        );
        let [(out_bytes, out_chunks, out_digest), (err_bytes, err_chunks, err_digest)] = streams;
        let value = Self {
            format: 1,
            batch_sequence: batch.sequence(),
            batch_digest: format!("{:x}", ordered.finalize()),
            stdout: NativeTransportStream {
                bytes: out_bytes,
                chunks: out_chunks,
                digest: format!("{:x}", out_digest.finalize()),
            },
            stderr: NativeTransportStream {
                bytes: err_bytes,
                chunks: err_chunks,
                digest: format!("{:x}", err_digest.finalize()),
            },
            exit_observed: output.exit_status.is_some(),
            exit_code,
            exit_signal,
            cleanup,
        };
        value.validate()?;
        Ok(value)
    }
    pub(crate) fn validate(&self) -> Result<()> {
        fn hash(v: &str) -> bool {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }
        if self.format != 1
            || self.batch_sequence == 0
            || ![&self.batch_digest, &self.stdout.digest, &self.stderr.digest]
                .into_iter()
                .all(|v| hash(v))
            || self
                .stdout
                .bytes
                .checked_add(self.stderr.bytes)
                .is_none_or(|v| v > 2 * 1024 * 1024)
            || self
                .stdout
                .chunks
                .checked_add(self.stderr.chunks)
                .is_none_or(|v| v > 65536)
            || (self.stdout.bytes > 0 && self.stdout.chunks == 0)
            || (self.stderr.bytes > 0 && self.stderr.chunks == 0)
            || self.exit_code.is_some_and(|v| v < 0)
            || self.exit_signal.is_some_and(|v| v <= 0)
            || (self.exit_code.is_some() && self.exit_signal.is_some())
            || (!self.exit_observed && (self.exit_code.is_some() || self.exit_signal.is_some()))
        {
            return Err(invalid("Native transport metadata is inconsistent."));
        }
        Ok(())
    }
}
impl CoordinatorService {
    /// The sole format-2 append path requires genuine retained native bytes and
    /// compares their exact fixed observation. The public evidence API refuses
    /// this variant even if its JSON has a plausible shape.
    pub(crate) fn append_native_transport_evidence(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        blobs: &BlobStore,
        batch: &NativeOrdinaryOutputBatch,
        request: &AppendChatEvidence,
    ) -> Result<ChatEvidenceReceipt> {
        let original = batch.original();
        if request.identity.project_id != original.project_id
            || request.identity.conversation_id != original.conversation_id
            || request.identity.turn_id != original.turn_id
            || request.identity.originating_request_id != original.request_id
            || request.observations.len() != 1
            || !matches!(&request.observations[0].data,ChatEvidenceData::NativeTransportBatch{observation} if observation==&NativeTransportObservation::capture(batch)?)
            || !matches!(
                &request.observations[0].raw,
                RawChatEvidenceInput::Omitted { .. }
            )
        {
            return Err(invalid(
                "Native output differs from the original retained batch.",
            ));
        }
        self.append_chat_evidence_with_dispatch(gate, session, blobs, request, None, true)
    }
}
