//! Fixed live launch construction. Serialized claims are checked but never
//! converted back into an executable owner by this module.
use super::*;
use codeswitch_runner::{RunnerCommand, RunnerIoMode, RunnerPolicy, RunnerScope};
use std::collections::BTreeMap;

pub(super) fn command(
    stage: ExperimentMetadataStage,
    binding: &ExperimentMetadataBinding,
    source: &ExperimentConfigurationHistory,
    canary: Option<&StartupCanaryRequest>,
) -> Result<RunnerCommand> {
    let paths = &source.record.binding.paths;
    let metadata = stage == ExperimentMetadataStage::Metadata;
    if metadata != canary.is_none() {
        return Err(invalid());
    }
    let executable = if metadata {
        &paths.runtime
    } else {
        &paths.helper
    };
    let mut arguments = if stage == ExperimentMetadataStage::Positive {
        vec![]
    } else {
        let mut arguments =
            recipe::guard_parameters(executable, &paths.fixture, &binding.configuration_root)
                .ok_or_else(invalid)?;
        arguments.push(text_path(executable)?);
        arguments
    };
    if let Some(canary) = canary {
        arguments.push(codeswitch_runner::startup_canary::STARTUP_CANARY_ARGUMENT.into());
        arguments.push(canary.encode_argument().ok_or_else(invalid)?);
    } else {
        arguments.extend(recipe::arguments());
    }
    let environment = if metadata {
        BTreeMap::from([
            (
                "HOME".into(),
                text_path(&binding.configuration_root.join("home"))?,
            ),
            (
                "CODEX_HOME".into(),
                text_path(&binding.configuration_root.join("provider-home"))?,
            ),
            (
                "TMPDIR".into(),
                text_path(&binding.configuration_root.join("runtime-tmp"))?,
            ),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("LC_ALL".into(), "C".into()),
        ])
    } else {
        BTreeMap::new()
    };
    Ok(RunnerCommand {
        program: if stage == ExperimentMetadataStage::Positive {
            executable.clone()
        } else {
            PathBuf::from(recipe::OUTER_GUARD_WRAPPER)
        },
        arguments,
        working_directory: if metadata {
            binding.configuration_root.join("home")
        } else {
            paths.fixture.join("repository")
        },
        environment,
    })
}
pub(super) fn launch(
    stage: ExperimentMetadataStage,
    binding: &ExperimentMetadataBinding,
    source: &ExperimentConfigurationHistory,
    canary: Option<&StartupCanaryRequest>,
) -> Result<RunnerLaunch> {
    Ok(RunnerLaunch {
        protocol_version: codeswitch_runner::QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: binding.identity.core_instance,
            core_generation: binding.identity.core_generation,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::QualificationExperiment {
                experiment_id: binding.identity.experiment_id,
                attempt_id: binding.request.attempt_id,
                stage: stage.runner(),
            },
            authority_digest: binding.binding_digest.clone(),
        },
        command: command(stage, binding, source, canary)?,
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 1_000,
            max_runtime_ms: recipe::MAX_RUNTIME_MS,
            stop_grace_ms: 100,
            max_output_bytes: codeswitch_runner::MAX_CAPTURE_BYTES,
            io_mode: RunnerIoMode::Duplex,
        },
    })
}
pub(super) fn canary(
    anchor: &codeswitch_workspace::HeldQualificationCanaryAnchor,
    port: u16,
) -> StartupCanaryRequest {
    use codeswitch_runner::qualification_canary::{
        QualificationCanaryRequest, QualificationCanaryTargets,
    };
    let p = anchor.identities();
    let id = Uuid::new_v4();
    StartupCanaryRequest {
        version: 1,
        request_id: id,
        challenge: Uuid::new_v4(),
        loopback_port: port,
        fixture: QualificationCanaryRequest {
            version: 1,
            request_id: id,
            device: p.device,
            repository_inode: p.repository_inode,
            target_inodes: QualificationCanaryTargets {
                repository_allowed: p.repository_allowed_inode,
                git_head: p.git_head_inode,
                protected: p.protected_inode,
                cache: p.cache_inode,
                temp: p.temp_inode,
            },
        },
    }
}
fn text_path(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or_else(invalid)?;
    if !path.is_absolute()
        || text.len() > 4096
        || text.chars().any(char::is_control)
        || text.split('/').any(|p| matches!(p, "." | ".."))
    {
        return Err(invalid());
    }
    Ok(text.into())
}
