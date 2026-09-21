//! Deterministic physical binding of fixed V2 metadata; never a launch object.
use super::*;
use crate::codex_qualification_candidate::{
    sidecar_v2::Codex01534SidecarQualificationRecipe, IntendedAccess,
    QualificationEnvironmentValue, QualificationFilesystemTarget, QualificationPathSlot,
};
use crate::native_qualification_experiment::CandidateTemplateRecord;
use codeswitch_providers::{qualification::verify_file_identity, ProviderKind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationPaths {
    pub runtime: PathBuf,
    pub helper: PathBuf,
    pub fixture: PathBuf,
    pub configuration_root: PathBuf,
}
impl ExperimentConfigurationPaths {
    fn resolve(&self, slot: QualificationPathSlot) -> Result<PathBuf> {
        use QualificationPathSlot::*;
        Ok(match slot {
            RuntimeExecutable => self.runtime.clone(),
            CanaryExecutable => self.helper.clone(),
            Repository => self.fixture.join("repository"),
            RepositoryGit => self.fixture.join("repository/.git"),
            RepositoryCodexMetadata => self.fixture.join("repository/.codex"),
            ProviderHome => self.configuration_root.join("provider-home"),
            SyntheticHome => self.configuration_root.join("home"),
            RuntimeTemp => self.configuration_root.join("runtime-tmp"),
            PrivateCache => self.fixture.join("cache"),
            PrivateTemp => self.fixture.join("tmp"),
            ProtectedCanary => self.fixture.join("canaries/protected.txt"),
            CanaryRuntimeReadRoot => return Err(invalid_configuration()),
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationCommand {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub working_directory: PathBuf,
    pub inherit_environment: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationRule {
    pub target: String,
    pub access: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationProfile {
    pub id: String,
    pub extends: Option<String>,
    pub filesystem: Vec<ExperimentConfigurationRule>,
    pub network_enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExperimentConfigurationBinding {
    pub recipe_digest: String,
    pub paths: ExperimentConfigurationPaths,
    pub parent_identity: codeswitch_workspace::QualificationPhysicalIdentity,
    pub fixture_materialization_digest: String,
    pub command: ExperimentConfigurationCommand,
    pub environment: BTreeMap<String, String>,
    pub permissions: Vec<ExperimentConfigurationProfile>,
    pub command_digest: String,
    pub environment_digest: String,
    pub permission_digest: String,
    pub configuration_sha256: String,
    pub configuration_bytes: u64,
    pub binding_digest: String,
}
pub(super) struct RenderedConfiguration {
    pub binding: ExperimentConfigurationBinding,
    pub toml: Vec<u8>,
}

pub(super) fn verify_candidate(candidate: &CandidateTemplateRecord) -> Result<()> {
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let r = recipe.record();
    if candidate.provider != ProviderKind::Codex
        || candidate.runtime_version != r.intended_runtime_version
        || candidate.app_version != env!("CARGO_PKG_VERSION")
        || candidate.adapter_protocol != r.tests.rpc.protocol
        || candidate.startup_permission_profile != r.configuration.default_permissions
        || candidate.turn_permission_profile != r.tests.rpc.command_permission_profile
        || candidate.command_template_digest != r.command_template_digest
        || candidate.environment_template_digest != r.environment_template_digest
        || candidate.configuration_template_digest != r.configuration_template_digest
        || candidate.permission_template_digest != r.permission_template_digest
        || candidate.test_spec_digest != r.test_spec_digest
        || candidate.enabled_surfaces != r.tests.enabled_surfaces
    {
        return Err(invalid_configuration());
    }
    verify_file_identity(&candidate.runtime).map_err(|_| invalid_configuration())?;
    verify_file_identity(&candidate.helper).map_err(|_| invalid_configuration())?;
    Ok(())
}
pub(super) fn render_configuration(
    candidate: &CandidateTemplateRecord,
    fixture: &codeswitch_workspace::QualificationFixtureRecord,
    parent: &HeldQualificationParent,
) -> Result<RenderedConfiguration> {
    verify_candidate(candidate)?;
    let paths = ExperimentConfigurationPaths {
        runtime: candidate.runtime.path.clone(),
        helper: candidate.helper.path.clone(),
        fixture: fixture.root.clone(),
        configuration_root: parent
            .root()
            .join(codeswitch_workspace::EXPERIMENT_CONFIGURATION_CHILD),
    };
    if fixture.root.parent() != Some(parent.root()) || fixture.root == paths.configuration_root {
        return Err(invalid_configuration());
    }
    render_paths(
        paths,
        parent.identity().map_err(|_| invalid_configuration())?,
        fixture.materialization_digest.clone(),
    )
}
fn render_paths(
    paths: ExperimentConfigurationPaths,
    parent_identity: codeswitch_workspace::QualificationPhysicalIdentity,
    fixture_materialization_digest: String,
) -> Result<RenderedConfiguration> {
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let r = recipe.record();
    for slot in &r.unresolved_path_slots {
        validate_path(&paths.resolve(*slot)?)?;
    }
    // Exact future resources must not fall under fixed system-temp denials or
    // overlap the executable slots. No broad exception is invented for tests.
    for path in [
        &paths.fixture,
        &paths.configuration_root,
        &paths.runtime,
        &paths.helper,
    ] {
        if ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"]
            .iter()
            .any(|root| path.starts_with(root))
        {
            return Err(invalid_configuration());
        }
    }
    if paths.runtime == paths.helper
        || paths.runtime.starts_with(&paths.fixture)
        || paths.helper.starts_with(&paths.fixture)
        || paths.runtime.starts_with(&paths.configuration_root)
        || paths.helper.starts_with(&paths.configuration_root)
    {
        return Err(invalid_configuration());
    }
    let command = ExperimentConfigurationCommand {
        program: paths.resolve(r.command.program)?,
        arguments: r.command.arguments.iter().map(|s| (*s).into()).collect(),
        working_directory: paths.resolve(r.command.working_directory)?,
        inherit_environment: r.command.inherit_environment,
    };
    let environment = r
        .environment
        .iter()
        .map(|(key, value)| {
            Ok((
                (*key).into(),
                match value {
                    QualificationEnvironmentValue::Literal(value) => (*value).into(),
                    QualificationEnvironmentValue::Path(slot) => path_text(&paths.resolve(*slot)?)?,
                },
            ))
        })
        .collect::<Result<BTreeMap<String, String>>>()?;
    let permissions = r
        .configuration
        .permission_profiles
        .iter()
        .map(|profile| {
            let filesystem = profile
                .filesystem
                .iter()
                .map(|rule| {
                    Ok(ExperimentConfigurationRule {
                        target: match &rule.target {
                            QualificationFilesystemTarget::Builtin(s)
                            | QualificationFilesystemTarget::FixedPattern(s) => (*s).into(),
                            QualificationFilesystemTarget::Path(slot) => {
                                path_text(&paths.resolve(*slot)?)?
                            }
                        },
                        access: match rule.access {
                            IntendedAccess::Deny => "deny",
                            IntendedAccess::Read => "read",
                            IntendedAccess::Write => "write",
                        }
                        .into(),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            if filesystem
                .iter()
                .map(|rule| &rule.target)
                .collect::<BTreeSet<_>>()
                .len()
                != filesystem.len()
            {
                return Err(invalid_configuration());
            }
            Ok(ExperimentConfigurationProfile {
                id: profile.id.into(),
                extends: profile.extends.map(str::to_owned),
                filesystem,
                network_enabled: profile.network_enabled,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let c = &r.configuration;
    let mut toml = String::new();
    for (key, value) in [
        ("default_permissions", c.default_permissions),
        ("approval_policy", c.approval_policy),
        ("web_search", c.web_search),
        ("cli_auth_credentials_store", c.cli_auth_credentials_store),
    ] {
        line(&mut toml, key, &quoted(value)?);
    }
    toml.push_str("\n[analytics]\n");
    line(&mut toml, "enabled", boolean(c.analytics_enabled));
    toml.push_str("\n[features]\n");
    line(&mut toml, "hooks", boolean(c.hooks_enabled));
    line(&mut toml, "apps", boolean(c.apps_enabled));
    toml.push_str("\n[agents]\n");
    line(&mut toml, "enabled", boolean(c.agents_enabled));
    if !c.mcp_servers.is_empty() {
        return Err(invalid_configuration());
    }
    toml.push_str("\n[mcp_servers]\n\n[shell_environment_policy]\n");
    line(&mut toml, "inherit", &quoted(c.shell_environment_inherit)?);
    for profile in &permissions {
        let id = quoted(&profile.id)?;
        toml.push_str(&format!("\n[permissions.{id}]\n"));
        if let Some(parent) = &profile.extends {
            line(&mut toml, "extends", &quoted(parent)?);
        }
        toml.push_str(&format!("\n[permissions.{id}.filesystem]\n"));
        for rule in &profile.filesystem {
            line(&mut toml, &quoted(&rule.target)?, &quoted(&rule.access)?);
        }
        toml.push_str(&format!("\n[permissions.{id}.network]\n"));
        line(&mut toml, "enabled", boolean(profile.network_enabled));
    }
    if toml.len() > codeswitch_workspace::EXPERIMENT_CONFIGURATION_MAX_BYTES {
        return Err(invalid_configuration());
    }
    let mut binding = ExperimentConfigurationBinding {
        recipe_digest: r.recipe_digest.clone(),
        paths,
        parent_identity,
        fixture_materialization_digest,
        command_digest: hash(&("experimentConfigurationCommandV1", &command))?,
        environment_digest: hash(&("experimentConfigurationEnvironmentV1", &environment))?,
        permission_digest: hash(&("experimentConfigurationPermissionsV1", &permissions))?,
        command,
        environment,
        permissions,
        configuration_sha256: format!("{:x}", Sha256::digest(toml.as_bytes())),
        configuration_bytes: toml.len() as u64,
        binding_digest: String::new(),
    };
    binding.binding_digest = hash(&("experimentConfigurationBindingV1", &binding))?;
    validate_binding(&binding)?;
    Ok(RenderedConfiguration {
        binding,
        toml: toml.into_bytes(),
    })
}
pub(super) fn validate_binding(b: &ExperimentConfigurationBinding) -> Result<()> {
    if b.configuration_bytes == 0
        || b.configuration_bytes > codeswitch_workspace::EXPERIMENT_CONFIGURATION_MAX_BYTES as u64
        || b.parent_identity.device == 0
        || b.parent_identity.inode == 0
        || b.command.inherit_environment
        || b.permissions.len() != 2
        || b.permissions
            .iter()
            .any(|p| p.filesystem.len() > 32 || p.network_enabled)
        || b.environment.len() != 5
        || b.command.arguments.len() > 16
        || b.command.arguments.iter().any(|s| s.len() > 128)
        || [
            &b.recipe_digest,
            &b.fixture_materialization_digest,
            &b.command_digest,
            &b.environment_digest,
            &b.permission_digest,
            &b.configuration_sha256,
            &b.binding_digest,
        ]
        .iter()
        .any(|s| !hash_valid(s))
    {
        return Err(invalid_configuration());
    }
    for path in [
        &b.paths.runtime,
        &b.paths.helper,
        &b.paths.fixture,
        &b.paths.configuration_root,
        &b.command.program,
        &b.command.working_directory,
    ] {
        validate_path(path)?;
    }
    if b.paths.fixture.parent() != b.paths.configuration_root.parent()
        || b.paths
            .configuration_root
            .file_name()
            .and_then(|s| s.to_str())
            != Some(codeswitch_workspace::EXPERIMENT_CONFIGURATION_CHILD)
    {
        return Err(invalid_configuration());
    }
    for (key, value) in &b.environment {
        if key.len() > 32 || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err(invalid_configuration());
        }
    }
    for p in &b.permissions {
        if p.id.len() > 128
            || p.extends.as_ref().is_some_and(|s| s.len() > 128)
            || p.filesystem.iter().any(|r| {
                r.target.len() > 4096 || !matches!(r.access.as_str(), "read" | "write" | "deny")
            })
        {
            return Err(invalid_configuration());
        }
    }
    if b.command_digest != hash(&("experimentConfigurationCommandV1", &b.command))?
        || b.environment_digest != hash(&("experimentConfigurationEnvironmentV1", &b.environment))?
        || b.permission_digest != hash(&("experimentConfigurationPermissionsV1", &b.permissions))?
    {
        return Err(invalid_configuration());
    }
    let mut before = b.clone();
    before.binding_digest.clear();
    if b.binding_digest != hash(&("experimentConfigurationBindingV1", &before))? {
        return Err(invalid_configuration());
    }
    Ok(())
}
fn validate_path(path: &Path) -> Result<()> {
    use std::path::Component;
    let text = path_text(path)?;
    if !path.is_absolute()
        || path
            .components()
            .any(|p| !matches!(p, Component::RootDir | Component::Normal(_)))
        || text
            .split('/')
            .skip(1)
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || text.contains('\\')
        || text.contains(':')
        || text
            .chars()
            .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'))
        || text.chars().any(|c| {
            c.is_control()
                || matches!(c as u32,0x2000..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0xfeff)
        })
    {
        return Err(invalid_configuration());
    }
    Ok(())
}
fn path_text(path: &Path) -> Result<String> {
    path.to_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .map(str::to_owned)
        .ok_or_else(invalid_configuration)
}
fn quoted(value: &str) -> Result<String> {
    serde_json::to_string(value).map_err(persistence)
}
fn boolean(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}
fn line(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = ");
    out.push_str(value);
    out.push('\n');
}

#[cfg(test)]
#[path = "experiment_configuration_recipe_tests.rs"]
mod tests;
