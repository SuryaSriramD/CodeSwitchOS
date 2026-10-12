//! Versioned protocol for a private inherited pipe. These are core-only types,
//! never a renderer/provider command endpoint or proof of durable admission.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use thiserror::Error;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 3;
/// Purpose-specific addition. Existing action launches retain v3 byte shapes.
pub const RUNTIME_PROBE_PROTOCOL_VERSION: u32 = 4;
/// Experiment correlation only. This version does not authorize a launch,
/// qualify a runtime or permit reuse of an experiment's retained resources.
pub const QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION: u32 = 5;
/// Release-download DNS correlation, never inference/project-writer authority.
pub const RELEASE_DOWNLOAD_PROTOCOL_VERSION: u32 = 6;
/// Fixed release signature/metadata checks; never candidate execution.
pub const RELEASE_PREPARATION_PROTOCOL_VERSION: u32 = 7;
/// Fixed verification of a captured previous bundle; never installation.
pub const RELEASE_PRESERVATION_PROTOCOL_VERSION: u32 = 8;
/// Fixed installed-release verification; never artifact, inference or install authority.
pub const RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION: u32 = 9;
/// Restricted reviewer correlation; qualification and spending remain native.
pub const LEARNING_REVIEW_PROTOCOL_VERSION: u32 = 10;
/// Fixed external endpoint resolution, never beta, transport or tool authority.
pub const EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION: u32 = 11;
pub const MAX_CONTROL_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_RESULT_FRAME_BYTES: usize = 128 * 1024;
pub const MAX_CAPTURE_BYTES: usize = 64 * 1024;
pub const MAX_IO_CHUNK_BYTES: usize = 16 * 1024;
pub const MAX_PENDING_INPUT_BYTES: usize = 128 * 1024;
pub const MAX_PENDING_INPUT_FRAMES: usize = 32;
pub const MAX_PENDING_RESULT_BYTES: usize = 1024 * 1024;
pub const MAX_PENDING_RESULT_FRAMES: usize = 256;

