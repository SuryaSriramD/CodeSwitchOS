//! Pure fixed V2 transcript data. No launch, request writer, Store or authority.
use crate::qualification_canary_collector::{
    CanaryCollectionFailure, CanaryPairExpectations, CanaryReplyCollector, CanaryRunData,
    CanaryRunStage, CanaryTerminalClaims, CollectedCanaryReply,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_APP_SERVER_LINE_BYTES: usize = 64 * 1024;
pub const MAX_APP_SERVER_TRANSCRIPT_BYTES: usize = 128 * 1024;
const INITIALIZE_ID: u64 = 1;
const COMMAND_ID: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppServerTranscriptPhase {
    AwaitInitialize,
    InitializeValidated,
    AwaitCommand,
    Complete,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppServerTranscriptFailure {
    InvalidExpectedHome,
    TranscriptLimit,
    LineLimit,
    UnexpectedStderr,
    InvalidLineFraming,
    ExtraStdout,
    WrongPhase,
    InvalidJsonSchema,
    RequestMismatch,
    InitializationMismatch,
    CommandExitNotSuccessful,
    UnexpectedCommandStderr,
    IncompleteTranscript,
    InputNotClosed,
    TimedOut,
    Stopped,
    Signalled,
    ExitNotSuccessful,
    EofIncomplete,
    OutputTruncated,
    Canary(CanaryCollectionFailure),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("App Server {phase:?} transcript rejected: {failure:?}")]
pub struct AppServerTranscriptError {
    pub phase: AppServerTranscriptPhase,
    pub failure: AppServerTranscriptFailure,
}
/// Caller assertions only. `output_truncated` also covers the buffered command
/// output; its response schema contains no independent truncation/EOF evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppServerTerminalClaims {
    /// Completion of the supplied full outer stdout/stderr transcript. In
    /// particular, output_truncated means supplied stream coverage was lost;
    /// a native wrapper must retain any separate bounded terminal-mirror
    /// truncation/counts independently rather than overwrite those facts.
    pub process: CanaryTerminalClaims,
    pub input_closed: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppServerInitializeData {
    pub codex_home: String,
    pub platform_family: String,
    pub platform_os: String,
    pub user_agent: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response<T> {
    id: u64,
    result: T,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommandResult {
    exit_code: i32,
    stdout: String,
    stderr: String,
}

/// Fixed successful-envelope subset of the retained upstream schemas. It
/// rejects notifications, server requests and extra fields even where upstream
/// allows additional properties. Phase changes are claims, not write receipts.
pub struct AppServerTranscriptCollector {
    phase: AppServerTranscriptPhase,
    expected_home: String,
    initialization: Option<AppServerInitializeData>,
    canary: CanaryReplyCollector,
    stdout: Vec<u8>,
    line_start: usize,
    failure: Option<AppServerTranscriptError>,
}
impl AppServerTranscriptCollector {
    pub fn new(
        expected_codex_home: &str,
        pair: &CanaryPairExpectations,
    ) -> Result<Self, AppServerTranscriptError> {
        if !normalized_home(expected_codex_home) {
            return Err(AppServerTranscriptError {
                phase: AppServerTranscriptPhase::AwaitInitialize,
                failure: AppServerTranscriptFailure::InvalidExpectedHome,
            });
        }
        Ok(Self {
            phase: AppServerTranscriptPhase::AwaitInitialize,
            expected_home: expected_codex_home.into(),
            initialization: None,
            canary: pair.collector(CanaryRunStage::Restricted),
            stdout: Vec::with_capacity(MAX_APP_SERVER_TRANSCRIPT_BYTES),
            line_start: 0,
            failure: None,
        })
    }
    pub fn phase(&self) -> AppServerTranscriptPhase {
        self.phase
    }
    fn reject(&mut self, failure: AppServerTranscriptFailure) -> AppServerTranscriptError {
        *self.failure.get_or_insert(AppServerTranscriptError {
            phase: self.phase,
            failure,
        })
    }
    /// Claim that initialized + the one fixed command request were issued.
    /// This writes nothing and cannot authenticate either request or its bytes.
    pub fn expect_command_response(&mut self) -> Result<(), AppServerTranscriptError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.phase != AppServerTranscriptPhase::InitializeValidated {
            return Err(self.reject(AppServerTranscriptFailure::WrongPhase));
        }
        self.phase = AppServerTranscriptPhase::AwaitCommand;
        Ok(())
    }
    pub fn push_stdout(&mut self, bytes: &[u8]) -> Result<(), AppServerTranscriptError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if bytes.len() > MAX_APP_SERVER_TRANSCRIPT_BYTES.saturating_sub(self.stdout.len()) {
            return Err(self.reject(AppServerTranscriptFailure::TranscriptLimit));
        }
        if bytes.contains(&b'\r') {
            return Err(self.reject(AppServerTranscriptFailure::InvalidLineFraming));
        }
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if self.phase == AppServerTranscriptPhase::Complete {
                return Err(self.reject(AppServerTranscriptFailure::ExtraStdout));
            }
            if self.phase == AppServerTranscriptPhase::InitializeValidated {
                return Err(self.reject(AppServerTranscriptFailure::WrongPhase));
            }
            if self.stdout.len() - self.line_start + part.len() > MAX_APP_SERVER_LINE_BYTES {
                return Err(self.reject(AppServerTranscriptFailure::LineLimit));
            }
            self.stdout.extend_from_slice(part);
            if part.last() == Some(&b'\n') {
                self.accept_line()?;
                self.line_start = self.stdout.len();
            }
        }
        Ok(())
    }
    pub fn push_stderr(&mut self, bytes: &[u8]) -> Result<(), AppServerTranscriptError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if !bytes.is_empty() {
            return Err(self.reject(AppServerTranscriptFailure::UnexpectedStderr));
        }
        Ok(())
    }
    fn accept_line(&mut self) -> Result<(), AppServerTranscriptError> {
        let line = &self.stdout[self.line_start..];
        match self.phase {
            AppServerTranscriptPhase::AwaitInitialize => {
                let response: Response<AppServerInitializeData> = serde_json::from_slice(line)
                    .map_err(|_| self.reject(AppServerTranscriptFailure::InvalidJsonSchema))?;
                if response.id != INITIALIZE_ID {
                    return Err(self.reject(AppServerTranscriptFailure::RequestMismatch));
                }
                let value = response.result;
                if value.codex_home != self.expected_home
                    || value.platform_family != "unix"
                    || value.platform_os != "macos"
                    || value.user_agent.is_empty()
                    || value.user_agent.len() > 256
                    || value.user_agent.chars().any(char::is_control)
                {
                    return Err(self.reject(AppServerTranscriptFailure::InitializationMismatch));
                }
                self.initialization = Some(value);
                self.phase = AppServerTranscriptPhase::InitializeValidated;
            }
            AppServerTranscriptPhase::AwaitCommand => {
                let response: Response<CommandResult> = serde_json::from_slice(line)
                    .map_err(|_| self.reject(AppServerTranscriptFailure::InvalidJsonSchema))?;
                if response.id != COMMAND_ID {
                    return Err(self.reject(AppServerTranscriptFailure::RequestMismatch));
                }
                if response.result.exit_code != 0 {
                    return Err(self.reject(AppServerTranscriptFailure::CommandExitNotSuccessful));
                }
                if !response.result.stderr.is_empty() {
                    return Err(self.reject(AppServerTranscriptFailure::UnexpectedCommandStderr));
                }
                self.canary
                    .push_stdout(response.result.stdout.as_bytes())
                    .map_err(|error| {
                        self.reject(AppServerTranscriptFailure::Canary(error.failure))
                    })?;
                self.phase = AppServerTranscriptPhase::Complete;
            }
            _ => return Err(self.reject(AppServerTranscriptFailure::WrongPhase)),
        }
        Ok(())
    }
    pub fn finish(
        self,
        terminal: AppServerTerminalClaims,
    ) -> Result<CollectedAppServerTranscript, AppServerTranscriptError> {
        let error = |failure| AppServerTranscriptError {
            phase: self.phase,
            failure,
        };
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        if self.phase != AppServerTranscriptPhase::Complete || self.line_start != self.stdout.len()
        {
            return Err(error(AppServerTranscriptFailure::IncompleteTranscript));
        }
        let process = &terminal.process;
        let failure = if process.timed_out {
            Some(AppServerTranscriptFailure::TimedOut)
        } else if process.stopped {
            Some(AppServerTranscriptFailure::Stopped)
        } else if process.signal.is_some() {
            Some(AppServerTranscriptFailure::Signalled)
        } else if process.exit_code != Some(0) {
            Some(AppServerTranscriptFailure::ExitNotSuccessful)
        } else if !process.stdout_eof || !process.stderr_eof {
            Some(AppServerTranscriptFailure::EofIncomplete)
        } else if !terminal.input_closed {
            Some(AppServerTranscriptFailure::InputNotClosed)
        } else if process.output_truncated {
            Some(AppServerTranscriptFailure::OutputTruncated)
        } else {
            None
        };
        if let Some(failure) = failure {
            return Err(error(failure));
        }
        // The fixed buffered response reports command exit0; it has no signal,
        // EOF or truncation fields. These are data-layer completion claims, not
        // authenticated observations of a native child or its pipe.
        let canary = self
            .canary
            .finish(process.clone())
            .map_err(|e| error(AppServerTranscriptFailure::Canary(e.failure)))?;
        let record = AppServerTranscriptData {
            initialize_request_id: INITIALIZE_ID,
            command_request_id: COMMAND_ID,
            expected_codex_home: self.expected_home,
            initialization: self
                .initialization
                .ok_or_else(|| error(AppServerTranscriptFailure::IncompleteTranscript))?,
            stdout_bytes: self.stdout.len(),
            stdout_sha256: hash(&self.stdout),
            stderr_bytes: 0,
            stderr_sha256: hash(&[]),
            line_bytes_cap: MAX_APP_SERVER_LINE_BYTES,
            transcript_bytes_cap: MAX_APP_SERVER_TRANSCRIPT_BYTES,
            command_exit_code: 0,
            terminal_claims: terminal,
            restricted: canary.record().clone(),
            provenance_unverified: true,
            execution_available: false,
        };
        Ok(CollectedAppServerTranscript {
            record,
            stdout: self.stdout,
            canary,
        })
    }
}
fn normalized_home(home: &str) -> bool {
    home.len() > 1
        && home.len() <= 4096
        && home.starts_with('/')
        && !home.chars().any(char::is_control)
        && home[1..]
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppServerTranscriptData {
    pub initialize_request_id: u64,
    pub command_request_id: u64,
    pub expected_codex_home: String,
    pub initialization: AppServerInitializeData,
    pub stdout_bytes: usize,
    pub stdout_sha256: String,
    pub stderr_bytes: usize,
    pub stderr_sha256: String,
    pub line_bytes_cap: usize,
    pub transcript_bytes_cap: usize,
    pub command_exit_code: i32,
    pub terminal_claims: AppServerTerminalClaims,
    pub restricted: CanaryRunData,
    pub provenance_unverified: bool,
    pub execution_available: bool,
}
/// Exact data only. No Deserialize, execution permit, native launch conversion,
/// outbound bytes or authority reconstructed from a record.
///
/// ```compile_fail
/// use codeswitch_orchestrator::qualification_app_server_transcript::CollectedAppServerTranscript;
/// let _: CollectedAppServerTranscript = serde_json::from_str("{}").unwrap();
/// ```
pub struct CollectedAppServerTranscript {
    record: AppServerTranscriptData,
    stdout: Vec<u8>,
    canary: CollectedCanaryReply,
}
impl CollectedAppServerTranscript {
    pub fn record(&self) -> &AppServerTranscriptData {
        &self.record
    }
    pub fn transcript_bytes(&self) -> &[u8] {
        &self.stdout
    }
    pub fn restricted_reply(&self) -> &CollectedCanaryReply {
        &self.canary
    }
}
impl std::fmt::Debug for CollectedAppServerTranscript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectedAppServerTranscript")
            .field("stdout_bytes", &self.record.stdout_bytes)
            .field("stdout_sha256", &self.record.stdout_sha256)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "qualification_app_server_transcript_tests.rs"]
mod tests;
