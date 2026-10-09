//! Same-process installed owner + current base/cohort, retained by one native
//! worker. The worker creates the existing borrowed transfer on its own stack;
//! no self-reference, serialized owner, new enrollment or transfer replay exists.
use super::super::{
    ArtifactStagingDirectory, Eligibility, NativeInstallation, ReleaseDownload, ReleasePlatform,
    ReleaseUpdateService, RollbackReferences, UpdatePlan,
};
use super::*;
use codeswitch_storage::RetainedApplicationLockLease;
use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt, sync::Mutex};

/// Native composition only. The actual original verifier, service/Core and
/// startup base lease are retained, never reconstructed from their observations.
/// There is deliberately no method that returns an owned `'static` transfer.
pub struct OriginalReleaseDownload {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    base: RetainedApplicationLockLease,
    verifier: Arc<Mutex<InstalledIdentityVerifier<'static>>>,
    verification_request: Uuid,
    request: Uuid,
    installed: NativeInstallation,
    helper: MeasuredExecutable,
    plan: UpdatePlan,
    stop: ArtifactStageStop,
    attempted: bool,
}

fn unavailable() -> crate::Error {
    refusal("the original installed download owner or current native profile is unavailable")
}

fn installed(original: &InstalledIdentityVerifier<'_>, rollout_id: Uuid) -> NativeInstallation {
    NativeInstallation {
        release_sequence: original.resource.release_sequence,
        version: original.resource.version,
        channel: original.resource.channel,
        platform: ReleasePlatform::MacosAarch64,
        macos_version: original.image.macos_version,
        rollout_id,
    }
}

impl OriginalReleaseDownload {
    /// The setup-owned caller fixes `request` and registers its retained activity
    /// before this call. No caller URL, helper measurement or installation DTO is
    /// accepted. A historical cohort alone is never a current base capability.
    pub fn prepare(
        service: Arc<CoordinatorService>,
        core: Arc<CoreSession>,
        base: RetainedApplicationLockLease,
        verifier: Arc<Mutex<InstalledIdentityVerifier<'static>>>,
        request: Uuid,
        stop: ArtifactStageStop,
    ) -> Result<Self> {
        if request.is_nil() || stop.is_cancelled() {
            return Err(unavailable());
        }
        let (verification_request, installation, helper, plan) = {
            let mut original = verifier.try_lock().map_err(|_| unavailable())?;
            let IdentityStore::Owned(owner) = &original.gate.store else {
                return Err(unavailable());
            };
            if !Arc::ptr_eq(owner, &service)
                || original.binding.core_instance != core.instance()
                || original.binding.core_generation != core.generation()
            {
                return Err(unavailable());
            }
            let dispatch = service.store.dispatch_guard().map_err(persist)?;
            let current_base = service
                .store
                .release_base_with_dispatch(&dispatch, &base)
                .map_err(persist)?;
            let cohort = service
                .store
                .current_release_cohort(&dispatch, current_base)
                .map_err(persist)?;
            let rollout = cohort
                .cohort_id_with_dispatch(&service.store, &dispatch)
                .map_err(persist)?;
            let plan = original
                .verified_with_dispatch(&dispatch)?
                .plan_with_cohort(&dispatch, &cohort, None)?;
            if plan.eligibility != Eligibility::MetadataEligible || plan.execution_available {
                return Err(unavailable());
            }
            (
                original.request_id(),
                installed(&original, rollout),
                original.binding.helper.clone(),
                plan,
            )
        };
        if stop.is_cancelled() {
            return Err(unavailable());
        }
        Ok(Self {
            service,
            core,
            base,
            verifier,
            verification_request,
            request,
            installed: installation,
            helper,
            plan,
            stop,
            attempted: false,
        })
    }

    pub fn request_id(&self) -> Uuid {
        self.request
    }

