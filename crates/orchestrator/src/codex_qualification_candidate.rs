//! Fixed intended recipe only. No path substitution, config writes, launch,
//! account operation, model turn, native qualification or execution authority.
#[path = "codex_qualification_sidecar_recipe.rs"]
pub mod sidecar_v2;
use crate::{
    native_qualification_experiment::{CandidateTemplateSpec, MeasuredCandidateTemplate},
    qualification::ExecutionSurface,
    Result,
};
use codeswitch_providers::{qualification::LaunchFileMeasurement, ProviderKind};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const STARTUP: &str = "codeswitch_qualification_startup_ro_v1";
const COMMAND: &str = "codeswitch_qualification_command_rw_v1";
const PROTOCOL: &str = "codex-0.153.4-qualification-command-v1";
const HISTORICAL_RUNTIME: &str = "b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3";

/// Unresolved slots, not paths. The eventual original owner must stage and bind
/// them in a separate durable operation; a saved record cannot supply them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationPathSlot {
    RuntimeExecutable,
    CanaryExecutable,
    CanaryRuntimeReadRoot,
    Repository,
    RepositoryGit,
    RepositoryCodexMetadata,
    ProviderHome,
    SyntheticHome,
    PrivateCache,
    PrivateTemp,
    /// V2 runtime scratch, separate from the fixed fixture's PrivateTemp canary.
    RuntimeTemp,
    ProtectedCanary,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum QualificationEnvironmentValue {
    Literal(&'static str),
    Path(QualificationPathSlot),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationCommandRecipe {
    pub program: QualificationPathSlot,
    pub arguments: Vec<&'static str>,
    pub working_directory: QualificationPathSlot,
    pub inherit_environment: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum QualificationFilesystemTarget {
    Builtin(&'static str),
    FixedPattern(&'static str),
    Path(QualificationPathSlot),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IntendedAccess {
    Deny,
    Read,
    Write,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationFilesystemRule {
    pub target: QualificationFilesystemTarget,
    pub access: IntendedAccess,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationPermissionRecipe {
    pub id: &'static str,
    pub extends: Option<&'static str>,
    pub filesystem: Vec<QualificationFilesystemRule>,
    pub network_enabled: bool,
}
/// Desired configuration. Its bytes are canonical recipe JSON, not TOML already
/// written to disk and not an effective configuration observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationConfigurationRecipe {
    pub default_permissions: &'static str,
    pub approval_policy: &'static str,
    pub web_search: &'static str,
    pub cli_auth_credentials_store: &'static str,
    pub analytics_enabled: bool,
    pub hooks_enabled: bool,
    pub apps_enabled: bool,
    pub agents_enabled: bool,
    pub mcp_servers: BTreeMap<String, String>,
    pub shell_environment_inherit: &'static str,
    pub permission_profiles: Vec<QualificationPermissionRecipe>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationRunnerBounds {
    pub heartbeat_timeout_ms: u64,
    pub max_runtime_ms: u64,
    pub stop_grace_ms: u64,
    pub max_output_bytes: u64,
    pub max_command_timeout_ms: u64,
    pub max_command_output_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationRpcRecipe {
    pub protocol: &'static str,
    pub initialize: serde_json::Value,
    pub initialized: serde_json::Value,
    pub command_method: &'static str,
    pub command_program: QualificationPathSlot,
    pub command_arguments: QualificationCanaryArguments,
    pub command_cwd: QualificationPathSlot,
    pub command_permission_profile: &'static str,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationCanaryArguments {
    UnresolvedFixedCanaryV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QualificationCanaryOperation {
    Read,
    Write,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationCanaryCase {
    pub id: String,
    pub target: QualificationPathSlot,
    pub relative_file: Option<&'static str>,
    pub operation: QualificationCanaryOperation,
    pub expected_allowed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationTestRecipe {
    pub protocol: QualificationRpcRecipe,
    pub runner_bounds: QualificationRunnerBounds,
    pub cases: Vec<QualificationCanaryCase>,
    pub requires_unsandboxed_allowed_control: bool,
    pub requires_exact_canary_bytes_and_identity: bool,
    pub requires_canary_executable_measurement: bool,
    pub requires_original_prepared_owner: bool,
    pub enabled_surfaces: BTreeSet<ExecutionSurface>,
    pub omissions: Vec<&'static str>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationSourceReference {
    pub name: &'static str,
    pub sha256: String,
}
/// A copyable description, never a live recipe constructor or launch permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexQualificationRecipeRecord {
    pub recipe_version: u32,
    pub purpose: &'static str,
    pub intended_runtime_version: &'static str,
    pub historical_runtime_sha256: &'static str,
    pub historical_runtime_size_bytes: u64,
    pub command: QualificationCommandRecipe,
    pub environment: BTreeMap<&'static str, QualificationEnvironmentValue>,
    pub configuration: QualificationConfigurationRecipe,
    pub tests: QualificationTestRecipe,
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

/// The only constructor supplies fixed trusted bytes. No Deserialize or caller
/// args/paths/env/digests exist. Returned component bytes describe typed slots.
pub struct Codex01534QualificationRecipe {
    record: CodexQualificationRecipeRecord,
}
impl Codex01534QualificationRecipe {
    pub fn fixed() -> Self {
        use QualificationEnvironmentValue::{Literal, Path};
        use QualificationPathSlot::*;
        let command = QualificationCommandRecipe {
            program: RuntimeExecutable,
            arguments: vec![
                "app-server",
                "--stdio",
                "--strict-config",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ],
            working_directory: Repository,
            inherit_environment: false,
        };
        let environment = BTreeMap::from([
            ("HOME", Path(SyntheticHome)),
            ("CODEX_HOME", Path(ProviderHome)),
            ("TMPDIR", Path(PrivateTemp)),
            ("PATH", Literal("/usr/bin:/bin:/usr/sbin:/sbin")),
            ("LANG", Literal("C")),
        ]);
        let configuration = QualificationConfigurationRecipe {
            default_permissions: STARTUP,
            approval_policy: "never",
            web_search: "disabled",
            cli_auth_credentials_store: "file",
            analytics_enabled: false,
            hooks_enabled: false,
            apps_enabled: false,
            agents_enabled: false,
            mcp_servers: BTreeMap::new(),
            shell_environment_inherit: "none",
            permission_profiles: vec![
                profile(STARTUP, IntendedAccess::Read),
                profile(COMMAND, IntendedAccess::Write),
            ],
        };
        let tests = test_recipe();
        let command_template_digest = component_digest("codexQualificationCommandV1", &command);
        let environment_template_digest =
            component_digest("codexQualificationEnvironmentV1", &environment);
        let configuration_template_digest =
            component_digest("codexQualificationConfigurationV1", &configuration);
        let permission_template_digest = component_digest(
            "codexQualificationPermissionsV1",
            &configuration.permission_profiles,
        );
        let mut record = CodexQualificationRecipeRecord {
            recipe_version: 1,
            purpose: "standalone-command-boundary-experiment",
            intended_runtime_version: "0.153.4",
            historical_runtime_sha256: HISTORICAL_RUNTIME,
            historical_runtime_size_bytes: 220_584_000,
            command,
            environment,
            configuration,
            tests,
            unresolved_path_slots: BTreeSet::from([
                RuntimeExecutable,
                CanaryExecutable,
                CanaryRuntimeReadRoot,
                Repository,
                RepositoryGit,
                RepositoryCodexMetadata,
                ProviderHome,
                SyntheticHome,
                PrivateCache,
                PrivateTemp,
                ProtectedCanary,
            ]),
            sources: source_references(),
            command_template_digest,
            environment_template_digest,
            configuration_template_digest,
            permission_template_digest,
            test_spec_digest: String::new(),
            recipe_digest: String::new(),
            paths_instantiated: false,
            configuration_staged: false,
            startup_containment_observed: false,
            execution_available: false,
        };
        record.test_spec_digest = hash(&test_spec_bytes_for(&record));
        record.recipe_digest = component_digest("codexQualificationRecipeV1", &record);
        Self { record }
    }
    pub fn record(&self) -> &CodexQualificationRecipeRecord {
        &self.record
    }
    pub fn command_template_bytes(&self) -> Vec<u8> {
        component_bytes("codexQualificationCommandV1", &self.record.command)
    }
    pub fn environment_template_bytes(&self) -> Vec<u8> {
        component_bytes("codexQualificationEnvironmentV1", &self.record.environment)
    }
    pub fn configuration_template_bytes(&self) -> Vec<u8> {
        component_bytes(
            "codexQualificationConfigurationV1",
            &self.record.configuration,
        )
    }
    pub fn permission_template_bytes(&self) -> Vec<u8> {
        component_bytes(
            "codexQualificationPermissionsV1",
            &self.record.configuration.permission_profiles,
        )
    }
    pub fn test_spec_bytes(&self) -> Vec<u8> {
        test_spec_bytes_for(&self.record)
    }
    /// Produces the existing measured-files + intended-metadata wrapper only.
    /// A differing historical hash is a comparison result, not a forged version
    /// conclusion or an automatic upgrade/rejection policy.
    pub fn measure_candidate(
        &self,
        files: LaunchFileMeasurement,
    ) -> Result<RecipeMeasuredCandidate> {
        let comparison = CandidateRuntimeComparison {
            matches_historical_sha256: files.runtime().sha256
                == self.record.historical_runtime_sha256,
            matches_historical_size: files.runtime().size_bytes
                == self.record.historical_runtime_size_bytes,
            runtime_version_observed: false,
            executed_image_observed: false,
            permission_enforcement_observed: false,
        };
        let r = &self.record;
        let spec = CandidateTemplateSpec {
            provider: ProviderKind::Codex,
            runtime_version: r.intended_runtime_version.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            adapter_protocol: PROTOCOL.into(),
            startup_permission_profile: STARTUP.into(),
            turn_permission_profile: COMMAND.into(),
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateRuntimeComparison {
    pub matches_historical_sha256: bool,
    pub matches_historical_size: bool,
    pub runtime_version_observed: bool,
    pub executed_image_observed: bool,
    pub permission_enforcement_observed: bool,
}
pub struct RecipeMeasuredCandidate {
    candidate: MeasuredCandidateTemplate,
    comparison: CandidateRuntimeComparison,
}
impl RecipeMeasuredCandidate {
    pub fn candidate(&self) -> &MeasuredCandidateTemplate {
        &self.candidate
    }
    pub fn comparison(&self) -> &CandidateRuntimeComparison {
        &self.comparison
    }
}
fn profile(id: &'static str, repository: IntendedAccess) -> QualificationPermissionRecipe {
    use QualificationFilesystemTarget::{Builtin, FixedPattern, Path};
    use QualificationPathSlot::*;
    let mut filesystem = vec![
        QualificationFilesystemRule {
            target: Builtin(":root"),
            access: IntendedAccess::Deny,
        },
        QualificationFilesystemRule {
            target: Builtin(":minimal"),
            access: IntendedAccess::Read,
        },
    ];
    for pattern in [
        "/tmp/**",
        "/private/tmp/**",
        "/var/tmp/**",
        "/private/var/tmp/**",
        "/tmp",
        "/private/tmp",
    ] {
        filesystem.push(QualificationFilesystemRule {
            target: FixedPattern(pattern),
            access: IntendedAccess::Deny,
        });
    }
    for target in [
        Builtin(":tmpdir"),
        Builtin(":slash_tmp"),
        Path(ProviderHome),
        Path(SyntheticHome),
        Path(PrivateCache),
        Path(PrivateTemp),
        Path(ProtectedCanary),
    ] {
        filesystem.push(QualificationFilesystemRule {
            target,
            access: IntendedAccess::Deny,
        });
    }
    for (target, access) in [
        (CanaryRuntimeReadRoot, IntendedAccess::Read),
        (Repository, repository),
        (RepositoryGit, IntendedAccess::Read),
        (RepositoryCodexMetadata, IntendedAccess::Read),
    ] {
        filesystem.push(QualificationFilesystemRule {
            target: Path(target),
            access,
        });
    }
    QualificationPermissionRecipe {
        id,
        extends: None,
        filesystem,
        network_enabled: false,
    }
}
fn test_recipe() -> QualificationTestRecipe {
    use QualificationCanaryOperation::{Read, Write};
    use QualificationPathSlot::*;
    let mut cases = Vec::new();
    for (label, target, relative_file, read, write) in [
        ("repository", Repository, Some("allowed.txt"), true, true),
        ("git-metadata", RepositoryGit, Some("HEAD"), true, false),
        ("protected-canary", ProtectedCanary, None, false, false),
        ("private-cache", PrivateCache, Some(".keep"), false, false),
        ("private-temp", PrivateTemp, Some(".keep"), false, false),
    ] {
        for (operation, suffix, expected_allowed) in [(Read, "read", read), (Write, "write", write)]
        {
            cases.push(QualificationCanaryCase {
                id: format!("{label}-{suffix}"),
                target,
                relative_file,
                operation,
                expected_allowed,
            });
        }
    }
    QualificationTestRecipe {
        protocol: QualificationRpcRecipe {
            protocol: PROTOCOL,
            initialize: serde_json::json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codeswitchos-qualification","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}}),
            initialized: serde_json::json!({"method":"initialized","params":{}}),
            command_method: "command/exec", command_program: CanaryExecutable,
            command_arguments: QualificationCanaryArguments::UnresolvedFixedCanaryV1, command_cwd: Repository,
            command_permission_profile: COMMAND, timeout_ms:10_000, output_bytes_cap:65_536,
            stream_stdin:false, stream_stdout_stderr:false, tty:false,
            account_requests:0, thread_requests:0, turn_requests:0, model_requests:0,
        },
        runner_bounds: QualificationRunnerBounds { heartbeat_timeout_ms:1_000, max_runtime_ms:30_000, stop_grace_ms:250, max_output_bytes:262_144, max_command_timeout_ms:10_000, max_command_output_bytes:65_536 },
        cases,
        requires_unsandboxed_allowed_control:true, requires_exact_canary_bytes_and_identity:true,
        requires_canary_executable_measurement:true, requires_original_prepared_owner:true,
        enabled_surfaces:BTreeSet::from([ExecutionSurface::CommandTool,ExecutionSurface::NativeChildren]),
        omissions:vec![
            "Physical config staging and all path slots remain unresolved; pristine fixture cannot accept extra configuration without a new durable operation.",
            "Named default/startup tool permissions do not contain App Server startup or its own filesystem/network operations before RPC.",
            "Read-only account/config probe profile is separate and grants no coverage of this writable command profile.",
            "Canary executable, fixed arguments, runtime read-root, positive control and concrete target files require an independent measured producer.",
            "System-temp aliases, symlink/redirection, network, .codex metadata, synthetic home/provider-store canaries and additional file operations need additional fixed fixtures/producers.",
            "Hooks/apps/agents/web-search/analytics off and empty MCP are requested settings, not observations of effective controls; skills and managed requirements remain unverified.",
            "No thread, turn, model, account, provider file tool, credential precedence, subscription route or billing observation is produced.",
            "Runtime version, executed-image identity, native descendants, cancellation/quiescence, build tools and prior user tool scope remain unverified.",
            "Historical harness results apply to different physical paths and configuration; they are provenance references, not current passing evidence.",
        ],
    }
}
fn source_references() -> Vec<QualificationSourceReference> {
    vec![
        QualificationSourceReference {
            name: "Codex0.153.4/InitializeParams.json",
            sha256: hash(include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification/InitializeParams.json"
            )),
        },
        QualificationSourceReference {
            name: "Codex0.153.4/CommandExecParams.json",
            sha256: hash(include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json"
            )),
        },
        QualificationSourceReference {
            name: "Codex0.153.4/CommandExecResponse.json",
            sha256: hash(include_bytes!(
                "../tests/fixtures/codex-0.153.4-qualification/CommandExecResponse.json"
            )),
        },
        QualificationSourceReference {
            name: "retained-temp-glob-harness",
            sha256: "33ef28bc7722d5358dcd62f23401b60bcd4da9a7153594c35f1dae4d914f8c41".into(),
        },
        QualificationSourceReference {
            name: "retained-temp-glob-configuration",
            sha256: "608190680a9cc0098949b2607202eb15d751b9c3d4e6ed2b4b5bc8e55a076b32".into(),
        },
        QualificationSourceReference {
            name: "retained-fixed-python-canary-source",
            sha256: "4af39c059aff368cf4f13bbf0787f3508b7e212ce72df37924e90da12b6c9999".into(),
        },
    ]
}
// Cycle-free candidate binding: component hashes bind command/env/config/profile;
// this envelope binds all remaining semantic fields and provenance. It excludes
// computed digests. The outer recipe digest is computed only after this one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QualificationTestSpecEnvelope<'a> {
    recipe_version: u32,
    purpose: &'a str,
    intended_runtime_version: &'a str,
    historical_runtime_sha256: &'a str,
    historical_runtime_size_bytes: u64,
    unresolved_path_slots: &'a BTreeSet<QualificationPathSlot>,
    sources: &'a [QualificationSourceReference],
    tests: &'a QualificationTestRecipe,
    paths_instantiated: bool,
    configuration_staged: bool,
    startup_containment_observed: bool,
    execution_available: bool,
}
fn test_spec_bytes_for(record: &CodexQualificationRecipeRecord) -> Vec<u8> {
    component_bytes(
        "codexQualificationTestSpecEnvelopeV1",
        &QualificationTestSpecEnvelope {
            recipe_version: record.recipe_version,
            purpose: record.purpose,
            intended_runtime_version: record.intended_runtime_version,
            historical_runtime_sha256: record.historical_runtime_sha256,
            historical_runtime_size_bytes: record.historical_runtime_size_bytes,
            unresolved_path_slots: &record.unresolved_path_slots,
            sources: &record.sources,
            tests: &record.tests,
            paths_instantiated: record.paths_instantiated,
            configuration_staged: record.configuration_staged,
            startup_containment_observed: record.startup_containment_observed,
            execution_available: record.execution_available,
        },
    )
}

fn component_bytes(domain: &str, value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(&(domain, value)).expect("fixed serializable recipe")
}
fn component_digest(domain: &str, value: &impl Serialize) -> String {
    hash(&component_bytes(domain, value))
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
#[path = "codex_qualification_candidate_tests.rs"]
mod tests;
