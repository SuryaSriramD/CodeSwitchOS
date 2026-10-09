//! Original duplex process custody shared by the desktop provider loops.
//!
//! This is a process owner, NOT an admission or qualification capability. File
//! measurement and a PID do not prove a loaded image, confinement, account or
//! spending route. The coordinator must qualify and admit every new input.
use crate::{
    connection::{inspection::MeasuredExecutable, ordinary::ordinary_launch_digest},
    qualification::verify_file_identity,
    runner::{CommandSpec, NativeRunner, OutputChunk, ProcessOutcome},
};
use std::{
    collections::VecDeque,
    io,
    process::ExitStatus,
    sync::Arc,
    time::{Duration, Instant},
};

/// A borrowable identity of this one original process owner. It cannot be
/// serialized or manufactured from a PID, path, launch digest or saved receipt.
/// Cloning retains the same allocation; it never creates a process or permit.
#[derive(Clone)]
pub struct OrdinaryRuntimeIdentity {
    original: Arc<()>,
}
impl OrdinaryRuntimeIdentity {
    pub fn same_original(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.original, &other.original)
    }
}

#[path = "ordinary_guarded_launch.rs"]
mod guarded;
pub use guarded::GuardedOrdinaryLaunch;
#[path = "ordinary_local_peer.rs"]
mod local_peer;
pub use local_peer::OriginalLocalPeer;

#[path = "ordinary_claude_bootstrap.rs"]
mod claude;
#[path = "ordinary_claude_input.rs"]
mod claude_input;
pub use claude_input::{claude_user_message, exact_claude_input_replay, ClaudeTurnInput};
#[path = "ordinary_codex_bootstrap.rs"]
mod codex;
#[path = "ordinary_codex_thread.rs"]
mod codex_thread;
pub use codex_thread::CodexTurnInput;

/// Bounded process-reported metadata, explicitly not effective OS/credential/
/// endpoint qualification. Claude cannot currently establish its exact orgId.
#[derive(Debug, PartialEq, Eq)]
pub enum BootstrapObservation {
    Codex {
        native_account: String,
        credential_digest: String,
    },
    ClaudeExactAccountUnavailable {
        account_observation_digest: String,
        settings_observation_digest: String,
    },
}
trait MetadataProtocol: Send {
    fn input(&self) -> Option<serde_json::Value>;
    fn written(&mut self) -> bool;
    fn response(&mut self, value: serde_json::Value) -> io::Result<()>;
    fn observation(&self) -> io::Result<Option<BootstrapObservation>>;
    fn initial_frame(&mut self) -> Option<InitialFrameParts> {
        None
    }
}
struct InitialFrameParts {
    provider: crate::ProviderKind,
    bytes: Vec<u8>,
    native_session: String,
}
/// Exact first frame built from this process's correlated new-thread reply and
/// immutable native input. Not Clone/Serde or admission authority on its own.
pub struct NativeInitialFrame {
    original: OrdinaryRuntimeIdentity,
    parts: InitialFrameParts,
}
impl NativeInitialFrame {
    pub fn bytes(&self) -> &[u8] {
        &self.parts.bytes
    }
    pub fn native_session(&self) -> &str {
        &self.parts.native_session
    }
}
struct Metadata {
    protocol: Box<dyn MetadataProtocol>,
    pending_input: Vec<u8>,
    input_offset: usize,
    awaiting_reply: bool,
    pending_output: Vec<u8>,
    bytes: usize,
    deadline: Instant,
    uncertain: bool,
}
/// No Clone, Deserialize, from-PID, runner getter or ownership adoption API.
/// The native owner keeps the same process through metadata and admitted input.
pub struct OrdinaryRuntimeOwner {
    runner: NativeRunner,
    identity: OrdinaryRuntimeIdentity,
    peer_birth: Option<local_peer::OriginalBirth>,
    runtime: Option<MeasuredExecutable>,
    launch_digest: Option<String>,
    metadata_environment: bool,
    claude_launch: Option<claude_input::ClaudeLaunch>,
    guarded: Option<GuardedOrdinaryLaunch>,
    first_input: FirstInput,
    root: std::path::PathBuf,
    metadata_started: bool,
    metadata: Option<Metadata>,
    observation: Option<BootstrapObservation>,
    thread_started: bool,
    prepared_frame: Option<NativeInitialFrame>,
}