    /// Exactly one callback scope retains the actual transfer. Native workers
    /// keep this call on their stack across status/recovery commands. Returning
    /// or panicking never permits another callback or transport attempt.
    pub fn with_original_owner<R>(
        &mut self,
        effect: impl FnOnce(&mut ReleaseDownload<'_>) -> R,
    ) -> Result<R> {
        if self.attempted {
            return Err(unavailable());
        }
        self.attempted = true; // Before opening descriptors or preparing a runtime.
        let binding = DownloadEffectBinding { owner: self };
        let directory = {
            let dispatch = self.service.store.dispatch_guard().map_err(persist)?;
            binding.check(&self.service.store, &dispatch, true)?;
            // Existing original private base only. No mkdir or path-selected
            // destination. The stage journal precedes its exclusive UUID leaf.
            let directory = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(self.base.root_path())
                .map_err(persist)?;
            let directory =
                ArtifactStagingDirectory::from_private_directory(self.base.root_path(), directory)?;
            binding.check(&self.service.store, &dispatch, false)?;
            directory
        };
        let service = ReleaseUpdateService::new(&self.service.store, self.installed.clone());
        let mut original = service.prepare_release_download(
            &self.core,
            self.request,
            &self.plan.manifest,
            directory,
            RollbackReferences::default(),
            self.helper.clone(),
        )?;
        original.bind_original_owner(&binding, self.stop.clone())?;
        Ok(effect(&mut original))
    }
}

/// Sealed and borrowing the original worker context. Only this module can mint
/// it; stage effects cannot replace it with paths, hashes or generic callbacks.
pub(crate) struct DownloadEffectBinding<'a> {
    owner: &'a OriginalReleaseDownload,
}
impl DownloadEffectBinding<'_> {
    pub(crate) fn preparation_inputs(
        &self,
        store: &Store,
        request: Uuid,
    ) -> Result<(
        CoreSession,
        MeasuredExecutable,
        super::super::NativeBundleTrust,
    )> {
        // Fixed native production trust is checked before any system-tool
        // measurement or extraction. A publisher observation is not a key.
        let trust = super::super::PRODUCTION_BUNDLE_TRUST;
        let publisher = trust.observation()?;
        if request != self.owner.request {
            return Err(unavailable());
        }
        let dispatch = store.dispatch_guard().map_err(persist)?;
        self.check(store, &dispatch, true)?;
        let verifier = self.owner.verifier.try_lock().map_err(|_| unavailable())?;
        if verifier.binding.publisher != publisher {
            return Err(unavailable());
        }
        let inputs = ((*self.owner.core).clone(), self.owner.helper.clone(), trust);
        drop(verifier);
        self.check(store, &dispatch, false)?;
        Ok(inputs)
    }

    pub(crate) fn check(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
        full: bool,
    ) -> Result<()> {
        let owner = self.owner;
        if !std::ptr::eq(store, &owner.service.store) || owner.stop.is_cancelled() {
            return Err(unavailable());
        }
        store.validate_dispatch_guard(dispatch).map_err(persist)?;
        // Never block on verifier while holding dispatch. Planning uses verifier
        // -> dispatch; contention here conservatively stops this original.
        let mut verifier = owner.verifier.try_lock().map_err(|_| unavailable())?;
        let IdentityStore::Owned(service) = &verifier.gate.store else {
            return Err(unavailable());
        };
        if !Arc::ptr_eq(service, &owner.service)
            || verifier.request_id() != owner.verification_request
            || verifier.binding.core_instance != owner.core.instance()
            || verifier.binding.core_generation != owner.core.generation()
            || verifier.failed
            || verifier.completed != bundle_commands::CHECKS
        {
            return Err(unavailable());
        }
        let base = store
            .release_base_with_dispatch(dispatch, &owner.base)
            .map_err(persist)?;
        let cohort = store
            .current_release_cohort(dispatch, base)
            .map_err(persist)?;
        if cohort
            .cohort_id_with_dispatch(store, dispatch)
            .map_err(persist)?
            != owner.installed.rollout_id
        {
            return Err(unavailable());
        }
        if full {
            verifier.verified_with_dispatch(dispatch)?;
        } else {
            // Same already-verified descriptors/loaded image; this is an identity
            // recheck, not a new signature/content verification. Full original
            // tree verification brackets the transfer's successful completion.
            let gate = WithDispatch {
                gate: &verifier.gate,
                dispatch,
            };
            gate.check()?;
            verifier.image.revalidate()?;
            check_poll_source(&verifier.source)?;
            let (resource, compatibility, digest) = gate.run(|| passive(&verifier.source))?;
            if resource != verifier.resource
                || compatibility != verifier.compatibility
                || digest != verifier.binding.identity_sha256
                || verifier.image.build_uuid != resource.application_build_uuid
            {
                return Err(unavailable());
            }
            codeswitch_providers::qualification::verify_file_identity(&verifier.binding.helper)
                .map_err(|_| unavailable())?;
            gate.check()?;
        }
        let current = ReleaseUpdateService::new(store, owner.installed.clone())
            .plan_with_dispatch(dispatch, None, super::super::now)?;
        if current != owner.plan || current.execution_available || owner.stop.is_cancelled() {
            return Err(unavailable());
        }
        // The cohort owns this exact original base borrow after construction.
        // Recheck that retained base and its immutable enrollment together.
        cohort
            .revalidate_with_dispatch(store, dispatch)
            .map_err(persist)?;
        verifier.gate.run_with_dispatch(dispatch, || Ok(()))
    }
}

// Exact fixed inputs are stamp-checked between polls. Auxiliary bundle contents
// are fully rehashed by verified_with_dispatch before/after completion. This
// helper cannot verify signing, a loaded image, a cohort, or a transfer owner.
fn check_poll_source(source: &InstalledSource) -> Result<()> {
    source.verify_root()?;
    for (path, limit) in [
        (policy::INFO, 64 * 1024),
        (policy::MAIN, policy::MAX_FILE),
        (policy::HELPER, policy::MAX_FILE),
    ] {
        source
            .compatibility_file(path, limit)?
            .ok_or_else(unavailable)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "download_owned_tests.rs"]
mod tests;
