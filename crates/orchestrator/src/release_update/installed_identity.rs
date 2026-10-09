//! Original current-app verification. No restore/adopt/path constructor, helper
//! execution before system signature bootstrap, rollout allocation or install.
use super::{
    bundle::{EffectGate, GuardedEffectGate, WithDispatch},
    bundle_commands::{self, Check},
    bundle_policy as policy, compatibility, installed_identity_resource as resource,
    installed_image::LoadedImage,
    persist,
    preservation_source::InstalledSource,
    refusal, ArtifactStageStop, BundleCompatibilityObservation, BundlePublisherObservation,
    InstalledBundleObservation, NativeBundleTrust, ReleaseChannel, ReleaseVersion,
    PRODUCTION_BUNDLE_TRUST,
};
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    Result,
};
use codeswitch_providers::connection::inspection::MeasuredExecutable;
use codeswitch_storage::{DispatchGuard, Store};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "installed_identity_commands.rs"]
mod commands;
#[path = "download_owned.rs"]
pub(super) mod download_owned;
#[path = "installed_identity_planning.rs"]
mod planning;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledReleaseObservation {
    pub request_id: Uuid,
    pub release_sequence: u64,
    pub channel: ReleaseChannel,
    pub version: ReleaseVersion,
    pub macos_version: ReleaseVersion,
    pub source: InstalledBundleObservation,
    pub compatibility: BundleCompatibilityObservation,
    pub identity_sha256: String,
    pub completed_checks: u8,
    pub execution_available: bool,
}
/// Exact original verification recipe, private to the native owner/commands.
pub(super) struct Binding {
    pub request: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub identity_sha256: String,
    pub source_sha256: String,
    pub authority_digest: String,
    pub version: ReleaseVersion,
    pub publisher: BundlePublisherObservation,
    pub helper: MeasuredExecutable,
    pub tools: Vec<MeasuredExecutable>,
}
pub(super) struct IdentityGate<'s> {
    store: IdentityStore<'s>,
    instance: Uuid,
    generation: u64,
    stop: ArtifactStageStop,
    deadline: Instant,
}
enum IdentityStore<'s> {
    Borrowed(&'s Store),
    Owned(Arc<CoordinatorService>),
}
impl IdentityStore<'_> {
    fn get(&self) -> &Store {
        match self {
            Self::Borrowed(store) => store,
            Self::Owned(service) => &service.store,
        }
    }
}
impl EffectGate for IdentityGate<'_> {
    fn run<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        let store = self.store.get();
        let dispatch = store.dispatch_guard().map_err(persist)?;
        self.run_with_dispatch(&dispatch, effect)
    }
}
impl GuardedEffectGate for IdentityGate<'_> {
    fn run_with_dispatch<T>(
        &self,
        dispatch: &DispatchGuard<'_>,
        effect: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let store = self.store.get();
        store.validate_dispatch_guard(dispatch).map_err(persist)?;
        if self.stop.is_cancelled() || Instant::now() >= self.deadline {
            return Err(refusal(
                "original installed identity check is stopped or expired",
            ));
        }
        let current = ExecutionAuthority::new(store).snapshot()?;
        if current.core_instance != Some(self.instance)
            || current.core_generation != self.generation
        {
            return Err(refusal(
                "original installed identity check belongs to a fenced core",
            ));
        }
        let value = effect()?;
        store.validate_dispatch_guard(dispatch).map_err(persist)?;
        Ok(value)
    }
}
enum OriginalCheck {
    System(Box<commands::SystemSignatureCheck>),
    Helper(Box<Check>),
}
impl OriginalCheck {
    fn poll(&mut self) -> Result<bool> {
        match self {
            Self::System(c) => c.poll(),
            Self::Helper(c) => c.poll(),
        }
    }
    fn cancel(&mut self) {
        match self {
            Self::System(c) => c.cancel(),
            Self::Helper(c) => c.cancel(),
        }
    }
    fn cleanup(&mut self) -> Result<bool> {
        match self {
            Self::System(c) => c.cleanup(),
            Self::Helper(c) => c.poll_cleanup(),
        }
    }
}
/// Retains exact source descriptors, loaded image, recipe and every original
/// process. It is not a startup census or a prepared replacement owner.
pub struct InstalledIdentityVerifier<'s> {
    gate: IdentityGate<'s>,
    source: InstalledSource,
    image: LoadedImage,
    resource: resource::ReleaseIdentityResource,
    compatibility: BundleCompatibilityObservation,
    binding: Binding,
    checks: Vec<OriginalCheck>,
    completed: u8,
    failed: bool,
}
/// This borrow can exist only after actual original checks. JSON/old results
/// cannot construct it. All retained check/source resources outlive the borrow.
pub struct VerifiedInstalledRelease<'v, 's> {
    owner: &'v mut InstalledIdentityVerifier<'s>,
}