/// Correlation only. A supervisor scope never proves restricted tools or
/// grants a project writer; admission and containment belong to the core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum RunnerScope {
    LearningReview {
        #[serde(rename = "projectId")]
        project_id: Uuid,
        #[serde(rename = "jobId")]
        job_id: Uuid,
        #[serde(rename = "attemptId")]
        attempt_id: Uuid,
    },
    ExternalConnectionDns {
        #[serde(rename = "projectId")]
        project_id: Uuid,
        #[serde(rename = "sessionId")]
        session_id: Uuid,
        #[serde(rename = "setupId")]
        setup_id: Uuid,
        #[serde(rename = "approvalId")]
        approval_id: Uuid,
        #[serde(rename = "configurationDigest")]
        configuration_digest: [u8; 32],
        endpoint: ExternalDnsEndpoint,
    },
    ReleaseInstalledIdentity {
        #[serde(rename = "requestId")]
        request_id: Uuid,
        #[serde(rename = "sourceDigest")]
        source_digest: [u8; 32],
        #[serde(rename = "identityDigest")]
        identity_digest: [u8; 32],
        step: u8,
    },
    ReleasePreservation {
        #[serde(rename = "requestId")]
        request_id: Uuid,
        #[serde(rename = "manifestDigest")]
        manifest_digest: [u8; 32],
        #[serde(rename = "sourceDigest")]
        source_digest: [u8; 32],
        step: u8,
    },
    ReleasePreparation {
        #[serde(rename = "requestId")]
        request_id: Uuid,
        #[serde(rename = "manifestDigest")]
        manifest_digest: [u8; 32],
        step: u8,
    },
    ReleaseDownload {
        #[serde(rename = "requestId")]
        request_id: Uuid,
        #[serde(rename = "manifestDigest")]
        manifest_digest: [u8; 32],
        hop: u8,
    },
    ProjectWriter {
        generation: u64,
    },
    Supervisor {
        generation: u64,
    },
    RuntimeProbe {
        #[serde(rename = "probeId")]
        probe_id: Uuid,
        purpose: RuntimeProbePurpose,
    },
    QualificationExperiment {
        #[serde(rename = "experimentId")]
        experiment_id: Uuid,
        #[serde(rename = "attemptId")]
        attempt_id: Uuid,
        stage: QualificationExperimentStage,
    },
}
/// Fixed native service targets. No renderer hostname, port or URL is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalDnsEndpoint {
    Mcp,
    GitHubApi,
}
impl ExternalDnsEndpoint {
    pub const fn host(self) -> &'static str {
        match self {
            Self::Mcp => "api.githubcopilot.com",
            Self::GitHubApi => "api.github.com",
        }
    }
    pub const fn argument(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::GitHubApi => "github-api",
        }
    }
    pub fn parse(value: &std::ffi::OsStr) -> Option<Self> {
        match value.to_str()? {
            "mcp" => Some(Self::Mcp),
            "github-api" => Some(Self::GitHubApi),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeProbePurpose {
    CodexAccountConfigurationV1,
}

/// Fixed correlation labels, not proof that a positive control passed or a
/// restricted process was contained. A trusted core owner must separately bind
/// the experiment reservation, stage, exact native inputs and execution policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "String")]
pub enum QualificationExperimentStage {
    PositiveControl,
    Restricted,
    StartupPositive,
    StartupRestricted,
    StartupMetadata,
}
impl TryFrom<String> for QualificationExperimentStage {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "positiveControl" => Ok(Self::PositiveControl),
            "restricted" => Ok(Self::Restricted),
            "startupPositive" => Ok(Self::StartupPositive),
            "startupRestricted" => Ok(Self::StartupRestricted),
            "startupMetadata" => Ok(Self::StartupMetadata),
            _ => Err("invalid qualification experiment stage"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunnerIoMode {
    TerminalCapture,
    Duplex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerBinding {
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub runner_instance: Uuid,
    pub scope: RunnerScope,
    /// Digest of the exact durable authority/context/configuration binding.
    /// Echoed for correlation; this helper cannot independently authenticate it.
    pub authority_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerCommand {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub working_directory: PathBuf,
    /// Explicit environment only. No variables are inherited by the action.
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerPolicy {
    pub heartbeat_timeout_ms: u64,
    pub max_runtime_ms: u64,
    pub stop_grace_ms: u64,
    pub max_output_bytes: usize,
    pub io_mode: RunnerIoMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerLaunch {
    pub protocol_version: u32,
    pub binding: RunnerBinding,
    pub command: RunnerCommand,
    pub policy: RunnerPolicy,
}

/// Observed directory object, not workspace enrollment or containment evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerDirectoryIdentity {
    pub device: u64,
    pub inode: u64,
    pub created_ns: u64,
}

/// Used only across the inherited private control pipe. The helper requires an
/// actual inherited directory descriptor with this identity; JSON alone cannot
/// open a directory or substitute a pathname for it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InheritedDirectory {
    pub descriptor: i32,
    pub identity: RunnerDirectoryIdentity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlFrame {
    Start {
        launch: RunnerLaunch,
    },
    StartAnchored {
        launch: RunnerLaunch,
        directory: InheritedDirectory,
    },
    Heartbeat {
        binding: RunnerBinding,
        sequence: u64,
    },
    Stop {
        binding: RunnerBinding,
        sequence: u64,
    },
    Input {
        binding: RunnerBinding,
        sequence: u64,
        bytes_base64: String,
    },
    CloseInput {
        binding: RunnerBinding,
        sequence: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    ProcessExited,
    StopRequested,
    ControlEof,
    HeartbeatExpired,
    RuntimeExpired,
    ProtocolViolation,
    ResultChannelLost,
    SpawnFailed,
    InternalFailure,
    StartupExpired,
    InputBackpressure,
    InputClosed,
    OutputBackpressure,
    OutputIncomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectOutcome {
    NotExecuted,
    /// Process exit/cancellation never establishes whether external effects happened.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CleanupObservation {
    NotNeeded,
    /// NativeRunner completed its group-stop/leader-reap path. This does not
    /// prove that an escaped descendant or external effect is absent.
    ProcessGroupStopCompleted,
    Unknown,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapturedBytes {
    /// Transient untrusted bytes; the core must redact before persistence/UI.
    pub stdout_base64: String,
    pub stderr_base64: String,
    pub discarded_bytes: u64,
    pub capture_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalObservation {
    pub binding: Option<RunnerBinding>,
    pub reason: StopReason,
    pub process_id: Option<u32>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub effect_outcome: EffectOutcome,
    pub cleanup: CleanupObservation,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
    pub output: CapturedBytes,
    /// None in terminal-capture mode. Completeness here concerns the streamed
    /// pipes, independently of the deliberately bounded terminal capture.
    pub stream: Option<StreamObservation>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StreamObservation {
    pub last_sequence: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub input_bytes: u64,
    pub input_closed: bool,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ResultFrame {
    Started {
        binding: RunnerBinding,
        process_id: u32,
    },
    Terminal {
        observation: TerminalObservation,
    },
    Output {
        binding: RunnerBinding,
        sequence: u64,
        stream: OutputStream,
        bytes_base64: String,
    },
    /// All bytes from the correlated input frame reached the OS pipe. This is
    /// neither provider acceptance nor acknowledgment of the input's meaning.
    InputWritten {
        binding: RunnerBinding,
        sequence: u64,
        control_sequence: u64,
        byte_count: usize,
    },
    /// The helper closed the pipe after all preceding inputs were written.
    InputClosed {
        binding: RunnerBinding,
        sequence: u64,
        control_sequence: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("Invalid or unsupported runner control frame")]
    Invalid,
    #[error("Runner control frame exceeds its byte limit")]
    Oversized,
    #[error("Runner control stream ended inside a frame")]
    Truncated,
}

impl RunnerLaunch {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.binding.validate()?;
        let supported = match self.binding.scope {
            RunnerScope::LearningReview { .. } => LEARNING_REVIEW_PROTOCOL_VERSION,
            RunnerScope::ExternalConnectionDns { .. } => EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION,
            RunnerScope::ReleaseInstalledIdentity { .. } => {
                RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION
            }
            RunnerScope::ReleasePreservation { .. } => RELEASE_PRESERVATION_PROTOCOL_VERSION,
            RunnerScope::ReleasePreparation { .. } => RELEASE_PREPARATION_PROTOCOL_VERSION,
            RunnerScope::ReleaseDownload { .. } => RELEASE_DOWNLOAD_PROTOCOL_VERSION,
            RunnerScope::RuntimeProbe { .. } => RUNTIME_PROBE_PROTOCOL_VERSION,
            RunnerScope::QualificationExperiment { .. } => {
                QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION
            }
            RunnerScope::ProjectWriter { .. } | RunnerScope::Supervisor { .. } => PROTOCOL_VERSION,
        };
        if self.protocol_version != supported {
            return Err(ProtocolError::Invalid);
        }
        if matches!(self.binding.scope, RunnerScope::LearningReview { .. })
            && (self.policy.max_runtime_ms > 120_000 || self.policy.io_mode != RunnerIoMode::Duplex)
        {
            return Err(ProtocolError::Invalid);
        }
        if let RunnerScope::ExternalConnectionDns { endpoint, .. } = self.binding.scope {
            if self.command.arguments
                != [
                    "--external-dns-v1".to_owned(),
                    endpoint.argument().to_owned(),
                    self.binding.runner_instance.to_string(),
                ]
                || self.command.working_directory != std::path::Path::new("/")
                || !self.command.environment.is_empty()
                || self.policy.heartbeat_timeout_ms != 500
                || self.policy.max_runtime_ms != 3_000
                || self.policy.stop_grace_ms != 0
                || self.policy.max_output_bytes != 4096
                || self.policy.io_mode != RunnerIoMode::TerminalCapture
            {
                return Err(ProtocolError::Invalid);
            }
        }
        self.command.validate_policy(&self.policy)
    }
}

impl RunnerCommand {
    /// Validate the same command/policy bounds before an action identity exists,
    /// allowing the trusted qualifier to bind an exact launch configuration.
    pub fn validate_policy(&self, policy: &RunnerPolicy) -> Result<(), ProtocolError> {
        let command = self;
        if !(100..=10_000).contains(&policy.heartbeat_timeout_ms)
            || !(1..=3_600_000).contains(&policy.max_runtime_ms)
            || policy.stop_grace_ms > 250
            || policy.max_output_bytes == 0
            || policy.max_output_bytes > MAX_CAPTURE_BYTES
            || !command.program.is_absolute()
            || !command.working_directory.is_absolute()
            || command.arguments.len() > 256
            || command.environment.len() > 128
            || command
                .arguments
                .iter()
                .any(|argument| argument.contains('\0'))
            || command.environment.iter().any(|(key, value)| {
                key.is_empty() || key.contains(['=', '\0']) || value.contains('\0')
            })
        {
            return Err(ProtocolError::Invalid);
        }
        Ok(())
    }
}

impl RunnerBinding {
    fn validate(&self) -> Result<(), ProtocolError> {
        let invalid_identity = match self.scope {
            RunnerScope::LearningReview {
                project_id,
                job_id,
                attempt_id,
            } => {
                project_id.is_nil()
                    || job_id.is_nil()
                    || attempt_id.is_nil()
                    || job_id == attempt_id
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ExternalConnectionDns {
                project_id,
                session_id,
                setup_id,
                approval_id,
                configuration_digest,
                ..
            } => {
                project_id.is_nil()
                    || session_id.is_nil()
                    || setup_id.is_nil()
                    || approval_id.is_nil()
                    || configuration_digest == [0; 32]
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ReleaseInstalledIdentity {
                request_id,
                source_digest,
                identity_digest,
                step,
            } => {
                request_id.is_nil()
                    || source_digest == [0; 32]
                    || identity_digest == [0; 32]
                    || step >= 6
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ReleasePreservation {
                request_id,
                manifest_digest,
                source_digest,
                step,
            } => {
                request_id.is_nil()
                    || manifest_digest == [0; 32]
                    || source_digest == [0; 32]
                    || step >= 12
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ReleasePreparation {
                request_id,
                manifest_digest,
                step,
            } => {
                request_id.is_nil()
                    || manifest_digest == [0; 32]
                    || step >= 6
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ReleaseDownload {
                request_id,
                manifest_digest,
                hop,
            } => {
                request_id.is_nil()
                    || manifest_digest == [0; 32]
                    || hop >= 3
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::RuntimeProbe { probe_id, .. } => {
                probe_id.is_nil()
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::QualificationExperiment {
                experiment_id,
                attempt_id,
                ..
            } => {
                experiment_id.is_nil()
                    || attempt_id.is_nil()
                    || !self.run_id.is_nil()
                    || !self.action_id.is_nil()
                    || !self.dispatch_id.is_nil()
            }
            RunnerScope::ProjectWriter { generation } | RunnerScope::Supervisor { generation } => {
                generation == 0
                    || self.run_id.is_nil()
                    || self.action_id.is_nil()
                    || self.dispatch_id.is_nil()
            }
        };
        if self.core_instance.is_nil()
            || self.runner_instance.is_nil()
            || self.core_generation == 0
            || invalid_identity
            || self.authority_digest.len() != 64
            || !self
                .authority_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(ProtocolError::Invalid);
        }
        Ok(())
    }
}

pub fn encode_control(frame: &ControlFrame) -> Result<Vec<u8>, ProtocolError> {
    let mut bytes = serde_json::to_vec(frame).map_err(|_| ProtocolError::Invalid)?;
    if bytes.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(ProtocolError::Oversized);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[derive(Default)]
pub(crate) struct FrameDecoder {
    pending: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<ControlFrame>, ProtocolError> {
        let mut frames = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let terminated = part.last() == Some(&b'\n');
            let content = if terminated {
                &part[..part.len() - 1]
            } else {
                part
            };
            if self.pending.len().saturating_add(content.len()) > MAX_CONTROL_FRAME_BYTES {
                return Err(ProtocolError::Oversized);
            }
            self.pending.extend_from_slice(content);
            if terminated {
                if self.pending.last() == Some(&b'\r') {
                    self.pending.pop();
                }
                // Empty lines are malformed, not heartbeat activity.
                frames.push(
                    serde_json::from_slice(&self.pending).map_err(|_| ProtocolError::Invalid)?,
                );
                self.pending.clear();
            }
        }
        Ok(frames)
    }

    pub fn finish(&self) -> Result<(), ProtocolError> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(ProtocolError::Truncated)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewer_v10_has_distinct_originals_no_writer_identity_and_fixed_deadline() {
        let project_id = Uuid::new_v4();
        let job_id = Uuid::new_v4();
        let attempt_id = Uuid::new_v4();
        let launch = RunnerLaunch {
            protocol_version: LEARNING_REVIEW_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                authority_digest: "a".repeat(64),
                scope: RunnerScope::LearningReview {
                    project_id,
                    job_id,
                    attempt_id,
                },
            },
            command: RunnerCommand {
                program: "/bin/fixture-not-executed".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 120_000,
                stop_grace_ms: 0,
                max_output_bytes: 4096,
                io_mode: RunnerIoMode::Duplex,
            },
        };
        launch.validate().unwrap();
        for version in 1..10 {
            let mut wrong = launch.clone();
            wrong.protocol_version = version;
            assert!(wrong.validate().is_err());
        }
        let mut wrong = launch.clone();
        wrong.policy.max_runtime_ms = 120_001;
        assert!(wrong.validate().is_err());
        let mut wrong = launch.clone();
        wrong.policy.io_mode = RunnerIoMode::TerminalCapture;
        assert!(wrong.validate().is_err());
        let mut wrong = launch.clone();
        wrong.binding.run_id = Uuid::new_v4();
        assert!(wrong.validate().is_err());
        let mut wrong = launch.clone();
        wrong.binding.scope = RunnerScope::LearningReview {
            project_id,
            job_id,
            attempt_id: job_id,
        };
        assert!(wrong.validate().is_err());
        let mut wrong = launch;
        wrong.binding.scope = RunnerScope::LearningReview {
            project_id,
            job_id,
            attempt_id: Uuid::nil(),
        };
        assert!(wrong.validate().is_err());
    }

    #[test]
    fn release_preservation_v8_requires_original_source_and_excludes_older_purposes() {
        let mut launch = RunnerLaunch {
            protocol_version: RELEASE_PRESERVATION_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleasePreservation {
                    request_id: Uuid::new_v4(),
                    manifest_digest: [7; 32],
                    source_digest: [8; 32],
                    step: 11,
                },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/usr/bin/codesign".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 30_000,
                stop_grace_ms: 0,
                max_output_bytes: 4096,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        launch.validate().unwrap();
        for version in 3..=7 {
            launch.protocol_version = version;
            assert!(launch.validate().is_err());
        }
        launch.protocol_version = RELEASE_PRESERVATION_PROTOCOL_VERSION;
        for scope in [
            RunnerScope::ReleasePreservation {
                request_id: Uuid::nil(),
                manifest_digest: [7; 32],
                source_digest: [8; 32],
                step: 0,
            },
            RunnerScope::ReleasePreservation {
                request_id: Uuid::new_v4(),
                manifest_digest: [0; 32],
                source_digest: [8; 32],
                step: 0,
            },
            RunnerScope::ReleasePreservation {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                source_digest: [0; 32],
                step: 0,
            },
            RunnerScope::ReleasePreservation {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                source_digest: [8; 32],
                step: 12,
            },
            RunnerScope::ReleasePreparation {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                step: 0,
            },
            RunnerScope::ProjectWriter { generation: 1 },
        ] {
            launch.binding.scope = scope;
            assert!(launch.validate().is_err());
        }
        launch.binding.scope = RunnerScope::ReleasePreservation {
            request_id: Uuid::new_v4(),
            manifest_digest: [7; 32],
            source_digest: [8; 32],
            step: 0,
        };
        launch.binding.core_instance = Uuid::nil();
        assert!(launch.validate().is_err());
        launch.binding.core_instance = Uuid::new_v4();
        launch.binding.action_id = Uuid::new_v4();
        assert!(launch.validate().is_err());
    }

    #[test]
    fn release_preparation_v7_is_separate_from_download_and_action_authority() {
        let mut launch = RunnerLaunch {
            protocol_version: RELEASE_PREPARATION_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleasePreparation {
                    request_id: Uuid::new_v4(),
                    manifest_digest: [7; 32],
                    step: 0,
                },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/usr/bin/codesign".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 30_000,
                stop_grace_ms: 0,
                max_output_bytes: 4096,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        launch.validate().unwrap();
        for old in [
            PROTOCOL_VERSION,
            RUNTIME_PROBE_PROTOCOL_VERSION,
            QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
            RELEASE_DOWNLOAD_PROTOCOL_VERSION,
        ] {
            launch.protocol_version = old;
            assert!(launch.validate().is_err());
        }
        launch.protocol_version = RELEASE_PREPARATION_PROTOCOL_VERSION;
        for scope in [
            RunnerScope::ReleasePreparation {
                request_id: Uuid::nil(),
                manifest_digest: [7; 32],
                step: 0,
            },
            RunnerScope::ReleasePreparation {
                request_id: Uuid::new_v4(),
                manifest_digest: [0; 32],
                step: 0,
            },
            RunnerScope::ReleasePreparation {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                step: 6,
            },
            RunnerScope::ReleaseDownload {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                hop: 0,
            },
            RunnerScope::ProjectWriter { generation: 1 },
        ] {
            launch.binding.scope = scope;
            assert!(launch.validate().is_err());
        }
        launch.binding.scope = RunnerScope::ReleasePreparation {
            request_id: Uuid::new_v4(),
            manifest_digest: [7; 32],
            step: 5,
        };
        launch.validate().unwrap();
        launch.binding.action_id = Uuid::new_v4();
        assert!(launch.validate().is_err());
    }

    #[test]
    fn release_download_v6_cannot_be_labeled_as_an_action_or_older_protocol() {
        let mut launch = RunnerLaunch {
            protocol_version: RELEASE_DOWNLOAD_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleaseDownload {
                    request_id: Uuid::new_v4(),
                    manifest_digest: [7; 32],
                    hop: 0,
                },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/bin/fixed-helper".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 3000,
                stop_grace_ms: 0,
                max_output_bytes: 4096,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        launch.validate().unwrap();
        for old in [
            PROTOCOL_VERSION,
            RUNTIME_PROBE_PROTOCOL_VERSION,
            QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        ] {
            launch.protocol_version = old;
            assert!(launch.validate().is_err());
        }
        launch.protocol_version = RELEASE_DOWNLOAD_PROTOCOL_VERSION;
        for scope in [
            RunnerScope::ReleaseDownload {
                request_id: Uuid::nil(),
                manifest_digest: [7; 32],
                hop: 0,
            },
            RunnerScope::ReleaseDownload {
                request_id: Uuid::new_v4(),
                manifest_digest: [0; 32],
                hop: 0,
            },
            RunnerScope::ReleaseDownload {
                request_id: Uuid::new_v4(),
                manifest_digest: [7; 32],
                hop: 3,
            },
            RunnerScope::ProjectWriter { generation: 1 },
        ] {
            launch.binding.scope = scope;
            assert!(launch.validate().is_err());
        }
        launch.binding.scope = RunnerScope::ReleaseDownload {
            request_id: Uuid::new_v4(),
            manifest_digest: [7; 32],
            hop: 2,
        };
        launch.validate().unwrap();
        launch.binding.run_id = Uuid::new_v4();
        assert!(launch.validate().is_err());
    }

    #[test]
    fn result_wire_fields_are_camel_case_and_cannot_claim_reconciliation() {
        let frame = ResultFrame::Started {
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::new_v4(),
                action_id: Uuid::new_v4(),
                dispatch_id: Uuid::new_v4(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ProjectWriter { generation: 1 },
                authority_digest: "a".repeat(64),
            },
            process_id: 42,
        };
        let value = serde_json::to_value(frame).unwrap();
        assert_eq!(value["type"], "started");
        assert_eq!(value["processId"], 42);
        assert!(value.get("process_id").is_none());
        assert!(value.get("effectOutcome").is_none());
        assert!(value.get("workspaceReconciled").is_none());
    }

    #[test]
    fn framing_is_bounded_and_rejects_partial_unknown_or_multiple_values() {
        let mut decoder = FrameDecoder::default();
        assert!(decoder
            .push(&vec![b'x'; MAX_CONTROL_FRAME_BYTES])
            .unwrap()
            .is_empty());
        assert_eq!(decoder.push(b"x").unwrap_err(), ProtocolError::Oversized);
        assert_eq!(
            FrameDecoder::default().push(b"{}{}\n").unwrap_err(),
            ProtocolError::Invalid
        );
        assert_eq!(
            FrameDecoder::default()
                .push(b"{\"type\":\"login\"}\n")
                .unwrap_err(),
            ProtocolError::Invalid
        );
        let mut decoder = FrameDecoder::default();
        decoder.push(b"{\"type\":").unwrap();
        assert_eq!(decoder.finish().unwrap_err(), ProtocolError::Truncated);
    }
    #[test]
    fn probe_v4_is_purpose_specific_and_legacy_scope_bytes_stay_v3() {
        assert_eq!(
            serde_json::to_string(&RunnerScope::ProjectWriter { generation: 7 }).unwrap(),
            r#"{"type":"projectWriter","generation":7}"#
        );
        assert_eq!(
            serde_json::to_string(&RunnerScope::Supervisor { generation: 8 }).unwrap(),
            r#"{"type":"supervisor","generation":8}"#
        );
        let mut launch = RunnerLaunch {
            protocol_version: RUNTIME_PROBE_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::RuntimeProbe {
                    probe_id: Uuid::new_v4(),
                    purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
                },
                authority_digest: "a".repeat(64),
            },
            command: RunnerCommand {
                program: "/bin/fixture".into(),
                arguments: vec![],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 1000,
                max_runtime_ms: 1000,
                stop_grace_ms: 50,
                max_output_bytes: 4096,
                io_mode: RunnerIoMode::Duplex,
            },
        };
        launch.validate().unwrap();
        launch.protocol_version = PROTOCOL_VERSION;
        assert!(launch.validate().is_err());
        launch.protocol_version = RUNTIME_PROBE_PROTOCOL_VERSION;
        launch.binding.run_id = Uuid::new_v4();
        assert!(launch.validate().is_err());
        launch.binding.scope = RunnerScope::Supervisor { generation: 1 };
        launch.binding.action_id = Uuid::new_v4();
        launch.binding.dispatch_id = Uuid::new_v4();
        assert!(launch.validate().is_err());
        launch.protocol_version = PROTOCOL_VERSION;
        launch.validate().unwrap();
        launch.binding.run_id = Uuid::nil();
        assert!(launch.validate().is_err());
    }
}

#[cfg(test)]
mod startup_stage_tests {
    use super::*;
    #[test]
    fn new_startup_labels_preserve_old_labels_and_unknown_stages_fail() {
        for (stage, text) in [
            (
                QualificationExperimentStage::PositiveControl,
                "positiveControl",
            ),
            (QualificationExperimentStage::Restricted, "restricted"),
            (
                QualificationExperimentStage::StartupPositive,
                "startupPositive",
            ),
            (
                QualificationExperimentStage::StartupRestricted,
                "startupRestricted",
            ),
            (
                QualificationExperimentStage::StartupMetadata,
                "startupMetadata",
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&stage).unwrap(),
                format!("\"{text}\"")
            );
            assert_eq!(
                serde_json::from_str::<QualificationExperimentStage>(&format!("\"{text}\""))
                    .unwrap(),
                stage
            );
        }
        for text in ["metadata", "inference", "startup", "restrictedStartup"] {
            assert!(
                serde_json::from_str::<QualificationExperimentStage>(&format!("\"{text}\""))
                    .is_err()
            );
        }
    }
}

#[cfg(test)]
#[path = "release_installed_identity_tests.rs"]
mod release_installed_identity_tests;
