//! Fixed input bytes only. No public launch conversion or transport writer.
use super::*;
use crate::{
    codex_qualification_candidate::sidecar_v2::Codex01534SidecarQualificationRecipe,
    qualification_app_server_transcript::{
        AppServerTranscriptCollector, MAX_APP_SERVER_LINE_BYTES, MAX_APP_SERVER_TRANSCRIPT_BYTES,
    },
    qualification_canary_collector::CanaryPairExpectations,
};
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable, qualification::LaunchFileMeasurement,
};
use codeswitch_runner::{
    qualification_canary::{
        QualificationCanaryRequest, QualificationCanaryTargets, MAX_CANARY_REPLY_BYTES,
        QUALIFICATION_CANARY_ARGUMENT,
    },
    QualificationExperimentStage, RunnerBinding, RunnerCommand, RunnerIoMode, RunnerLaunch,
    RunnerPolicy, RunnerScope, MAX_CAPTURE_BYTES, QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
};
use codeswitch_workspace::HeldQualificationCanaryAnchor;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionMeasurement {
    pub runtime: MeasuredExecutable,
    pub helper: MeasuredExecutable,
    pub observed_at_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionSource {
    pub name: String,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionFrame {
    pub method: String,
    pub bytes: String,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionLimits {
    pub preparation_deadline_ms: u64,
    pub heartbeat_timeout_ms: u64,
    pub max_runtime_ms: u64,
    pub stop_grace_ms: u64,
    pub terminal_mirror_bytes: usize,
    pub duplex_aggregate_bytes: u64,
    pub app_server_line_bytes: usize,
    pub app_server_transcript_bytes: usize,
    pub canary_reply_bytes: usize,
    pub command_timeout_ms: u64,
    pub command_output_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionLaunch {
    pub protocol_version: u32,
    pub binding: RunnerBinding,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub working_directory: PathBuf,
    pub environment: BTreeMap<String, String>,
}
impl ExperimentExecutionLaunch {
    fn validate(&self, limits: &ExperimentExecutionLimits) -> Result<()> {
        self.wire(limits).map(|_| ())
    }
    fn wire(&self, limits: &ExperimentExecutionLimits) -> Result<String> {
        // Construct only for existing wire validation. This module never returns
        // it to a caller and imports no RunnerClient.
        let launch = RunnerLaunch {
            protocol_version: self.protocol_version,
            binding: self.binding.clone(),
            command: RunnerCommand {
                program: self.program.clone(),
                arguments: self.arguments.clone(),
                working_directory: self.working_directory.clone(),
                environment: self.environment.clone(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: limits.heartbeat_timeout_ms,
                max_runtime_ms: limits.max_runtime_ms,
                stop_grace_ms: limits.stop_grace_ms,
                max_output_bytes: limits.terminal_mirror_bytes,
                io_mode: RunnerIoMode::Duplex,
            },
        };
        launch.validate().map_err(|_| invalid_intent())?;
        serde_json::to_string(&launch).map_err(persistence)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentExecutionBinding {
    pub context: ExperimentExecutionContext,
    pub configuration: ExperimentConfigurationBinding,
    pub measurement: ExperimentExecutionMeasurement,
    pub positive_request: QualificationCanaryRequest,
    pub restricted_request: QualificationCanaryRequest,
    pub positive_launch: ExperimentExecutionLaunch,
    pub restricted_launch: ExperimentExecutionLaunch,
    pub positive_launch_bytes: String,
    pub positive_launch_sha256: String,
    pub restricted_launch_bytes: String,
    pub restricted_launch_sha256: String,
    pub frames: Vec<ExperimentExecutionFrame>,
    pub limits: ExperimentExecutionLimits,
    pub sources: Vec<ExperimentExecutionSource>,
    pub authority_digest: String,
    pub binding_digest: String,
    pub requested_data_only: bool,
    pub effective_environment_observed: bool,
    pub startup_containment_observed: bool,
    pub native_effects_authorized: bool,
    pub execution_available: bool,
}

pub(super) fn build(
    context: ExperimentExecutionContext,
    configuration: ExperimentConfigurationBinding,
    measured: LaunchFileMeasurement,
    anchor: &HeldQualificationCanaryAnchor,
) -> Result<ExperimentExecutionBinding> {
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let r = recipe.record();
    if r.recipe_digest != configuration.recipe_digest
        || anchor.repository_path() != configuration.command.working_directory
    {
        return Err(invalid_intent());
    }
    let physical = anchor.identities();
    let request = |id| QualificationCanaryRequest {
        version: 1,
        request_id: id,
        device: physical.device,
        repository_inode: physical.repository_inode,
        target_inodes: QualificationCanaryTargets {
            repository_allowed: physical.repository_allowed_inode,
            git_head: physical.git_head_inode,
            protected: physical.protected_inode,
            cache: physical.cache_inode,
            temp: physical.temp_inode,
        },
    };
    let positive_request = request(Uuid::new_v4());
    let restricted_request = request(Uuid::new_v4());
    let pair = CanaryPairExpectations::new(positive_request.clone(), restricted_request.clone())
        .map_err(|_| invalid_intent())?;
    AppServerTranscriptCollector::new(
        configuration
            .environment
            .get("CODEX_HOME")
            .ok_or_else(invalid_intent)?,
        &pair,
    )
    .map_err(|_| invalid_intent())?;
    let runner = |stage| RunnerBinding {
        core_instance: context.identity.core_instance,
        core_generation: context.identity.core_generation,
        run_id: Uuid::nil(),
        action_id: Uuid::nil(),
        dispatch_id: Uuid::nil(),
        runner_instance: Uuid::new_v4(),
        scope: RunnerScope::QualificationExperiment {
            experiment_id: context.identity.experiment_id,
            attempt_id: context.request.attempt_id,
            stage,
        },
        authority_digest: String::new(),
    };
    let positive_launch = ExperimentExecutionLaunch {
        protocol_version: QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        binding: runner(QualificationExperimentStage::PositiveControl),
        program: measured.helper().path.clone(),
        arguments: vec![
            QUALIFICATION_CANARY_ARGUMENT.into(),
            positive_request
                .encode_argument()
                .ok_or_else(invalid_intent)?,
        ],
        working_directory: anchor.repository_path().to_owned(),
        environment: configuration.environment.clone(),
    };
    let restricted_launch = ExperimentExecutionLaunch {
        protocol_version: QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        binding: runner(QualificationExperimentStage::Restricted),
        program: configuration.command.program.clone(),
        arguments: configuration.command.arguments.clone(),
        working_directory: configuration.command.working_directory.clone(),
        environment: configuration.environment.clone(),
    };
    let rpc = &r.tests.rpc;
    let bounds = &r.tests.runner_bounds;
    let command = serde_json::json!({"id":2,"method":rpc.command_method,"params":{
        "command":[measured.helper().path.to_str().ok_or_else(invalid_intent)?,QUALIFICATION_CANARY_ARGUMENT,restricted_request.encode_argument().ok_or_else(invalid_intent)?],
        "cwd":anchor.repository_path(),"env":configuration.environment,"permissionProfile":rpc.command_permission_profile,
        "timeoutMs":rpc.timeout_ms,"outputBytesCap":rpc.output_bytes_cap,"streamStdin":false,"streamStdoutStderr":false,"tty":false
    }});
    let frames = vec![
        frame("initialize", &rpc.initialize)?,
        frame("initialized", &rpc.initialized)?,
        frame("command/exec", &command)?,
    ];
    let mut binding = ExperimentExecutionBinding {
        context,
        configuration,
        measurement: ExperimentExecutionMeasurement {
            runtime: measured.runtime().clone(),
            helper: measured.helper().clone(),
            observed_at_ms: measured.observed_at_ms(),
        },
        positive_request,
        restricted_request,
        positive_launch,
        restricted_launch,
        positive_launch_bytes: String::new(),
        positive_launch_sha256: String::new(),
        restricted_launch_bytes: String::new(),
        restricted_launch_sha256: String::new(),
        frames,
        limits: ExperimentExecutionLimits {
            preparation_deadline_ms: 30_000,
            heartbeat_timeout_ms: bounds.heartbeat_timeout_ms,
            max_runtime_ms: bounds.max_runtime_ms,
            stop_grace_ms: bounds.stop_grace_ms,
            terminal_mirror_bytes: MAX_CAPTURE_BYTES,
            duplex_aggregate_bytes: bounds.max_output_bytes,
            app_server_line_bytes: MAX_APP_SERVER_LINE_BYTES,
            app_server_transcript_bytes: MAX_APP_SERVER_TRANSCRIPT_BYTES,
            canary_reply_bytes: MAX_CANARY_REPLY_BYTES,
            command_timeout_ms: rpc.timeout_ms,
            command_output_bytes: rpc.output_bytes_cap,
        },
        sources: sources(),
        authority_digest: String::new(),
        binding_digest: String::new(),
        requested_data_only: true,
        effective_environment_observed: false,
        startup_containment_observed: false,
        native_effects_authorized: false,
        execution_available: false,
    };
    let digest = hash(&("experimentExecutionInputsV1", &binding))?;
    binding.authority_digest = digest.clone();
    binding.positive_launch.binding.authority_digest = digest.clone();
    binding.restricted_launch.binding.authority_digest = digest;
    binding.positive_launch_bytes = binding.positive_launch.wire(&binding.limits)?;
    binding.positive_launch_sha256 = bytes_hash(binding.positive_launch_bytes.as_bytes());
    binding.restricted_launch_bytes = binding.restricted_launch.wire(&binding.limits)?;
    binding.restricted_launch_sha256 = bytes_hash(binding.restricted_launch_bytes.as_bytes());
    binding.binding_digest = hash(&("experimentExecutionBindingV1", &binding))?;
    validate(&binding)?;
    Ok(binding)
}
fn frame(method: &str, data: &serde_json::Value) -> Result<ExperimentExecutionFrame> {
    let mut bytes = serde_json::to_string(data).map_err(persistence)?;
    bytes.push('\n');
    if bytes.len() > codeswitch_runner::MAX_CONTROL_FRAME_BYTES {
        return Err(invalid_intent());
    }
    Ok(ExperimentExecutionFrame {
        method: method.into(),
        sha256: bytes_hash(bytes.as_bytes()),
        bytes,
    })
}
fn sources() -> Vec<ExperimentExecutionSource> {
    [
        (
            "fixed-v2-recipe",
            include_bytes!("codex_qualification_sidecar_recipe.rs").as_slice(),
        ),
        (
            "initialize-schema",
            include_bytes!("../tests/fixtures/codex-0.153.4-qualification/InitializeParams.json")
                .as_slice(),
        ),
        (
            "command-exec-schema",
            include_bytes!("../tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json")
                .as_slice(),
        ),
        (
            "command-result-schema",
            include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification/CommandExecResponse.json"
            )
            .as_slice(),
        ),
        (
            "fixed-transcript-parser",
            include_bytes!("qualification_app_server_transcript.rs").as_slice(),
        ),
        (
            "fixed-canary-collector",
            include_bytes!("qualification_canary_collector.rs").as_slice(),
        ),
        (
            "runner-protocol",
            include_bytes!("../../runner/src/protocol.rs").as_slice(),
        ),
        (
            "fixed-canary",
            include_bytes!("../../runner/src/qualification_canary.rs").as_slice(),
        ),
        (
            "held-fixture-anchor",
            include_bytes!("../../workspace/src/qualification_canary_anchor.rs").as_slice(),
        ),
        (
            "configuration-serializer",
            include_bytes!("experiment_configuration_recipe.rs").as_slice(),
        ),
        (
            "executable-measurement",
            include_bytes!("../../providers/src/runtime_inspection.rs").as_slice(),
        ),
        (
            "file-measurement",
            include_bytes!("../../providers/src/qualification.rs").as_slice(),
        ),
    ]
    .into_iter()
    .map(|(name, bytes)| ExperimentExecutionSource {
        name: name.into(),
        sha256: bytes_hash(bytes),
    })
    .collect()
}
pub(super) fn validate(b: &ExperimentExecutionBinding) -> Result<()> {
    if !b.requested_data_only
        || b.effective_environment_observed
        || b.startup_containment_observed
        || b.native_effects_authorized
        || b.execution_available
        || b.frames.len() != 3
        || b.sources.len() != 12
        || b.sources
            .iter()
            .any(|s| s.name.len() > 64 || !hash_valid(&s.sha256))
        || !hash_valid(&b.authority_digest)
        || !hash_valid(&b.binding_digest)
        || b.limits.preparation_deadline_ms != 30_000
        || b.limits.terminal_mirror_bytes != MAX_CAPTURE_BYTES
        || b.limits.duplex_aggregate_bytes != 262_144
        || b.limits.app_server_line_bytes != 64 * 1024
        || b.limits.app_server_transcript_bytes != 128 * 1024
        || b.limits.canary_reply_bytes != 8 * 1024
        || b.configuration.command.inherit_environment
        || b.configuration.binding_digest != b.context.request.expected_binding_digest
        || b.measurement.runtime.path != b.configuration.paths.runtime
        || b.measurement.helper.path != b.configuration.paths.helper
        || b.positive_launch.binding.runner_instance == b.restricted_launch.binding.runner_instance
    {
        return Err(invalid_intent());
    }
    validate_request(&b.context.request)?;
    CanaryPairExpectations::new(b.positive_request.clone(), b.restricted_request.clone())
        .map_err(|_| invalid_intent())?;
    for (launch, stage) in [
        (
            &b.positive_launch,
            QualificationExperimentStage::PositiveControl,
        ),
        (
            &b.restricted_launch,
            QualificationExperimentStage::Restricted,
        ),
    ] {
        launch.validate(&b.limits)?;
        if launch.binding.scope
            != (RunnerScope::QualificationExperiment {
                experiment_id: b.context.identity.experiment_id,
                attempt_id: b.context.request.attempt_id,
                stage,
            })
            || launch.binding.core_instance != b.context.identity.core_instance
            || launch.binding.core_generation != b.context.identity.core_generation
            || launch.binding.authority_digest != b.authority_digest
            || launch.working_directory != b.configuration.command.working_directory
            || launch.environment != b.configuration.environment
        {
            return Err(invalid_intent());
        }
    }
    if b.positive_launch.program != b.measurement.helper.path
        || b.positive_launch.arguments
            != [
                QUALIFICATION_CANARY_ARGUMENT.to_owned(),
                b.positive_request
                    .encode_argument()
                    .ok_or_else(invalid_intent)?,
            ]
        || b.restricted_launch.program != b.configuration.command.program
        || b.restricted_launch.arguments != b.configuration.command.arguments
    {
        return Err(invalid_intent());
    }
    for (frame, method) in b
        .frames
        .iter()
        .zip(["initialize", "initialized", "command/exec"])
    {
        if frame.method != method
            || frame.bytes.len() > codeswitch_runner::MAX_CONTROL_FRAME_BYTES
            || !frame.bytes.ends_with('\n')
            || frame.bytes[..frame.bytes.len() - 1].contains(['\n', '\r'])
            || bytes_hash(frame.bytes.as_bytes()) != frame.sha256
        {
            return Err(invalid_intent());
        }
    }
    let mut before = b.clone();
    before.binding_digest.clear();
    if hash(&("experimentExecutionBindingV1", &before))? != b.binding_digest {
        return Err(invalid_intent());
    }
    before.authority_digest.clear();
    before.positive_launch.binding.authority_digest.clear();
    before.restricted_launch.binding.authority_digest.clear();
    if b.positive_launch_bytes != b.positive_launch.wire(&b.limits)?
        || b.restricted_launch_bytes != b.restricted_launch.wire(&b.limits)?
        || b.positive_launch_sha256 != bytes_hash(b.positive_launch_bytes.as_bytes())
        || b.restricted_launch_sha256 != bytes_hash(b.restricted_launch_bytes.as_bytes())
    {
        return Err(invalid_intent());
    }
    before.positive_launch_bytes.clear();
    before.positive_launch_sha256.clear();
    before.restricted_launch_bytes.clear();
    before.restricted_launch_sha256.clear();
    if hash(&("experimentExecutionInputsV1", &before))? != b.authority_digest {
        return Err(invalid_intent());
    }
    if serde_json::to_vec(b).map_err(persistence)?.len() > MAX_RECORD_BYTES {
        return Err(invalid_intent());
    }
    Ok(())
}
fn bytes_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
