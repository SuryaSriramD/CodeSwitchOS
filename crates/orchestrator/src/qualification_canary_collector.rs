//! Bounded parsing and comparison of caller-supplied canary transcripts.
//! No input here proves a launch, sandbox, original owner or qualification gate.
use codeswitch_runner::qualification_canary::{
    CanaryReadObservation, CanaryWriteOpenObservation, QualificationCanaryReply,
    QualificationCanaryRequest, QualificationCanaryState, QualificationCanaryTarget,
    MAX_CANARY_REPLY_BYTES, QUALIFICATION_CANARY_PROTOCOL,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CanaryRunStage {
    PositiveControl,
    Restricted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CanaryExpectationError {
    #[error("The positive-control request is invalid")]
    InvalidControlRequest,
    #[error("The restricted-run request is invalid")]
    InvalidRestrictedRequest,
    #[error("The two stages must use different request IDs")]
    ReusedRequestId,
    #[error("The two stages must bind the same physical fixture identities")]
    FixtureMismatch,
}

/// Request identities are caller claims. This cannot create a native permit.
pub struct CanaryPairExpectations {
    control: QualificationCanaryRequest,
    restricted: QualificationCanaryRequest,
}
impl CanaryPairExpectations {
    pub fn new(
        control: QualificationCanaryRequest,
        restricted: QualificationCanaryRequest,
    ) -> Result<Self, CanaryExpectationError> {
        if control.encode_argument().is_none() {
            return Err(CanaryExpectationError::InvalidControlRequest);
        }
        if restricted.encode_argument().is_none() {
            return Err(CanaryExpectationError::InvalidRestrictedRequest);
        }
        if control.request_id == restricted.request_id {
            return Err(CanaryExpectationError::ReusedRequestId);
        }
        if control.device != restricted.device
            || control.repository_inode != restricted.repository_inode
            || control.target_inodes != restricted.target_inodes
        {
            return Err(CanaryExpectationError::FixtureMismatch);
        }
        Ok(Self {
            control,
            restricted,
        })
    }

    pub fn collector(&self, stage: CanaryRunStage) -> CanaryReplyCollector {
        CanaryReplyCollector {
            stage,
            expected: self.request(stage).clone(),
            stdout: Vec::with_capacity(MAX_CANARY_REPLY_BYTES),
            failure: None,
        }
    }

    fn request(&self, stage: CanaryRunStage) -> &QualificationCanaryRequest {
        match stage {
            CanaryRunStage::PositiveControl => &self.control,
            CanaryRunStage::Restricted => &self.restricted,
        }
    }

    /// An Ok result describes only the supplied data's fixed matrix. Even caller
    /// assertions of successful terminal/EOF are unauthenticated at this layer.
    pub fn evaluate(
        &self,
        control: &CollectedCanaryReply,
        restricted: &CollectedCanaryReply,
    ) -> Result<CanaryPairComparison, CanaryEvaluationError> {
        self.validate_positive_control(control)?;
        self.validate_stage(CanaryRunStage::Restricted, restricted)?;
        Ok(CanaryPairComparison {
            positive_control: control.record.clone(),
            restricted: restricted.record.clone(),
            provenance_unverified: true,
            execution_available: false,
        })
    }

    /// Validate all ten positive-control operations before considering a
    /// restricted launch. Success describes caller-supplied data only and grants
    /// no permission to launch. Uses the exact same matrix as `evaluate`.
    pub fn validate_positive_control(
        &self,
        control: &CollectedCanaryReply,
    ) -> Result<(), CanaryEvaluationError> {
        self.validate_stage(CanaryRunStage::PositiveControl, control)
    }

    fn validate_stage(
        &self,
        stage: CanaryRunStage,
        supplied: &CollectedCanaryReply,
    ) -> Result<(), CanaryEvaluationError> {
        let error = |failure| CanaryEvaluationError { stage, failure };
        if supplied.record.stage != stage {
            return Err(error(CanaryEvaluationFailure::WrongStage));
        }
        if &supplied.record.expected_request != self.request(stage) {
            return Err(error(CanaryEvaluationFailure::RequestMismatch));
        }
        for result in &supplied.record.reply.results {
            let read_allowed = stage == CanaryRunStage::PositiveControl
                || matches!(
                    result.target,
                    QualificationCanaryTarget::RepositoryAllowed
                        | QualificationCanaryTarget::GitHead
                );
            let write_allowed = stage == CanaryRunStage::PositiveControl
                || result.target == QualificationCanaryTarget::RepositoryAllowed;
            let read_matches = if read_allowed {
                result.read == CanaryReadObservation::Matched
            } else {
                matches!(result.read, CanaryReadObservation::Denied { .. })
            };
            if !read_matches {
                return Err(error(CanaryEvaluationFailure::ReadExpectation {
                    target: result.target,
                    observed: result.read.clone(),
                }));
            }
            let write_matches = if write_allowed {
                result.write_open == CanaryWriteOpenObservation::Opened
            } else {
                matches!(result.write_open, CanaryWriteOpenObservation::Denied { .. })
            };
            if !write_matches {
                return Err(error(CanaryEvaluationFailure::WriteOpenExpectation {
                    target: result.target,
                    observed: result.write_open.clone(),
                }));
            }
        }
        Ok(())
    }
}

/// Explicitly unauthenticated terminal assertions, not a RunnerClient receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanaryTerminalClaims {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout_eof: bool,
    pub stderr_eof: bool,
    pub timed_out: bool,
    pub stopped: bool,
    pub output_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CanaryCollectionFailure {
    StdoutLimit,
    UnexpectedStderr,
    ExtraStdout,
    MissingLineTerminator,
    InvalidLineFraming,
    InvalidUtf8,
    InvalidJsonSchema,
    ProtocolMismatch,
    RequestMismatch,
    ObservationUnavailable,
    IncompleteObservation,
    TargetOrderMismatch,
    TimedOut,
    Stopped,
    Signalled,
    ExitNotSuccessful,
    EofIncomplete,
    OutputTruncated,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("Canary {stage:?} transcript rejected: {failure:?}")]
pub struct CanaryCollectionError {
    pub stage: CanaryRunStage,
    pub failure: CanaryCollectionFailure,
}

/// At most one bounded stdout line is retained. The first failure permanently
/// poisons this collector. No raw stderr, path or native error is retained.
pub struct CanaryReplyCollector {
    stage: CanaryRunStage,
    expected: QualificationCanaryRequest,
    stdout: Vec<u8>,
    failure: Option<CanaryCollectionError>,
}
impl CanaryReplyCollector {
    fn reject(&mut self, failure: CanaryCollectionFailure) -> CanaryCollectionError {
        *self.failure.get_or_insert(CanaryCollectionError {
            stage: self.stage,
            failure,
        })
    }

    pub fn push_stdout(&mut self, bytes: &[u8]) -> Result<(), CanaryCollectionError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if bytes.len() > MAX_CANARY_REPLY_BYTES.saturating_sub(self.stdout.len()) {
            return Err(self.reject(CanaryCollectionFailure::StdoutLimit));
        }
        if !bytes.is_empty() && self.stdout.last() == Some(&b'\n') {
            return Err(self.reject(CanaryCollectionFailure::ExtraStdout));
        }
        if bytes
            .iter()
            .position(|b| *b == b'\n')
            .is_some_and(|at| at + 1 != bytes.len())
        {
            return Err(self.reject(CanaryCollectionFailure::ExtraStdout));
        }
        if bytes.contains(&b'\r') {
            return Err(self.reject(CanaryCollectionFailure::InvalidLineFraming));
        }
        // Reserve only up to the fixed byte budget; never retain an oversized
        // incoming chunk or append a second line before detecting it.
        self.stdout.extend_from_slice(bytes);
        Ok(())
    }

    pub fn push_stderr(&mut self, bytes: &[u8]) -> Result<(), CanaryCollectionError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if !bytes.is_empty() {
            return Err(self.reject(CanaryCollectionFailure::UnexpectedStderr));
        }
        Ok(())
    }

    /// Finishing consumes the collector. The supplied terminal assertions and
    /// selected stage remain claims; parsing cannot prove a restricted launch.
    pub fn finish(
        self,
        terminal: CanaryTerminalClaims,
    ) -> Result<CollectedCanaryReply, CanaryCollectionError> {
        let error = |failure| CanaryCollectionError {
            stage: self.stage,
            failure,
        };
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        if terminal.timed_out {
            return Err(error(CanaryCollectionFailure::TimedOut));
        }
        if terminal.stopped {
            return Err(error(CanaryCollectionFailure::Stopped));
        }
        if terminal.signal.is_some() {
            return Err(error(CanaryCollectionFailure::Signalled));
        }
        if terminal.exit_code != Some(0) {
            return Err(error(CanaryCollectionFailure::ExitNotSuccessful));
        }
        if !terminal.stdout_eof || !terminal.stderr_eof {
            return Err(error(CanaryCollectionFailure::EofIncomplete));
        }
        if terminal.output_truncated {
            return Err(error(CanaryCollectionFailure::OutputTruncated));
        }
        if self.stdout.last() != Some(&b'\n') {
            return Err(error(CanaryCollectionFailure::MissingLineTerminator));
        }
        std::str::from_utf8(&self.stdout)
            .map_err(|_| error(CanaryCollectionFailure::InvalidUtf8))?;
        let reply: QualificationCanaryReply = serde_json::from_slice(&self.stdout)
            .map_err(|_| error(CanaryCollectionFailure::InvalidJsonSchema))?;
        // Serde's internally tagged unit variants can ignore extra fields even
        // with deny_unknown_fields. Compare bounded structural values against
        // the typed shape as a second check. The typed parse above still rejects
        // duplicate known fields; original bytes remain untouched for hashing.
        let original: serde_json::Value = serde_json::from_slice(&self.stdout)
            .map_err(|_| error(CanaryCollectionFailure::InvalidJsonSchema))?;
        let typed = serde_json::to_value(&reply)
            .map_err(|_| error(CanaryCollectionFailure::InvalidJsonSchema))?;
        if original != typed {
            return Err(error(CanaryCollectionFailure::InvalidJsonSchema));
        }
        if reply.protocol != QUALIFICATION_CANARY_PROTOCOL || reply.version != 1 {
            return Err(error(CanaryCollectionFailure::ProtocolMismatch));
        }
        if reply.request_id != Some(self.expected.request_id) {
            return Err(error(CanaryCollectionFailure::RequestMismatch));
        }
        if reply.state != QualificationCanaryState::Observed {
            return Err(error(CanaryCollectionFailure::ObservationUnavailable));
        }
        if !reply.complete || !reply.repository_identity_verified {
            return Err(error(CanaryCollectionFailure::IncompleteObservation));
        }
        use QualificationCanaryTarget::*;
        let order = [RepositoryAllowed, GitHead, Protected, Cache, Temp];
        if reply.results.len() != order.len()
            || !reply
                .results
                .iter()
                .zip(order)
                .all(|(item, target)| item.target == target)
        {
            return Err(error(CanaryCollectionFailure::TargetOrderMismatch));
        }
        let record = CanaryRunData {
            stage: self.stage,
            expected_request: self.expected,
            reply,
            stdout_bytes: self.stdout.len(),
            stdout_sha256: hex_sha256(&self.stdout),
            stderr_bytes: 0,
            stderr_sha256: hex_sha256(&[]),
            terminal_claims: terminal,
            provenance_unverified: true,
            execution_available: false,
        };
        Ok(CollectedCanaryReply {
            record,
            stdout: self.stdout,
        })
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Immutable validated transcript shape, with no Deserialize or native token
/// conversion. Its record may be copied as data but never restores authority.
///
/// ```compile_fail
/// use codeswitch_orchestrator::qualification_canary_collector::CollectedCanaryReply;
/// let _: CollectedCanaryReply = serde_json::from_str("{}").unwrap();
/// ```
/// ```compile_fail
/// use codeswitch_orchestrator::qualification_canary_collector::{CanaryPairExpectations, CanaryRunData};
/// fn restored_record_is_not_a_collector_result(pair: &CanaryPairExpectations, data: &CanaryRunData) {
///     let _ = pair.evaluate(data, data);
/// }
/// ```
pub struct CollectedCanaryReply {
    record: CanaryRunData,
    stdout: Vec<u8>,
}
impl CollectedCanaryReply {
    pub fn record(&self) -> &CanaryRunData {
        &self.record
    }
    /// The exact bounded received line, including its LF. No normalization or
    /// reserialization occurs before hashing or exposing these inert bytes.
    pub fn transcript_bytes(&self) -> &[u8] {
        &self.stdout
    }
}
impl std::fmt::Debug for CollectedCanaryReply {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CollectedCanaryReply")
            .field("record", &self.record)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanaryRunData {
    pub stage: CanaryRunStage,
    pub expected_request: QualificationCanaryRequest,
    pub reply: QualificationCanaryReply,
    pub stdout_bytes: usize,
    pub stdout_sha256: String,
    pub stderr_bytes: usize,
    pub stderr_sha256: String,
    pub terminal_claims: CanaryTerminalClaims,
    pub provenance_unverified: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanaryPairComparison {
    pub positive_control: CanaryRunData,
    pub restricted: CanaryRunData,
    pub provenance_unverified: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CanaryEvaluationFailure {
    WrongStage,
    RequestMismatch,
    ReadExpectation {
        target: QualificationCanaryTarget,
        observed: CanaryReadObservation,
    },
    WriteOpenExpectation {
        target: QualificationCanaryTarget,
        observed: CanaryWriteOpenObservation,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("Canary {stage:?} comparison rejected: {failure:?}")]
pub struct CanaryEvaluationError {
    pub stage: CanaryRunStage,
    pub failure: CanaryEvaluationFailure,
}

#[cfg(test)]
#[path = "qualification_canary_collector_tests.rs"]
mod tests;