#[derive(Default)]
struct FirstInput {
    /// A claim is irreversible even if its reply or the eventual native permit
    /// is lost. A new owner must never be substituted for this process.
    claimed: bool,
    frame: Vec<u8>,
    offset: usize,
    uncertain: bool,
}

impl OrdinaryRuntimeOwner {
    /// Native process primitive only. The caller must retain its actual native
    /// start claim, current connection/policy gate and original execution owner.
    /// This method never discovers a different executable or changes config.
    pub fn spawn(spec: &CommandSpec) -> io::Result<Self> {
        let measurement =
            crate::connection::inspection::measure_executable(&spec.program).map_err(invalid)?;
        Self::spawn_measured(spec, &measurement)
    }
    /// Exact already-measured file only, for a coordinator that checked the
    /// sealed profile before retaining its original pre-spawn command. This
    /// primitive does not authenticate the supplied measurement as a grant.
    pub fn spawn_measured(
        spec: &CommandSpec,
        measurement: &MeasuredExecutable,
    ) -> io::Result<Self> {
        if measurement.path != spec.program {
            return Err(invalid("The measured launch file changed"));
        }
        let launch_digest = ordinary_launch_digest(spec).map_err(invalid)?;
        verify_file_identity(measurement).map_err(invalid)?;
        let mut runner = NativeRunner::spawn_duplex(spec)?;
        let peer_birth = local_peer::retain_birth(&mut runner);
        Ok(Self {
            runner,
            peer_birth,
            identity: OrdinaryRuntimeIdentity {
                original: Arc::new(()),
            },
            runtime: Some(measurement.clone()),
            launch_digest: Some(launch_digest),
            metadata_environment: clean_metadata_environment(spec),
            claude_launch: claude_input::capture_launch(spec),
            guarded: None,
            first_input: FirstInput::default(),
            root: spec.cwd.clone(),
            metadata_started: false,
            metadata: None,
            observation: None,
            thread_started: false,
            prepared_frame: None,
        })
    }

    /// The fixed native factory owns the wrapper/runtime/config/listener. This
    /// still requires the coordinator's independent actual qualification and
    /// admission; a fixed guarded recipe never supplies either on its own.
    pub fn spawn_guarded(launch: &GuardedOrdinaryLaunch) -> io::Result<Self> {
        let mut runner = launch.spawn()?;
        let peer_birth = local_peer::retain_birth(&mut runner);
        Ok(Self {
            runner,
            peer_birth,
            identity: OrdinaryRuntimeIdentity {
                original: Arc::new(()),
            },
            runtime: Some(launch.runtime().clone()),
            launch_digest: Some(launch.launch_digest().into()),
            metadata_environment: true,
            claude_launch: None,
            guarded: Some(launch.retain()),
            first_input: FirstInput::default(),
            root: launch.specification().cwd.clone(),
            metadata_started: false,
            metadata: None,
            observation: None,
            thread_started: false,
            prepared_frame: None,
        })
    }

    /// Preserve existing separately authorized legacy behavior. This original
    /// process can never be promoted to an admitted owner: it has no measured
    /// startup binding. Archive callers must use the qualified startup path.
    pub fn spawn_legacy(spec: &CommandSpec) -> io::Result<Self> {
        // Do not add UTF-8/measurement requirements to legacy process launch.
        Ok(Self {
            runner: NativeRunner::spawn_duplex(spec)?,
            peer_birth: None,
            identity: OrdinaryRuntimeIdentity {
                original: Arc::new(()),
            },
            runtime: None,
            launch_digest: None,
            metadata_environment: false,
            claude_launch: None,
            guarded: None,
            first_input: FirstInput::default(),
            root: spec.cwd.clone(),
            metadata_started: false,
            metadata: None,
            observation: None,
            thread_started: false,
            prepared_frame: None,
        })
    }