fn bytes(source: &InstalledSource, path: &str, limit: u64) -> Result<Vec<u8>> {
    let mut file = source
        .compatibility_file(path, limit)?
        .ok_or_else(|| refusal("original installed identity resource is absent"))?;
    let size = file.metadata().map_err(persist)?.len();
    let mut value = vec![0; size as usize];
    file.read_exact(&mut value).map_err(persist)?;
    Ok(value)
}
fn passive(
    source: &InstalledSource,
) -> Result<(
    resource::ReleaseIdentityResource,
    BundleCompatibilityObservation,
    String,
)> {
    let app = source
        .compatibility_file(policy::MAIN, policy::MAX_FILE)?
        .ok_or_else(|| refusal("original main binary absent"))?;
    let helper = source
        .compatibility_file(policy::HELPER, policy::MAX_FILE)?
        .ok_or_else(|| refusal("original helper absent"))?;
    let version = compatibility::binary(&app, compatibility::Kind::Application)?.version;
    let compatibility = compatibility::match_resource(
        &bytes(source, compatibility::RESOURCE, compatibility::MAX_RESOURCE)?,
        &app,
        &helper,
        version,
    )?;
    let raw = bytes(source, resource::RESOURCE, resource::MAX_BYTES as u64)?;
    let value = resource::ReleaseIdentityResource::parse(&raw, &compatibility)?;
    Ok((value, compatibility, format!("{:x}", Sha256::digest(raw))))
}
impl<'s> InstalledIdentityVerifier<'s> {
    pub fn prepare(store: &'s Store, core: &CoreSession, request: Uuid) -> Result<Self> {
        Self::with_native_trust(store, core, request, PRODUCTION_BUNDLE_TRUST)
    }
    /// Native-only trust composition; IPC must never nominate Team/identifier.
    pub fn with_native_trust(
        store: &'s Store,
        core: &CoreSession,
        request: Uuid,
        trust: NativeBundleTrust,
    ) -> Result<Self> {
        Self::with_store(
            IdentityStore::Borrowed(store),
            core,
            request,
            trust,
            ArtifactStageStop::default(),
        )
    }
    fn with_store(
        store: IdentityStore<'s>,
        core: &CoreSession,
        request: Uuid,
        trust: NativeBundleTrust,
        stop: ArtifactStageStop,
    ) -> Result<Self> {
        let publisher = trust.observation()?; // Refuse unprovisioned production before reading an app.
        if request.is_nil() {
            return Err(refusal("original installed identity UUID required"));
        }
        let gate = IdentityGate {
            store,
            instance: core.instance(),
            generation: core.generation(),
            stop,
            deadline: Instant::now() + Duration::from_secs(300),
        };
        let image = gate.run(LoadedImage::capture)?;
        let source = InstalledSource::capture_current(&gate)?;
        let (resource, compatibility, identity_sha256) = gate.run(|| passive(&source))?;
        if image.build_uuid != resource.application_build_uuid {
            return Err(refusal("on-disk app is not the actual loaded main build"));
        }
        let helper_path = source
            .observation()
            .path
            .parent()
            .ok_or_else(|| refusal("installed parent absent"))?
            .join(policy::HELPER);
        let helper = gate.run(|| {
            codeswitch_providers::qualification::measure_runtime_file(&helper_path)
                .map(|m| m.runtime().clone())
                .map_err(|_| refusal("original installed helper could not be measured"))
        })?;
        let tools = gate.run(bundle_commands::measure_tools)?;
        bundle_commands::validate_measurements(&helper, &tools)?;
        source.verify(&gate)?;
        image.revalidate()?;
        let source_sha256 = source.observation().inventory_sha256.clone();
        let authority_digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    "CodeSwitchOS-installed-identity-v1",
                    request,
                    core.instance(),
                    core.generation(),
                    &identity_sha256,
                    &source_sha256,
                    &helper,
                    &tools,
                    &publisher
                ))
                .map_err(persist)?
            )
        );
        let version = resource.version;
        Ok(Self {
            gate,
            source,
            image,
            resource,
            compatibility,
            binding: Binding {
                request,
                core_instance: core.instance(),
                core_generation: core.generation(),
                identity_sha256,
                source_sha256,
                authority_digest,
                version,
                publisher,
                helper,
                tools,
            },
            checks: Vec::new(),
            completed: 0,
            failed: false,
        })
    }
    pub fn request_id(&self) -> Uuid {
        self.binding.request
    }
    pub fn stop_handle(&self) -> ArtifactStageStop {
        self.gate.stop.clone()
    }
    fn original(&self) -> Result<()> {
        self.original_with_gate(&self.gate)
    }
    fn original_with_gate(&self, gate: &impl EffectGate) -> Result<()> {
        gate.check()?;
        self.image.revalidate()?;
        self.source.verify(gate)?;
        let (resource, compatibility, digest) = gate.run(|| passive(&self.source))?;
        if resource != self.resource
            || compatibility != self.compatibility
            || digest != self.binding.identity_sha256
            || self.image.build_uuid != resource.application_build_uuid
        {
            return Err(refusal("original installed release inputs changed"));
        }
        codeswitch_providers::qualification::verify_file_identity(&self.binding.helper)
            .map_err(|_| refusal("original helper identity changed"))?;
        gate.check()?;
        Ok(())
    }
    /// One original launch/poll step. Errors permanently fence positive use;
    /// caller retains this owner and may only inspect/cancel its original work.
    pub fn step(&mut self) -> Result<bool> {
        if self.failed {
            return Err(refusal("original installed verification is uncertain"));
        }
        let result = self.step_original();
        if result.is_err() {
            self.failed = true;
            self.stop();
        }
        result
    }
    fn step_original(&mut self) -> Result<bool> {
        self.gate.check()?;
        if self.completed == bundle_commands::CHECKS {
            self.original()?;
            return Ok(true);
        }
        let index = usize::from(self.completed);
        if self.checks.len() == index {
            self.original()?;
            if self.completed < 2 {
                let check = commands::SystemSignatureCheck::prepare(
                    &self.binding,
                    &self.source,
                    self.completed,
                )?;
                self.checks.push(OriginalCheck::System(Box::new(check))); // Original holder before spawn.
                let OriginalCheck::System(check) = &mut self.checks[index] else {
                    unreachable!()
                };
                self.gate.run(|| check.launch())?;
            } else {
                // Both actual fixed-system requirement checks have finished;
                // source/loaded bytes were revalidated immediately above.
                let check = commands::helper_check(&self.binding, &self.source, self.completed)?;
                self.checks.push(OriginalCheck::Helper(Box::new(check)));
                let OriginalCheck::Helper(check) = &mut self.checks[index] else {
                    unreachable!()
                };
                self.gate.run(|| check.launch())?;
            }
            return Ok(false);
        }
        if self.checks.len() != index + 1 {
            return Err(refusal("original verification step sequence differs"));
        }
        if self.gate.run(|| self.checks[index].poll())? {
            self.original()?;
            self.completed += 1;
        }
        Ok(self.completed == bundle_commands::CHECKS)
    }
    pub fn verified(&mut self) -> Result<VerifiedInstalledRelease<'_, 's>> {
        if self.failed || self.completed != bundle_commands::CHECKS {
            return Err(refusal("actual installed signature checks are incomplete"));
        }
        self.original()?;
        Ok(VerifiedInstalledRelease { owner: self })
    }
    pub fn stop(&mut self) {
        self.gate.stop.cancel();
        self.failed = true;
        for check in &mut self.checks {
            check.cancel();
        }
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        if !self.gate.stop.is_cancelled() {
            return Err(refusal("original identity cleanup was not requested"));
        }
        let mut all = true;
        for check in &mut self.checks {
            all &= check.cleanup()?;
        }
        Ok(all)
    }
}
impl InstalledIdentityVerifier<'static> {
    /// Retains the exact original native service/Store without a self-reference.
    /// Used by the setup-owned desktop slot; never accepts a path or saved view.
    pub fn prepare_owned(
        service: Arc<CoordinatorService>,
        core: &CoreSession,
        request: Uuid,
        stop: ArtifactStageStop,
    ) -> Result<Self> {
        Self::with_store(
            IdentityStore::Owned(service),
            core,
            request,
            PRODUCTION_BUNDLE_TRUST,
            stop,
        )
    }
    /// Readiness only. It cannot authenticate a bundle or grant a check.
    pub fn production_publisher_provisioned() -> bool {
        PRODUCTION_BUNDLE_TRUST.observation().is_ok()
    }
}
impl Drop for InstalledIdentityVerifier<'_> {
    fn drop(&mut self) {
        self.stop();
    }
}
impl VerifiedInstalledRelease<'_, '_> {
    pub fn observation(&self) -> Result<InstalledReleaseObservation> {
        self.owner.original()?;
        Ok(InstalledReleaseObservation {
            request_id: self.owner.binding.request,
            release_sequence: self.owner.resource.release_sequence,
            channel: self.owner.resource.channel,
            version: self.owner.resource.version,
            macos_version: self.owner.image.macos_version,
            source: self.owner.source.observation().clone(),
            compatibility: self.owner.compatibility.clone(),
            identity_sha256: self.owner.binding.identity_sha256.clone(),
            completed_checks: self.owner.completed,
            execution_available: false,
        })
    }
}
#[cfg(test)]
#[path = "installed_identity_tests.rs"]
mod tests;
