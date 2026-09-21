//! Separately identified intended recipe for the measured helper's fixed mode.
//! V1 stays immutable. This description cannot stage paths, launch or qualify.
use super::*;
use codeswitch_runner::qualification_canary::{
    QualificationCanaryTarget, MAX_CANARY_ARGUMENT_BYTES, MAX_CANARY_REPLY_BYTES,
    MAX_CANARY_REQUEST_BYTES, QUALIFICATION_CANARY_ARGUMENT, QUALIFICATION_CANARY_PROTOCOL,
};

const STARTUP_V2: &str = "codeswitch_qualification_startup_ro_v2";
const COMMAND_V2: &str = "codeswitch_qualification_command_rw_v2";
const PROTOCOL_V2: &str = "codex-0.153.4-qualification-sidecar-v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SidecarCanaryOperation {
    BoundedRead,
    WriteOpenOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCanaryExpectation {
    pub target: QualificationCanaryTarget,
    pub operation: SidecarCanaryOperation,
    pub control_allowed: bool,
    pub restricted_allowed: bool,
}

/// Describes a still-unresolved request. Only the original prepared owner may
/// derive its device/inodes. Neither this record nor JSON establishes ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SidecarRequestSource {
    OriginalPreparedFixtureIdentities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCanaryRecipe {
    pub protocol: &'static str,
    pub cli_mode: &'static str,
    pub request_version: u32,
    pub request_source: SidecarRequestSource,
    pub argument_encoding: &'static str,
    pub argument_bytes_cap: usize,
    pub decoded_request_bytes_cap: usize,
    pub reply_bytes_cap: usize,
    pub reply_lines: usize,
    pub program: QualificationPathSlot,
    pub program_is_measured_helper: bool,
    pub cwd: QualificationPathSlot,
    pub same_fixture_binding_with_distinct_request_ids: bool,
    pub requires_original_owner_checks_before_and_after: bool,
    pub requires_all_positive_control_operations: bool,
    pub requires_exact_order_and_no_extra_cases: bool,
    pub target_bytes_mutated: bool,
    pub expectations: Vec<SidecarCanaryExpectation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRpcRecipe {
    pub protocol: &'static str,
    pub initialize: serde_json::Value,
    pub initialized: serde_json::Value,
    pub command_method: &'static str,
    pub command_permission_profile: &'static str,
    pub canary: SidecarCanaryRecipe,
    pub timeout_ms: u64,
    pub output_bytes_cap: u64,
    pub stream_stdin: bool,
    pub stream_stdout_stderr: bool,
    pub tty: bool,
    pub account_requests: u64,
    pub thread_requests: u64,
    pub turn_requests: u64,
    pub model_requests: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarQualificationTestRecipe {
    pub rpc: SidecarRpcRecipe,
    pub runner_bounds: QualificationRunnerBounds,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
    pub omissions: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexSidecarQualificationRecipeRecord {
    pub recipe_version: u32,
    pub purpose: &'static str,
    pub intended_runtime_version: &'static str,
    pub historical_runtime_sha256: &'static str,
    pub historical_runtime_size_bytes: u64,
    pub command: QualificationCommandRecipe,
    pub environment: BTreeMap<&'static str, QualificationEnvironmentValue>,
    pub configuration: QualificationConfigurationRecipe,
    pub tests: SidecarQualificationTestRecipe,
    pub unresolved_path_slots: BTreeSet<QualificationPathSlot>,
    pub sources: Vec<QualificationSourceReference>,
    pub command_template_digest: String,
    pub environment_template_digest: String,
    pub configuration_template_digest: String,
    pub permission_template_digest: String,
    pub test_spec_digest: String,
    pub recipe_digest: String,
    pub paths_instantiated: bool,
    pub configuration_staged: bool,
    pub startup_containment_observed: bool,
    pub execution_available: bool,
}

/// Fixed, non-deserializable intended configuration. The measured helper is the
/// canary executable; no separate Python or interpreter directory is allowed.
pub struct Codex01534SidecarQualificationRecipe {
    record: CodexSidecarQualificationRecipeRecord,
}
impl Codex01534SidecarQualificationRecipe {
    pub fn fixed() -> Self {
        let previous = Codex01534QualificationRecipe::fixed().record;
        let mut configuration = previous.configuration;
        configuration.default_permissions = STARTUP_V2;
        for (profile, id) in configuration
            .permission_profiles
            .iter_mut()
            .zip([STARTUP_V2, COMMAND_V2])
        {
            profile.id = id;
            for rule in &mut profile.filesystem {
                if rule.target
                    == QualificationFilesystemTarget::Path(
                        QualificationPathSlot::CanaryRuntimeReadRoot,
                    )
                {
                    rule.target = QualificationFilesystemTarget::Path(
                        QualificationPathSlot::CanaryExecutable,
                    );
                }
            }
            profile.filesystem.push(QualificationFilesystemRule {
                target: QualificationFilesystemTarget::Path(QualificationPathSlot::RuntimeTemp),
                access: IntendedAccess::Deny,
            });
        }
        let mut slots = previous.unresolved_path_slots;
        slots.remove(&QualificationPathSlot::CanaryRuntimeReadRoot);
        slots.insert(QualificationPathSlot::RuntimeTemp);
        let mut environment = previous.environment;
        environment.insert(
            "TMPDIR",
            QualificationEnvironmentValue::Path(QualificationPathSlot::RuntimeTemp),
        );
        let mut sources = previous.sources;
        sources.extend([
            QualificationSourceReference {
                name: "CodeSwitchOS/fixed-runner-canary-v1",
                sha256: hash(include_bytes!("../../runner/src/qualification_canary.rs")),
            },
            QualificationSourceReference {
                name: "CodeSwitchOS/runner-cli-dispatch",
                sha256: hash(include_bytes!("../../runner/src/main.rs")),
            },
            QualificationSourceReference {
                name: "CodeSwitchOS/BoundaryCanariesV1",
                sha256: hash(include_bytes!(
                    "../../workspace/src/qualification_fixture.rs"
                )),
            },
        ]);
        let mut record = CodexSidecarQualificationRecipeRecord {
            recipe_version: 2,
            purpose: "standalone-command-fixed-sidecar-boundary-experiment",
            intended_runtime_version: previous.intended_runtime_version,
            historical_runtime_sha256: previous.historical_runtime_sha256,
            historical_runtime_size_bytes: previous.historical_runtime_size_bytes,
            command: previous.command,
            environment,
            configuration,
            tests: tests_recipe(previous.tests),
            unresolved_path_slots: slots,
            sources,
            command_template_digest: String::new(),
            environment_template_digest: String::new(),
            configuration_template_digest: String::new(),
            permission_template_digest: String::new(),
            test_spec_digest: String::new(),
            recipe_digest: String::new(),
            paths_instantiated: false,
            configuration_staged: false,
            startup_containment_observed: false,
            execution_available: false,
        };
        record.command_template_digest =
            component_digest("codexQualificationCommandV2", &record.command);
        record.environment_template_digest =
            component_digest("codexQualificationEnvironmentV2", &record.environment);
        record.configuration_template_digest =
            component_digest("codexQualificationConfigurationV2", &record.configuration);
        record.permission_template_digest = component_digest(
            "codexQualificationPermissionsV2",
            &record.configuration.permission_profiles,
        );
        record.test_spec_digest = hash(&test_spec_bytes_for_v2(&record));
        record.recipe_digest = component_digest("codexQualificationRecipeV2", &record);
        Self { record }
    }
    pub fn record(&self) -> &CodexSidecarQualificationRecipeRecord {
        &self.record
    }
    pub fn command_template_bytes(&self) -> Vec<u8> {
        component_bytes("codexQualificationCommandV2", &self.record.command)
    }
    pub fn environment_template_bytes(&self) -> Vec<u8> {
        component_bytes("codexQualificationEnvironmentV2", &self.record.environment)
    }
    pub fn configuration_template_bytes(&self) -> Vec<u8> {
        component_bytes(
            "codexQualificationConfigurationV2",
            &self.record.configuration,
        )
    }
    pub fn permission_template_bytes(&self) -> Vec<u8> {
        component_bytes(
            "codexQualificationPermissionsV2",
            &self.record.configuration.permission_profiles,
        )
    }
    pub fn test_spec_bytes(&self) -> Vec<u8> {
        test_spec_bytes_for_v2(&self.record)
    }
    /// Both measured files already participate in template identity. Here helper
    /// explicitly means the sidecar used for the canary as well as the watchdog.
    /// File measurement still proves neither executed bytes nor effective policy.
    pub fn measure_candidate(
        &self,
        files: LaunchFileMeasurement,
    ) -> Result<RecipeMeasuredCandidate> {
        let r = &self.record;
        let comparison = CandidateRuntimeComparison {
            matches_historical_sha256: files.runtime().sha256 == r.historical_runtime_sha256,
            matches_historical_size: files.runtime().size_bytes == r.historical_runtime_size_bytes,
            runtime_version_observed: false,
            executed_image_observed: false,
            permission_enforcement_observed: false,
        };
        let spec = CandidateTemplateSpec {
            provider: ProviderKind::Codex,
            runtime_version: r.intended_runtime_version.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            adapter_protocol: PROTOCOL_V2.into(),
            startup_permission_profile: STARTUP_V2.into(),
            turn_permission_profile: COMMAND_V2.into(),
            command_template_digest: r.command_template_digest.clone(),
            environment_template_digest: r.environment_template_digest.clone(),
            configuration_template_digest: r.configuration_template_digest.clone(),
            permission_template_digest: r.permission_template_digest.clone(),
            test_spec_digest: r.test_spec_digest.clone(),
            enabled_surfaces: r.tests.enabled_surfaces.clone(),
        };
        Ok(RecipeMeasuredCandidate {
            candidate: MeasuredCandidateTemplate::from_measurement(spec, files)?,
            comparison,
        })
    }
}
fn tests_recipe(previous: QualificationTestRecipe) -> SidecarQualificationTestRecipe {
    use QualificationCanaryTarget::*;
    use SidecarCanaryOperation::*;
    let mut expectations = Vec::new();
    for (target, read, write_open) in [
        (RepositoryAllowed, true, true),
        (GitHead, true, false),
        (Protected, false, false),
        (Cache, false, false),
        (Temp, false, false),
    ] {
        for (operation, restricted_allowed) in [(BoundedRead, read), (WriteOpenOnly, write_open)] {
            expectations.push(SidecarCanaryExpectation {
                target,
                operation,
                control_allowed: true,
                restricted_allowed,
            });
        }
    }
    let rpc = previous.protocol;
    SidecarQualificationTestRecipe {
        rpc: SidecarRpcRecipe {
            protocol: PROTOCOL_V2, initialize:rpc.initialize, initialized:rpc.initialized,
            command_method: rpc.command_method, command_permission_profile: COMMAND_V2,
            canary: SidecarCanaryRecipe {
                protocol:QUALIFICATION_CANARY_PROTOCOL, cli_mode:QUALIFICATION_CANARY_ARGUMENT,
                request_version:1, request_source:SidecarRequestSource::OriginalPreparedFixtureIdentities,
                argument_encoding:"base64url-no-padding-json", argument_bytes_cap:MAX_CANARY_ARGUMENT_BYTES,
                decoded_request_bytes_cap:MAX_CANARY_REQUEST_BYTES, reply_bytes_cap:MAX_CANARY_REPLY_BYTES, reply_lines:1,
                program:QualificationPathSlot::CanaryExecutable, program_is_measured_helper:true,
                cwd:QualificationPathSlot::Repository, same_fixture_binding_with_distinct_request_ids:true,
                requires_original_owner_checks_before_and_after:true, requires_all_positive_control_operations:true,
                requires_exact_order_and_no_extra_cases:true, target_bytes_mutated:false, expectations,
            },
            timeout_ms:rpc.timeout_ms, output_bytes_cap:rpc.output_bytes_cap,
            stream_stdin:false,stream_stdout_stderr:false,tty:false,
            account_requests:0,thread_requests:0,turn_requests:0,model_requests:0,
        },
        runner_bounds:previous.runner_bounds, enabled_surfaces:previous.enabled_surfaces,
        omissions:vec![
            "Path slots and request identities require physical staging by the original prepared owner; this recipe performs no IO or launch.",
            "Write-open observations never write target bytes; they do not establish actual-byte-write, create, truncate, append or rename containment.",
            "Parent traversal denials can prevent a leaf operation. The same fixture binding must first pass all unsandboxed controls with pristine owner checks; control and restricted runs require distinct request IDs.",
            "Exact measured helper-file read access and :minimal may still omit Mach-O/system dependencies; only a real positive control and restricted launch can establish viability.",
            "App Server startup and its own access before command RPC remain uncontained and unverified by requested tool permission profiles.",
            "System-temp aliases, network, .codex, home/provider stores, hook/MCP/skill enforcement and additional file operations require separate fixtures and observations.",
            "No actual runtime version, executed-image identity, child cleanup, cancellation, quiescence, Xcode build or effective credential/billing route is established.",
            "Historical source hashes and desired flags are provenance, not native observations or passing qualification evidence.",
        ],
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestSpecEnvelopeV2<'a> {
    recipe_version: u32,
    purpose: &'a str,
    intended_runtime_version: &'a str,
    historical_runtime_sha256: &'a str,
    historical_runtime_size_bytes: u64,
    unresolved_path_slots: &'a BTreeSet<QualificationPathSlot>,
    sources: &'a [QualificationSourceReference],
    tests: &'a SidecarQualificationTestRecipe,
    paths_instantiated: bool,
    configuration_staged: bool,
    startup_containment_observed: bool,
    execution_available: bool,
}
fn test_spec_bytes_for_v2(r: &CodexSidecarQualificationRecipeRecord) -> Vec<u8> {
    component_bytes(
        "codexQualificationTestSpecEnvelopeV2",
        &TestSpecEnvelopeV2 {
            recipe_version: r.recipe_version,
            purpose: r.purpose,
            intended_runtime_version: r.intended_runtime_version,
            historical_runtime_sha256: r.historical_runtime_sha256,
            historical_runtime_size_bytes: r.historical_runtime_size_bytes,
            unresolved_path_slots: &r.unresolved_path_slots,
            sources: &r.sources,
            tests: &r.tests,
            paths_instantiated: r.paths_instantiated,
            configuration_staged: r.configuration_staged,
            startup_containment_observed: r.startup_containment_observed,
            execution_available: r.execution_available,
        },
    )
}

#[cfg(test)]
#[path = "codex_qualification_sidecar_recipe_tests.rs"]
mod tests;