    /// Identity is correlation only, never account or admission authority.
    pub fn identity(&self) -> OrdinaryRuntimeIdentity {
        self.identity.clone()
    }
    pub fn process_id(&self) -> u32 {
        self.runner.id()
    }
    pub fn launch_digest(&self) -> Option<&str> {
        self.launch_digest.as_deref()
    }
    pub fn measured_runtime(&self) -> Option<&MeasuredExecutable> {
        self.runtime.as_ref()
    }
    pub fn verify_original(&self, identity: &OrdinaryRuntimeIdentity) -> io::Result<()> {
        if !self.identity.same_original(identity) {
            return Err(invalid("The original provider process owner changed"));
        }
        if let Some(guarded) = &self.guarded {
            guarded.verify()?;
        }
        verify_file_identity(
            self.runtime.as_ref().ok_or_else(|| {
                invalid("Legacy startup cannot be promoted to admitted execution")
            })?,
        )
        .map_err(invalid)
    }

    /// Only separately authorized legacy transports use this unadmitted native
    /// primitive. Once a first-input claim exists it cannot bypass that claim.
    pub fn try_write_legacy(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.runtime.is_some()
            || self.launch_digest.is_some()
            || self.first_input.claimed
            || self.metadata_started
        {
            return Err(invalid("The original process has entered admitted input"));
        }
        self.runner.try_write_stdin(bytes)
    }

