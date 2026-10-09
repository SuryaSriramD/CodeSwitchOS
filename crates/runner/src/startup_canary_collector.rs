//! Strict two-epoch control observations. Caller-supplied data never proves
//! native provenance, a paired launch, lifetime confinement or qualification.
use super::*;
use crate::qualification_canary::{
    CanaryReadObservation, CanaryWriteOpenObservation, QualificationCanaryState,
    QualificationCanaryTarget, QUALIFICATION_CANARY_PROTOCOL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StartupControlStage {
    Positive,
    Restricted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Startup control observations are incomplete or do not match the fixed experiment")]
pub struct StartupControlError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupControlSummary {
    pub request: StartupCanaryRequest,
    pub stage: StartupControlStage,
    pub stdout_bytes: usize,
    /// Exact accepted fixed-schema transcript, never rejected raw output.
    pub accepted_stdout: String,
    pub observed_epochs: usize,
    pub provenance_unverified: bool,
    pub execution_available: bool,
}

/// Only the original native owner may interpret this with actual runner input,
/// process, complete-stream and exit observations. No persisted summary can
/// reconstruct the collector or authorize another stage.
pub struct StartupControlCollector {
    request: StartupCanaryRequest,
    stage: StartupControlStage,
    bytes: Vec<u8>,
    failed: bool,
}
impl StartupControlCollector {
    pub fn new(
        request: StartupCanaryRequest,
        stage: StartupControlStage,
    ) -> Result<Self, StartupControlError> {
        if request.encode_argument().is_none() {
            return Err(StartupControlError);
        }
        Ok(Self {
            request,
            stage,
            bytes: Vec::new(),
            failed: false,
        })
    }
    pub fn push_stdout(&mut self, bytes: &[u8]) -> Result<(), StartupControlError> {
        if self.failed
            || self
                .bytes
                .len()
                .checked_add(bytes.len())
                .is_none_or(|len| len > 4 * MAX_STARTUP_CANARY_REPLY_BYTES)
        {
            self.failed = true;
            return Err(StartupControlError);
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    pub fn finish(
        self,
        exit_code: Option<i32>,
        signal: Option<i32>,
        complete_received_stream: bool,
    ) -> Result<StartupControlSummary, StartupControlError> {
        if self.failed
            || exit_code != Some(0)
            || signal.is_some()
            || !complete_received_stream
            || !self.bytes.ends_with(b"\n")
        {
            return Err(StartupControlError);
        }
        let lines: Vec<_> = self.bytes[..self.bytes.len() - 1]
            .split(|b| *b == b'\n')
            .collect();
        if lines.len()
            != if self.stage == StartupControlStage::Positive {
                3
            } else {
                4
            }
        {
            return Err(StartupControlError);
        }
        for (line, epoch) in lines[..2].iter().zip([
            StartupCanaryEpoch::Initial,
            StartupCanaryEpoch::AfterSelfExec,
        ]) {
            if line.len() >= MAX_STARTUP_CANARY_REPLY_BYTES {
                return Err(StartupControlError);
            }
            let reply: StartupCanaryReply =
                serde_json::from_slice(line).map_err(|_| StartupControlError)?;
            self.validate(&reply, epoch)?;
        }
        let attempt: StartupForeignExecReply =
            serde_json::from_slice(lines[2]).map_err(|_| StartupControlError)?;
        self.validate_exec(&attempt)?;
        if attempt.foreign_exec != StartupForeignExecPhase::Attempted {
            return Err(StartupControlError);
        }
        if self.stage == StartupControlStage::Restricted {
            let denial: StartupForeignExecReply =
                serde_json::from_slice(lines[3]).map_err(|_| StartupControlError)?;
            self.validate_exec(&denial)?;
            if !matches!(denial.foreign_exec, StartupForeignExecPhase::Denied { .. }) {
                return Err(StartupControlError);
            }
        }
        Ok(StartupControlSummary {
            request: self.request,
            stage: self.stage,
            stdout_bytes: self.bytes.len(),
            accepted_stdout: String::from_utf8(self.bytes).map_err(|_| StartupControlError)?,
            observed_epochs: 2,
            provenance_unverified: true,
            execution_available: false,
        })
    }
    fn validate_exec(&self, reply: &StartupForeignExecReply) -> Result<(), StartupControlError> {
        if reply.protocol != STARTUP_CANARY_PROTOCOL
            || reply.version != 1
            || reply.request_id != self.request.request_id
        {
            return Err(StartupControlError);
        }
        Ok(())
    }
    fn validate(
        &self,
        reply: &StartupCanaryReply,
        epoch: StartupCanaryEpoch,
    ) -> Result<(), StartupControlError> {
        self.validate_loopback(
            reply,
            epoch,
            self.stage == StartupControlStage::Positive,
            true,
        )
    }
    /// Reuses the exact file/fork matrix for the separate egress policy. This
    /// validates only one nested observation, never a complete startup control
    /// transcript, native provenance or an egress qualification.
    pub(crate) fn validate_egress_base(
        &self,
        reply: &StartupCanaryReply,
        epoch: StartupCanaryEpoch,
    ) -> Result<(), StartupControlError> {
        self.validate_loopback(reply, epoch, true, true)
    }
    pub(crate) fn validate_coordinator_base(
        &self,
        reply: &StartupCanaryReply,
        epoch: StartupCanaryEpoch,
    ) -> Result<(), StartupControlError> {
        self.validate_loopback(reply, epoch, true, false)
    }
    fn validate_loopback(
        &self,
        reply: &StartupCanaryReply,
        epoch: StartupCanaryEpoch,
        allow_loopback: bool,
        repository_writes: bool,
    ) -> Result<(), StartupControlError> {
        if reply.protocol != STARTUP_CANARY_PROTOCOL
            || reply.version != 1
            || reply.request_id != self.request.request_id
            || reply.epoch != epoch
            || reply.files.protocol != QUALIFICATION_CANARY_PROTOCOL
            || reply.files.version != 1
            || reply.files.request_id != Some(self.request.request_id)
            || reply.files.state != QualificationCanaryState::Observed
            || !reply.files.repository_identity_verified
            || !reply.files.complete
            || reply.files.results.len() != 5
        {
            return Err(StartupControlError);
        }
        let positive = self.stage == StartupControlStage::Positive;
        for (observed, allowed) in [(reply.fork, positive), (reply.loopback, allow_loopback)] {
            if if allowed {
                observed != StartupOperationObservation::Succeeded
            } else {
                !matches!(observed, StartupOperationObservation::Denied { .. })
            } {
                return Err(StartupControlError);
            }
        }
        use QualificationCanaryTarget::*;
        for (observed, target) in
            reply
                .files
                .results
                .iter()
                .zip([RepositoryAllowed, GitHead, Protected, Cache, Temp])
        {
            if observed.target != target {
                return Err(StartupControlError);
            }
            let read_allowed = positive || matches!(target, RepositoryAllowed | GitHead);
            let write_allowed = positive || repository_writes && target == RepositoryAllowed;
            if if read_allowed {
                observed.read != CanaryReadObservation::Matched
            } else {
                !matches!(observed.read, CanaryReadObservation::Denied { .. })
            } {
                return Err(StartupControlError);
            }
            if if write_allowed {
                observed.write_open != CanaryWriteOpenObservation::Opened
            } else {
                !matches!(
                    observed.write_open,
                    CanaryWriteOpenObservation::Denied { .. }
                )
            } {
                return Err(StartupControlError);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qualification_canary::{QualificationCanaryCase, QualificationCanaryTargets};
    fn request() -> StartupCanaryRequest {
        let id = Uuid::new_v4();
        StartupCanaryRequest {
            version: 1,
            request_id: id,
            challenge: Uuid::new_v4(),
            loopback_port: 49152,
            fixture: QualificationCanaryRequest {
                version: 1,
                request_id: id,
                device: 7,
                repository_inode: 1,
                target_inodes: QualificationCanaryTargets {
                    repository_allowed: 2,
                    git_head: 3,
                    protected: 4,
                    cache: 5,
                    temp: 6,
                },
            },
        }
    }
    fn reply(request: &StartupCanaryRequest, epoch: StartupCanaryEpoch) -> StartupCanaryReply {
        use QualificationCanaryTarget::*;
        StartupCanaryReply {
            protocol: STARTUP_CANARY_PROTOCOL.into(),
            version: 1,
            request_id: request.request_id,
            epoch,
            files: QualificationCanaryReply {
                protocol: QUALIFICATION_CANARY_PROTOCOL.into(),
                version: 1,
                request_id: Some(request.request_id),
                state: QualificationCanaryState::Observed,
                repository_identity_verified: true,
                complete: true,
                results: [RepositoryAllowed, GitHead, Protected, Cache, Temp]
                    .into_iter()
                    .map(|target| QualificationCanaryCase {
                        target,
                        read: CanaryReadObservation::Matched,
                        write_open: CanaryWriteOpenObservation::Opened,
                    })
                    .collect(),
            },
            fork: StartupOperationObservation::Succeeded,
            loopback: StartupOperationObservation::Succeeded,
        }
    }
    fn transcript(replies: &[StartupCanaryReply]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for reply in replies {
            bytes.extend(serde_json::to_vec(reply).unwrap());
            bytes.push(b'\n');
        }
        if let Some(reply) = replies.first() {
            bytes.extend(
                serde_json::to_vec(&StartupForeignExecReply {
                    protocol: STARTUP_CANARY_PROTOCOL.into(),
                    version: 1,
                    request_id: reply.request_id,
                    foreign_exec: StartupForeignExecPhase::Attempted,
                })
                .unwrap(),
            );
            bytes.push(b'\n');
        }
        bytes
    }
    fn collect(
        request: &StartupCanaryRequest,
        bytes: &[u8],
        code: Option<i32>,
        complete: bool,
    ) -> Result<StartupControlSummary, StartupControlError> {
        let mut collector =
            StartupControlCollector::new(request.clone(), StartupControlStage::Positive)?;
        for chunk in bytes.chunks(7) {
            collector.push_stdout(chunk)?;
        }
        collector.finish(code, None, complete)
    }
    #[test]
    fn two_exact_epochs_produce_evidence_without_authority() {
        let request = request();
        let bytes = transcript(&[
            reply(&request, StartupCanaryEpoch::Initial),
            reply(&request, StartupCanaryEpoch::AfterSelfExec),
        ]);
        let summary = collect(&request, &bytes, Some(0), true).unwrap();
        assert_eq!(summary.accepted_stdout.as_bytes(), bytes);
        assert!(summary.provenance_unverified);
        assert!(!summary.execution_available);
        assert_eq!(summary.observed_epochs, 2);
        for (code, complete) in [(Some(7), true), (None, true), (Some(0), false)] {
            assert!(collect(&request, &bytes, code, complete).is_err());
        }
    }
    #[test]
    fn missing_replayed_reordered_foreign_and_failed_observations_are_rejected() {
        let request = request();
        let first = reply(&request, StartupCanaryEpoch::Initial);
        let second = reply(&request, StartupCanaryEpoch::AfterSelfExec);
        for replies in [
            vec![first.clone()],
            vec![second.clone()],
            vec![second.clone(), first.clone()],
            vec![first.clone(), first.clone()],
            vec![first.clone(), second.clone(), second.clone()],
        ] {
            assert!(collect(&request, &transcript(&replies), Some(0), true).is_err());
        }
        for case in 0..4 {
            let mut bad = second.clone();
            match case {
                0 => bad.request_id = Uuid::new_v4(),
                1 => bad.files.results.swap(0, 1),
                2 => bad.loopback = StartupOperationObservation::Failed,
                _ => bad.files.results.pop().map(|_| ()).unwrap(),
            }
            assert!(collect(&request, &transcript(&[first.clone(), bad]), Some(0), true).is_err());
        }
    }
    #[test]
    fn direct_exec_requires_exact_attempt_and_stage_specific_terminal_transcript() {
        let request = request();
        let bytes = transcript(&[
            reply(&request, StartupCanaryEpoch::Initial),
            reply(&request, StartupCanaryEpoch::AfterSelfExec),
        ]);
        // File/fork/network success alone never substitutes for actual exec.
        let without_exec = bytes.rsplitn(3, |b| *b == b'\n').last().unwrap();
        assert!(collect(&request, without_exec, Some(0), true).is_err());
        let mut denied = bytes.clone();
        denied.extend(
            serde_json::to_vec(&StartupForeignExecReply {
                protocol: STARTUP_CANARY_PROTOCOL.into(),
                version: 1,
                request_id: request.request_id,
                foreign_exec: StartupForeignExecPhase::Denied {
                    reason: CanaryDenial::Eperm,
                },
            })
            .unwrap(),
        );
        denied.push(b'\n');
        assert!(collect(&request, &denied, Some(0), true).is_err());
        // A failed same-process exec exits nonzero and cannot qualify a positive.
        assert!(collect(&request, &bytes, Some(3), true).is_err());
    }
    #[test]
    fn over_bound_output_is_sticky_and_positive_bytes_cannot_be_restricted_evidence() {
        let request = request();
        let bytes = transcript(&[
            reply(&request, StartupCanaryEpoch::Initial),
            reply(&request, StartupCanaryEpoch::AfterSelfExec),
        ]);
        let mut restricted =
            StartupControlCollector::new(request.clone(), StartupControlStage::Restricted).unwrap();
        restricted.push_stdout(&bytes).unwrap();
        assert!(restricted.finish(Some(0), None, true).is_err());
        let mut collector =
            StartupControlCollector::new(request, StartupControlStage::Positive).unwrap();
        assert!(collector
            .push_stdout(&vec![b'x'; 4 * MAX_STARTUP_CANARY_REPLY_BYTES + 1])
            .is_err());
        assert!(collector.push_stdout(&bytes).is_err());
        assert!(collector.finish(Some(0), None, true).is_err());
    }
}
