//! Fixed owned validation commands. Never invokes signing or a candidate binary.
use super::{bundle_journal::Record, bundle_policy as policy, refusal};
use crate::Result;
use base64::Engine;
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use codeswitch_runner::{
    ClientPoll, RunnerBinding, RunnerClient, RunnerCommand, RunnerIoMode, RunnerLaunch,
    RunnerPolicy, RunnerScope, StopReason, RELEASE_PREPARATION_PROTOCOL_VERSION,
    RELEASE_PRESERVATION_PROTOCOL_VERSION,
};
use std::{
    collections::BTreeMap,
    fs::File,
    os::fd::AsFd,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub(super) const CHECKS: u8 = 6;
const TOOLS: [&str; 2] = ["/usr/bin/codesign", "/usr/bin/plutil"];
pub(super) fn measure_tools() -> Result<Vec<MeasuredExecutable>> {
    #[cfg(not(target_os = "macos"))]
    {
        return Err(refusal(
            "native bundle verification is supported on macOS only",
        ));
    }
    #[cfg(target_os = "macos")]
    TOOLS
        .iter()
        .map(|p| {
            codeswitch_providers::qualification::measure_runtime_file(Path::new(p))
                .map(|m| m.runtime().clone())
                .map_err(|_| refusal("fixed native verification tool could not be measured"))
        })
        .collect()
}
fn measurement(m: &MeasuredExecutable) -> bool {
    m.path.is_absolute()
        && m.path.as_os_str().len() <= 4096
        && m.size_bytes > 0
        && m.size_bytes <= 512 * 1024 * 1024
        && m.sha256.len() == 64
        && m.sha256
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && m.file_mode & 0o111 != 0
}
pub(super) fn validate_measurements(
    helper: &MeasuredExecutable,
    tools: &[MeasuredExecutable],
) -> Result<()> {
    if !measurement(helper)
        || tools.len() != TOOLS.len()
        || tools
            .iter()
            .zip(TOOLS)
            .any(|(m, p)| !measurement(m) || m.path != Path::new(p))
    {
        return Err(refusal("fixed native verification measurement is invalid"));
    }
    Ok(())
}
pub(super) fn configuration(
    record: &Record,
    root: &Path,
    step: u8,
) -> Result<(usize, Vec<String>, Vec<u8>)> {
    configuration_for(&record.intent.version, &record.intent.publisher, root, step)
}
pub(super) fn configuration_for(
    version: &super::ReleaseVersion,
    publisher: &super::BundlePublisherObservation,
    root: &Path,
    step: u8,
) -> Result<(usize, Vec<String>, Vec<u8>)> {
    if !root.is_absolute() || root.as_os_str().len() > 4096 || step >= CHECKS {
        return Err(refusal("original signature step is invalid"));
    }
    let app = root.join(policy::APP);
    let helper = root.join(policy::HELPER);
    let plist = root.join(policy::INFO);
    let text = |path: PathBuf| {
        path.into_os_string()
            .into_string()
            .map_err(|_| refusal("original preparation path is unsupported"))
    };
    if step < 2 {
        let mut args = vec![
            "--verify".into(),
            "--strict".into(),
            "--all-architectures".into(),
        ];
        if step == 0 {
            args.push("--deep".into());
        }
        args.extend([
            "-R".into(),
            publisher.requirement(step == 1),
            text(if step == 0 { app } else { helper })?,
        ]);
        return Ok((0, args, vec![]));
    }
    let (key, value) = match step {
        2 => ("CFBundleIdentifier", policy::APP_ID.to_owned()),
        3 => ("CFBundleExecutable", "codeswitch-desktop".into()),
        4 => ("CFBundlePackageType", "APPL".into()),
        5 => (
            "CFBundleShortVersionString",
            format!("{}.{}.{}", version.major, version.minor, version.patch),
        ),
        _ => return Err(refusal("unsupported original verification step")),
    };
    Ok((
        1,
        vec![
            "-extract".into(),
            key.into(),
            "raw".into(),
            "-expect".into(),
            "string".into(),
            "-o".into(),
            "-".into(),
            "--".into(),
            text(plist)?,
        ],
        format!("{value}\n").into_bytes(),
    ))
}
pub(super) struct Check {
    helper: MeasuredExecutable,
    tool: MeasuredExecutable,
    launch: Option<RunnerLaunch>,
    directory: File,
    client: Option<Box<RunnerClient>>,
    claimed: bool,
    cancelled: bool,
    terminal: bool,
    expected: Vec<u8>,
}
impl Check {
    pub(super) fn prepare_installed_identity(
        binding: &super::installed_identity::Binding,
        root: &Path,
        directory: File,
        step: u8,
    ) -> Result<Self> {
        use codeswitch_runner::RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION;
        if !(2..CHECKS).contains(&step) {
            return Err(refusal(
                "installed helper cannot run before system signature bootstrap",
            ));
        }
        validate_measurements(&binding.helper, &binding.tools)?;
        let (tool, mut args, expected) =
            configuration_for(&binding.version, &binding.publisher, root, step)?;
        let target = args
            .last_mut()
            .ok_or_else(|| refusal("fixed identity target absent"))?;
        let relative = Path::new(target.as_str())
            .strip_prefix(root)
            .map_err(|_| refusal("fixed identity target escaped"))?
            .to_str()
            .ok_or_else(|| refusal("fixed identity path unsupported"))?;
        *target = format!("./{relative}");
        let digest = |value: &str| -> Result<[u8; 32]> {
            if value.len() != 64
                || !value
                    .bytes()
                    .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            {
                return Err(refusal("original identity digest invalid"));
            }
            let mut out = [0; 32];
            for (n, byte) in out.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&value[n * 2..n * 2 + 2], 16)
                    .map_err(|_| refusal("original identity digest invalid"))?;
            }
            Ok(out)
        };
        let launch = RunnerLaunch {
            protocol_version: RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: binding.core_instance,
                core_generation: binding.core_generation,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleaseInstalledIdentity {
                    request_id: binding.request,
                    source_digest: digest(&binding.source_sha256)?,
                    identity_digest: digest(&binding.identity_sha256)?,
                    step,
                },
                authority_digest: binding.authority_digest.clone(),
            },
            command: RunnerCommand {
                program: binding.tools[tool].path.clone(),
                arguments: args,
                working_directory: root.into(),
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
        let mut owner = Self::from_launch(&binding.helper, &binding.tools[tool], launch, expected)?;
        owner.directory = directory;
        Ok(owner)
    }
    pub fn prepare(record: &Record, root: &Path, step: u8) -> Result<Self> {
        validate_measurements(&record.intent.helper, &record.intent.tools)?;
        let (tool, args, expected) = configuration(record, root, step)?;
        if record.intent.manifest.digest.len() != 64 || !record.intent.manifest.digest.is_ascii() {
            return Err(refusal("original release digest is invalid"));
        }
        let mut digest = [0; 32];
        for (index, value) in digest.iter_mut().enumerate() {
            *value =
                u8::from_str_radix(&record.intent.manifest.digest[index * 2..index * 2 + 2], 16)
                    .map_err(|_| refusal("original release digest is invalid"))?;
        }
        let launch = RunnerLaunch {
            protocol_version: RELEASE_PREPARATION_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: record.intent.core_instance,
                core_generation: record.intent.core_generation,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleasePreparation {
                    request_id: record.intent.request_id,
                    manifest_digest: digest,
                    step,
                },
                authority_digest: record.receipt.intent_digest.clone(),
            },
            command: RunnerCommand {
                program: record.intent.tools[tool].path.clone(),
                arguments: args,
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
        Self::from_launch(
            &record.intent.helper,
            &record.intent.tools[tool],
            launch,
            expected,
        )
    }
    fn from_launch(
        helper: &MeasuredExecutable,
        tool: &MeasuredExecutable,
        launch: RunnerLaunch,
        expected: Vec<u8>,
    ) -> Result<Self> {
        launch
            .validate()
            .map_err(|_| refusal("fixed verification launch is invalid"))?;
        Ok(Self {
            helper: helper.clone(),
            tool: tool.clone(),
            launch: Some(launch),
            directory: File::open("/")
                .map_err(|_| refusal("native verification directory is unavailable"))?,
            client: None,
            claimed: false,
            cancelled: false,
            terminal: false,
            expected,
        })
    }
    pub fn prepare_preservation(
        record: &super::bundle::preservation::log::Record,
        root: &Path,
        directory: File,
        step: u8,
    ) -> Result<Self> {
        let i = &record.intent;
        validate_measurements(&i.helper, &i.tools)?;
        if step >= CHECKS * 2 {
            return Err(refusal("invalid original preservation check"));
        }
        let (tool, mut args, expected) =
            configuration_for(&i.version, &i.publisher, root, step % CHECKS)?;
        // The child changes directory through the retained original FD. Fixed
        // relative app paths do not resolve mutable ancestors above that FD.
        let target = args
            .last_mut()
            .ok_or_else(|| refusal("fixed preservation path absent"))?;
        let relative = Path::new(target.as_str())
            .strip_prefix(root)
            .map_err(|_| refusal("fixed preservation path escaped"))?
            .to_str()
            .ok_or_else(|| refusal("fixed preservation path unsupported"))?;
        *target = format!("./{relative}");
        let digest = |s: &str| -> Result<[u8; 32]> {
            if s.len() != 64 || !s.is_ascii() {
                return Err(refusal("invalid original preservation digest"));
            }
            let mut result = [0; 32];
            for (n, byte) in result.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&s[n * 2..n * 2 + 2], 16)
                    .map_err(|_| refusal("invalid original preservation digest"))?;
            }
            Ok(result)
        };
        let launch = RunnerLaunch {
            protocol_version: RELEASE_PRESERVATION_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: i.core_instance,
                core_generation: i.core_generation,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: Uuid::new_v4(),
                scope: RunnerScope::ReleasePreservation {
                    request_id: i.request_id,
                    manifest_digest: digest(&i.manifest.digest)?,
                    source_digest: digest(&i.source.inventory_sha256)?,
                    step,
                },
                authority_digest: record.receipt.intent_digest.clone(),
            },
            command: RunnerCommand {
                program: i.tools[tool].path.clone(),
                arguments: args,
                working_directory: root.to_path_buf(),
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
        let mut value = Self::from_launch(&i.helper, &i.tools[tool], launch, expected)?;
        value.directory = directory;
        Ok(value)
    }
    fn identities(&self) -> Result<()> {
        for m in [&self.helper, &self.tool] {
            codeswitch_providers::qualification::verify_file_identity(m)
                .map_err(|_| refusal("fixed native verification executable changed"))?;
        }
        Ok(())
    }
    pub fn launch(&mut self) -> Result<()> {
        if self.claimed || self.cancelled {
            return Err(refusal("original verification launch was already consumed"));
        }
        self.claimed = true;
        let launch = self
            .launch
            .take()
            .ok_or_else(|| refusal("original verification input is absent"))?;
        self.identities()?;
        match RunnerClient::launch_anchored_retained(
            &self.helper.path,
            launch,
            self.directory.as_fd(),
        ) {
            Ok(client) => self.client = Some(Box::new(client)),
            Err((_, owner)) => {
                self.client = owner;
                self.cancel();
                return Err(refusal("original verification launch is uncertain"));
            }
        }
        if self.identities().is_err() {
            self.cancel();
            return Err(refusal("verification executable changed during launch"));
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<bool> {
        if !self.claimed || self.cancelled || self.terminal {
            return Err(refusal("original verification owner is unavailable"));
        }
        match self
            .client
            .as_mut()
            .ok_or_else(|| refusal("original verification child is absent"))?
            .poll(Duration::ZERO)
            .map_err(|_| refusal("verification observation is uncertain"))?
        {
            ClientPoll::Pending | ClientPoll::Started { .. } => Ok(false),
            ClientPoll::Terminal(observation) => {
                self.terminal = true;
                if observation.reason != StopReason::ProcessExited
                    || observation.exit_code != Some(0)
                    || observation.signal.is_some()
                    || !observation.output.capture_complete
                    || observation.output.discarded_bytes != 0
                {
                    return Err(refusal(
                        "original signature or bundle identity check did not succeed",
                    ));
                }
                let stdout = base64::engine::general_purpose::STANDARD
                    .decode(&observation.output.stdout_base64)
                    .map_err(|_| refusal("original verification reply is invalid"))?;
                // codesign may write fixed diagnostics to stderr, but successful
                // result/requirement evaluation is mandatory. No raw text saved.
                if stdout != self.expected {
                    return Err(refusal(
                        "original bundle identity differs from its fixed expected value",
                    ));
                }
                self.identities()?;
                Ok(true)
            }
            _ => Err(refusal(
                "original verification child returned an unexpected frame",
            )),
        }
    }
    pub fn cancel(&mut self) {
        if !self.cancelled {
            self.cancelled = true;
            self.launch.take();
            if let Some(client) = &mut self.client {
                let _ = client.cancel();
            }
        }
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        if self.terminal {
            return Ok(true);
        }
        if !self.cancelled {
            return Err(refusal("verification cleanup is not fenced"));
        }
        let Some(client) = &mut self.client else {
            return Ok(!self.claimed);
        };
        match client
            .poll(Duration::ZERO)
            .map_err(|_| refusal("verification cleanup is uncertain"))?
        {
            ClientPoll::Terminal(_) => {
                self.terminal = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
impl Drop for Check {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "bundle_command_tests.rs"]
mod tests;