    /// Only fixed, non-inference metadata messages can be written by this
    /// mode. The coordinator must first authorize the exact startup policy;
    /// a proxy environment or file measurement supplies no such authorization.
    pub fn begin_metadata(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        provider: crate::ProviderKind,
        codex_home: &std::path::Path,
    ) -> io::Result<()> {
        self.verify_original(identity)?;
        if self.metadata_started || self.first_input.claimed || !self.metadata_environment {
            return Err(invalid("Original startup metadata was already claimed"));
        }
        if self.guarded.as_ref().is_some_and(|launch| {
            provider != crate::ProviderKind::Codex || codex_home != launch.codex_home()
        }) {
            return Err(invalid("Original guarded configuration identity changed"));
        }
        self.metadata_started = true;
        let protocol: Box<dyn MetadataProtocol> = match provider {
            crate::ProviderKind::Codex => Box::new(codex::CodexBootstrap::new(
                &self.root,
                codex_home,
                self.guarded
                    .as_ref()
                    .and_then(GuardedOrdinaryLaunch::responses_base),
            )?),
            crate::ProviderKind::Claude => Box::new(claude::ClaudeBootstrap::new(self.runner.id())),
        };
        self.metadata = Some(Metadata {
            protocol,
            pending_input: Vec::new(),
            input_offset: 0,
            awaiting_reply: false,
            pending_output: Vec::new(),
            bytes: 0,
            deadline: Instant::now() + Duration::from_secs(8),
            uncertain: false,
        });
        Ok(())
    }
    /// One bounded physical write, called inside the native startup gate. A
    /// failed/lost write never reissues the original frame from offset zero.
    pub fn write_metadata(&mut self, identity: &OrdinaryRuntimeIdentity) -> io::Result<usize> {
        self.verify_original(identity)?;
        let metadata = self
            .metadata
            .as_mut()
            .ok_or_else(|| invalid("Original metadata owner is unavailable"))?;
        if metadata.uncertain || Instant::now() >= metadata.deadline {
            return Err(invalid("Original metadata input requires recovery"));
        }
        if metadata.awaiting_reply {
            return Ok(0);
        }
        if !metadata.pending_output.is_empty() {
            metadata.uncertain = true;
            return Err(invalid(
                "Unexpected partial startup output preceded another request",
            ));
        }
        if metadata.pending_input.is_empty() {
            let Some(value) = metadata.protocol.input() else {
                return Ok(0);
            };
            metadata.pending_input = serde_json::to_vec(&value).map_err(invalid)?;
            metadata.pending_input.push(b'\n');
            metadata.input_offset = 0;
        }
        metadata.uncertain = true;
        let end = (metadata.input_offset + 16 * 1024).min(metadata.pending_input.len());
        let result = self
            .runner
            .try_write_stdin(&metadata.pending_input[metadata.input_offset..end]);
        match result {
            Ok(n) if n > 0 && n <= end - metadata.input_offset => {
                metadata.input_offset += n;
                metadata.uncertain = false;
                if metadata.input_offset == metadata.pending_input.len() {
                    metadata.pending_input.clear();
                    metadata.input_offset = 0;
                    metadata.awaiting_reply = metadata.protocol.written();
                }
                Ok(n)
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                metadata.uncertain = false;
                Ok(0)
            }
            _ => Err(invalid("Original metadata write could not be confirmed")),
        }
    }
    /// Reads ONLY the owned process's pipes. No API accepts caller-supplied
    /// account/configuration JSON as if it came from this running process.
    pub fn poll_metadata(&mut self, identity: &OrdinaryRuntimeIdentity) -> io::Result<bool> {
        self.verify_original(identity)?;
        let metadata = self
            .metadata
            .as_mut()
            .ok_or_else(|| invalid("Original metadata owner is unavailable"))?;
        if metadata.uncertain || Instant::now() >= metadata.deadline {
            return Err(invalid("Original startup metadata requires recovery"));
        }
        // Sticky before fallible IO/parsing. Only complete success clears it.
        metadata.uncertain = true;
        if self.runner.poll()?.is_some() {
            return Err(invalid("Original startup process exited"));
        }
        for chunk in self.runner.take_stream_chunks() {
            metadata.bytes = metadata
                .bytes
                .checked_add(chunk.bytes.len())
                .ok_or_else(|| invalid("Metadata stream exceeds its bound"))?;
            if metadata.bytes > 1024 * 1024 || chunk.stream != crate::runner::ProcessStream::Stdout
            {
                return Err(invalid(
                    "Startup returned an unsupported or oversized stream",
                ));
            }
            metadata.pending_output.extend(chunk.bytes);
            while let Some(end) = metadata.pending_output.iter().position(|b| *b == b'\n') {
                if end > 256 * 1024 || !metadata.awaiting_reply {
                    return Err(invalid("Startup metadata was uncorrelated or oversized"));
                }
                let line: Vec<_> = metadata.pending_output.drain(..=end).collect();
                let value =
                    crate::ordinary_startup::protocol::parse_unambiguous(&line).map_err(invalid)?;
                metadata.protocol.response(value)?;
                metadata.awaiting_reply = false;
            }
            if metadata.pending_output.len() > 256 * 1024 {
                return Err(invalid("Startup metadata exceeded its line bound"));
            }
        }
        if !metadata.awaiting_reply
            && metadata.pending_input.is_empty()
            && metadata.pending_output.is_empty()
        {
            if let Some(parts) = metadata.protocol.initial_frame() {
                self.prepared_frame = Some(NativeInitialFrame {
                    original: self.identity.clone(),
                    parts,
                });
                self.metadata = None;
                return Ok(true);
            }
            if let Some(observation) = metadata.protocol.observation()? {
                self.observation = Some(observation);
                self.metadata = None;
                return Ok(true);
            }
        }
        metadata.uncertain = false;
        Ok(false)
    }
    pub fn bootstrap_observation(&self) -> Option<&BootstrapObservation> {
        self.observation.as_ref()
    }

    /// The caller must hold its qualified preflight gate for the exact process.
    /// No resume, second thread or caller-supplied native session is accepted.
    pub fn begin_codex_thread(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        input: CodexTurnInput,
    ) -> io::Result<()> {
        self.verify_original(identity)?;
        if self.first_input.claimed
            || self.thread_started
            || self.metadata.is_some()
            || !matches!(self.observation, Some(BootstrapObservation::Codex { .. }))
        {
            return Err(invalid(
                "Original qualified new-session setup is unavailable",
            ));
        }
        self.thread_started = true;
        self.metadata = Some(Metadata {
            protocol: Box::new(codex_thread::CodexThread::new(&self.root, input)?),
            pending_input: Vec::new(),
            input_offset: 0,
            awaiting_reply: false,
            pending_output: Vec::new(),
            bytes: 0,
            deadline: Instant::now() + Duration::from_secs(8),
            uncertain: false,
        });
        Ok(())
    }
    pub fn take_initial_frame(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
    ) -> io::Result<NativeInitialFrame> {
        self.verify_original(identity)?;
        if self.first_input.claimed {
            return Err(invalid("Original frame is already claimed or stopped"));
        }
        self.prepared_frame
            .take()
            .ok_or_else(|| invalid("Original first frame is unavailable; it cannot be recreated"))
    }
    pub fn claim_initial_frame(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        frame: &NativeInitialFrame,
    ) -> io::Result<()> {
        if !frame.original.same_original(identity) {
            return Err(invalid("First frame belongs to a replacement process"));
        }
        self.claim_first_input(identity, frame.bytes())
    }

