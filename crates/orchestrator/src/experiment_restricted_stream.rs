//! Private exact-byte input sequence. Control-channel acceptance is not a child
//! write: only the matching actual InputWritten receipt advances a chunk.
use super::*;
use crate::qualification_app_server_transcript::{
    AppServerTerminalClaims, AppServerTranscriptCollector, AppServerTranscriptPhase,
    CollectedAppServerTranscript, MAX_APP_SERVER_TRANSCRIPT_BYTES,
};

pub(super) const CHUNK_BYTES: usize = 16 * 1024;
pub(super) const MAX_CHUNKS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedInputChunk {
    pub frame: usize,
    pub offset: usize,
    pub length: usize,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedInputReceipt {
    pub chunk: usize,
    pub control_sequence: u64,
    pub event_sequence: u64,
    pub byte_count: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentRestrictedEofReceipt {
    pub control_sequence: u64,
    pub event_sequence: u64,
}

pub(super) fn chunks(
    frames: &[ExperimentExecutionFrame],
) -> Result<Vec<ExperimentRestrictedInputChunk>> {
    if frames.len() != 3 {
        return Err(invalid());
    }
    let mut result = Vec::new();
    for (frame, data) in frames.iter().enumerate() {
        let bytes = data.bytes.as_bytes();
        if bytes.is_empty()
            || bytes.len() > 4 * CHUNK_BYTES
            || bytes.last() != Some(&b'\n')
            || bytes_hash(bytes) != data.sha256
        {
            return Err(invalid());
        }
        for (part, bytes) in bytes.chunks(CHUNK_BYTES).enumerate() {
            result.push(ExperimentRestrictedInputChunk {
                frame,
                offset: part * CHUNK_BYTES,
                length: bytes.len(),
                sha256: bytes_hash(bytes),
            });
        }
    }
    if result.len() > MAX_CHUNKS {
        return Err(invalid());
    }
    Ok(result)
}

pub(super) enum Effect {
    Write { chunk: usize, bytes: Vec<u8> },
    Close,
}

pub(super) struct FixedStream {
    frames: Vec<ExperimentExecutionFrame>,
    chunks: Vec<ExperimentRestrictedInputChunk>,
    parser: Option<AppServerTranscriptCollector>,
    frame: usize,
    next_chunk: usize,
    /// Latches precede each actual API call. None means no call; Some(None)
    /// means an ambiguous attempted call, which can never be issued again.
    attempted: Vec<Option<Option<u64>>>,
    receipts: Vec<ExperimentRestrictedInputReceipt>,
    pending: Option<usize>,
    close: Option<Option<u64>>,
    eof: Option<ExperimentRestrictedEofReceipt>,
    early: Vec<u8>,
    raw: Vec<u8>,
    initialize_end: Option<usize>,
    failed: bool,
}
impl FixedStream {
    pub(super) fn new(b: &ExperimentExecutionBinding) -> Result<Self> {
        let pair = pair(b)?;
        let parser = AppServerTranscriptCollector::new(
            b.configuration
                .paths
                .configuration_root
                .join("provider-home")
                .to_str()
                .ok_or_else(invalid)?,
            &pair,
        )
        .map_err(|_| invalid())?;
        let chunks = chunks(&b.frames)?;
        Ok(Self {
            frames: b.frames.clone(),
            attempted: vec![None; chunks.len()],
            chunks,
            parser: Some(parser),
            frame: 0,
            next_chunk: 0,
            receipts: vec![],
            pending: None,
            close: None,
            eof: None,
            early: Vec::new(),
            raw: Vec::new(),
            initialize_end: None,
            failed: false,
        })
    }
    pub(super) fn attempted(&self) -> usize {
        self.attempted.iter().filter(|v| v.is_some()).count()
    }
    pub(super) fn receipts(&self) -> &[ExperimentRestrictedInputReceipt] {
        &self.receipts
    }
    pub(super) fn close_attempted(&self) -> bool {
        self.close.is_some()
    }
    pub(super) fn eof(&self) -> Option<&ExperimentRestrictedEofReceipt> {
        self.eof.as_ref()
    }
    pub(super) fn initialize_end(&self) -> Option<usize> {
        self.initialize_end
    }
    pub(super) fn raw(&self) -> &[u8] {
        &self.raw
    }
    pub(super) fn complete_inputs(&self) -> bool {
        !self.failed && self.receipts.len() == self.chunks.len() && self.eof.is_some()
    }
    pub(super) fn poison(&mut self) {
        self.failed = true;
    }
    fn error<T>(&mut self) -> Result<T> {
        self.failed = true;
        Err(invalid())
    }
    fn settle(&mut self) -> Result<()> {
        if self.failed {
            return Err(invalid());
        }
        if self.pending.is_some() {
            return Ok(());
        }
        let frame_complete = self
            .chunks
            .get(self.next_chunk)
            .is_none_or(|c| c.frame > self.frame);
        if !frame_complete {
            return Ok(());
        }
        let p = self.parser.as_mut().ok_or_else(invalid)?;
        if self.frame == 2 && p.phase() == AppServerTranscriptPhase::InitializeValidated {
            p.expect_command_response().map_err(|_| invalid())?;
        }
        if !self.early.is_empty() {
            p.push_stdout(&self.early).map_err(|_| invalid())?;
            self.early.clear();
        }
        if self.frame == 0 && p.phase() == AppServerTranscriptPhase::InitializeValidated {
            self.initialize_end = Some(self.raw.len());
            self.frame = 1;
        } else if self.frame == 1 {
            self.frame = 2;
        }
        Ok(())
    }
    /// Returns an already-latched operation. A failed/ambiguous actual call must
    /// poison the owner; this method can never return that operation twice.
    pub(super) fn next_effect(&mut self) -> Result<Option<Effect>> {
        if self.failed {
            return Err(invalid());
        }
        self.settle()?;
        if self.pending.is_some() || self.close.is_some() {
            return Ok(None);
        }
        if let Some(c) = self.chunks.get(self.next_chunk) {
            if c.frame == self.frame {
                let i = self.next_chunk;
                if self.attempted[i].is_some() {
                    return self.error();
                }
                let bytes =
                    self.frames[c.frame].bytes.as_bytes()[c.offset..c.offset + c.length].to_vec();
                self.attempted[i] = Some(None);
                self.pending = Some(i);
                return Ok(Some(Effect::Write { chunk: i, bytes }));
            }
        }
        if self.receipts.len() == self.chunks.len()
            && self
                .parser
                .as_ref()
                .is_some_and(|p| p.phase() == AppServerTranscriptPhase::Complete)
        {
            self.close = Some(None);
            return Ok(Some(Effect::Close));
        }
        Ok(None)
    }
    pub(super) fn sent(&mut self, chunk: usize, sequence: u64) -> Result<()> {
        if self.failed
            || self.pending != Some(chunk)
            || sequence == 0
            || self.attempted.get(chunk) != Some(&Some(None))
            || self
                .receipts
                .last()
                .is_some_and(|r| r.control_sequence >= sequence)
        {
            return self.error();
        }
        self.attempted[chunk] = Some(Some(sequence));
        Ok(())
    }
    pub(super) fn written(&mut self, sequence: u64, control: u64, count: u64) -> Result<()> {
        let i = self.pending.ok_or_else(invalid)?;
        if self.attempted[i] != Some(Some(control))
            || count != self.chunks[i].length as u64
            || i != self.receipts.len()
        {
            return self.error();
        }
        self.receipts.push(ExperimentRestrictedInputReceipt {
            chunk: i,
            control_sequence: control,
            event_sequence: sequence,
            byte_count: count,
        });
        self.pending = None;
        self.next_chunk += 1;
        if self.failed {
            Ok(())
        } else {
            self.settle()
        }
    }
    pub(super) fn close_sent(&mut self, sequence: u64) -> Result<()> {
        if self.failed
            || self.close != Some(None)
            || sequence == 0
            || self
                .receipts
                .last()
                .is_none_or(|r| r.control_sequence >= sequence)
        {
            return self.error();
        }
        self.close = Some(Some(sequence));
        Ok(())
    }
    pub(super) fn closed(&mut self, sequence: u64, control: u64) -> Result<()> {
        if self.close != Some(Some(control))
            || self.eof.is_some()
            || self.receipts.len() != self.chunks.len()
        {
            return self.error();
        }
        self.eof = Some(ExperimentRestrictedEofReceipt {
            control_sequence: control,
            event_sequence: sequence,
        });
        Ok(())
    }
    pub(super) fn stdout(&mut self, bytes: &[u8]) -> Result<()> {
        if self.failed {
            return Err(invalid());
        }
        if bytes.len() > MAX_APP_SERVER_TRANSCRIPT_BYTES.saturating_sub(self.raw.len())
            || self.frame == 1
            || self.close.is_some()
        {
            return self.error();
        }
        // A response cannot be used before the entire corresponding request was
        // at least issued. It may race its final actual InputWritten receipt.
        let last = self
            .chunks
            .iter()
            .rposition(|c| c.frame == self.frame)
            .ok_or_else(invalid)?;
        if self.attempted[last].is_none() {
            return self.error();
        }
        self.raw.extend_from_slice(bytes);
        self.early.extend_from_slice(bytes);
        self.settle()
    }
    pub(super) fn finish(
        &mut self,
        claims: AppServerTerminalClaims,
    ) -> Result<CollectedAppServerTranscript> {
        if !self.complete_inputs() || !self.early.is_empty() {
            return Err(invalid());
        }
        self.parser
            .take()
            .ok_or_else(invalid)?
            .finish(claims)
            .map_err(|_| invalid())
    }
}
