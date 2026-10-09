//! Fixed-system signature bootstrap before any installed helper can execute.
use super::{Binding, InstalledSource};
use crate::{
    release_update::{
        bundle_commands::{self, Check},
        persist, refusal,
    },
    Result,
};
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable,
    runner::{CommandSpec, RetainedProcessObservation},
};
use std::{
    collections::BTreeMap,
    fs::File,
    os::fd::AsFd,
    time::{Duration, Instant},
};

pub(super) struct SystemSignatureCheck {
    spec: CommandSpec,
    tool: MeasuredExecutable,
    directory: File,
    original: Option<Box<RetainedProcessObservation>>,
    attempted: bool,
    cancelled: bool,
    succeeded: bool,
    started: Option<Instant>,
}
impl SystemSignatureCheck {
    pub(super) fn prepare(binding: &Binding, source: &InstalledSource, step: u8) -> Result<Self> {
        if step >= 2 {
            return Err(refusal(
                "only fixed app/helper signature bootstrap is supported",
            ));
        }
        binding.publisher.validate()?;
        bundle_commands::validate_measurements(&binding.helper, &binding.tools)?;
        let root = source
            .observation()
            .path
            .parent()
            .ok_or_else(|| refusal("original installed parent absent"))?;
        let (tool, mut args, expected) =
            bundle_commands::configuration_for(&binding.version, &binding.publisher, root, step)?;
        if tool != 0
            || !expected.is_empty()
            || binding.tools[tool].path != std::path::Path::new("/usr/bin/codesign")
        {
            return Err(refusal("fixed system signature recipe differs"));
        }
        let last = args
            .last_mut()
            .ok_or_else(|| refusal("original signature target absent"))?;
        let relative = std::path::Path::new(last.as_str())
            .strip_prefix(root)
            .map_err(|_| refusal("signature target escaped"))?
            .to_str()
            .ok_or_else(|| refusal("signature target unsupported"))?;
        *last = format!("./{relative}");
        Ok(Self {
            spec: CommandSpec {
                program: binding.tools[tool].path.clone(),
                args: args.into_iter().map(Into::into).collect(),
                cwd: root.into(),
                environment: BTreeMap::new(),
                max_output_bytes: 4096,
            },
            tool: binding.tools[tool].clone(),
            directory: source.verification_directory()?,
            original: None,
            attempted: false,
            cancelled: false,
            succeeded: false,
            started: None,
        })
    }
    fn identity(&self) -> Result<()> {
        codeswitch_providers::qualification::verify_file_identity(&self.tool)
            .map_err(|_| refusal("fixed system signature tool changed"))
    }
    pub(super) fn launch(&mut self) -> Result<()> {
        if self.attempted || self.cancelled {
            return Err(refusal("original signature bootstrap already attempted"));
        }
        self.attempted = true;
        self.started = Some(Instant::now());
        self.identity()?;
        match RetainedProcessObservation::spawn_in_directory(&self.spec, self.directory.as_fd()) {
            Ok(owner) => self.original = Some(Box::new(owner)),
            Err((_, owner)) => {
                self.original = owner;
                self.cancel();
                return Err(refusal("original signature process launch is uncertain"));
            }
        }
        self.identity()
    }
    pub(super) fn poll(&mut self) -> Result<bool> {
        if !self.attempted
            || self.cancelled
            || self.succeeded
            || self
                .started
                .is_none_or(|v| v.elapsed() >= Duration::from_secs(30))
        {
            return Err(refusal(
                "original signature observation is unavailable or expired",
            ));
        }
        self.identity()?;
        let original = self
            .original
            .as_mut()
            .ok_or_else(|| refusal("original signature child is unavailable"))?;
        let Some(value) = original
            .observe()
            .map_err(|_| refusal("original signature output is uncertain"))?
        else {
            return Ok(false);
        };
        if !value.status().success() || !value.stdout().is_empty() {
            return Err(refusal(
                "fixed native publisher requirement was not satisfied",
            ));
        }
        // stderr diagnostics are bounded but never saved/logged/parsed as proof.
        let _ = value.stderr();
        self.identity()?;
        self.succeeded = true;
        Ok(true)
    }
    pub(super) fn cancel(&mut self) {
        if self.cancelled {
            return;
        }
        self.cancelled = true;
        if let Some(original) = &mut self.original {
            let _ = original.request_stop();
        }
    }
    pub(super) fn cleanup(&mut self) -> Result<bool> {
        if !self.cancelled {
            return Err(refusal("original signature cleanup is not fenced"));
        }
        self.original.as_mut().map_or(Ok(!self.attempted), |owner| {
            owner.cleanup_exited().map_err(persist)
        })
    }
}
impl Drop for SystemSignatureCheck {
    fn drop(&mut self) {
        self.cancel();
    }
}
pub(super) fn helper_check(binding: &Binding, source: &InstalledSource, step: u8) -> Result<Check> {
    let root = source
        .observation()
        .path
        .parent()
        .ok_or_else(|| refusal("original installed parent absent"))?;
    Check::prepare_installed_identity(binding, root, source.verification_directory()?, step)
}

#[cfg(all(test, target_os = "macos"))]
#[path = "installed_identity_cleanup_tests.rs"]
mod cleanup_tests;