    /// Freeze the exact initial frame on the same native process before any
    /// admission effect. The returned observation is not a dispatch permit.
    fn claim_first_input(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.verify_original(identity)?;
        if self.first_input.claimed
            || self.metadata.is_some()
            || (self.metadata_started && self.observation.is_none())
            || bytes.is_empty()
            || bytes.len() > 1024 * 1024
        {
            return Err(invalid("The original provider input cannot be claimed"));
        }
        self.first_input.claimed = true;
        self.first_input.frame = bytes.to_vec();
        Ok(())
    }

    /// Called only INSIDE the coordinator's original write_conversation gate.
    /// The coordinator owns the single-use admission/transmission; this second
    /// bound private cursor prevents accidental wrong-runner or wrong-slice IO.
    /// No supplied offset, unclaim, new frame, resume or retry-from-zero exists.
    pub fn write_first_slice(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        bytes: &[u8],
    ) -> io::Result<usize> {
        self.verify_original(identity)?;
        let input = &mut self.first_input;
        let end = input.offset.saturating_add(bytes.len());
        if !input.claimed
            || input.uncertain
            || bytes.is_empty()
            || bytes.len() > 16 * 1024
            || end > input.frame.len()
            || input.frame[input.offset..end] != *bytes
        {
            return Err(invalid(
                "The admitted slice differs from its original process input",
            ));
        }
        input.uncertain = true;
        let result = self.runner.try_write_stdin(bytes);
        match &result {
            Ok(count) if *count > 0 && *count <= bytes.len() => {
                input.offset += count;
                input.uncertain = false;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                input.uncertain = false;
            }
            _ => {}
        }
        result
    }
    pub fn first_input_complete(&self) -> bool {
        self.first_input.claimed
            && !self.first_input.uncertain
            && self.first_input.offset == self.first_input.frame.len()
    }
    /// Irreversible transport fence; it never releases the native writer.
    pub fn fence_input(&mut self) {
        self.first_input.claimed = true;
        self.first_input.uncertain = true;
        if let Some(metadata) = &mut self.metadata {
            metadata.uncertain = true;
        }
    }
    pub fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        self.runner.poll()
    }
    pub fn take_stream_chunks(&mut self) -> VecDeque<OutputChunk> {
        self.runner.take_stream_chunks()
    }
    pub fn close_stdin(&mut self) {
        self.fence_input();
        self.runner.close_stdin();
    }
    pub fn stop_with_stream(
        self,
        grace: Duration,
        sink: &mut impl FnMut(OutputChunk) -> io::Result<()>,
    ) -> io::Result<ProcessOutcome> {
        self.runner.stop_with_stream(grace, sink)
    }
}
// This is only an explicit-environment negative check. Credential/config/file
// confinement and effective account/endpoint qualification remain independent.
// NativeRunner clears inherited variables; arbitrary proxy/auth/runtime-loader
// variables may not enter this initial metadata protocol.
fn clean_metadata_environment(spec: &CommandSpec) -> bool {
    spec.environment.iter().all(|(name, value)| {
        matches!(
            name.to_str(),
            Some("HOME" | "PATH" | "LANG" | "LC_ALL" | "GIT_TERMINAL_PROMPT" | "TMPDIR")
        ) && value.to_str().is_some_and(|v| !v.contains('\0'))
    })
}
fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
#[path = "ordinary_runtime_owner_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "ordinary_endpoint_fileport_probe.rs"]
mod endpoint_fileport_probe;

#[cfg(test)]
#[path = "ordinary_runtime_cleanup_tests.rs"]
mod cleanup_tests;

#[path = "ordinary_runtime_retained_cleanup.rs"]
mod retained_cleanup;
