//! Guard-bound original installed inputs and current cohort for inert planning.
//! This supplies no rollout enrollment, installation input or callback grant.
use super::*;
use codeswitch_storage::CurrentReleaseCohort;

impl InstalledIdentityVerifier<'static> {
    /// Inert current-base planning for the original desktop-owned verifier.
    /// This obtains the Store only from its retained native service, never from
    /// a caller path or historical receipt. The supplied lease must be the
    /// original pre-open base owner retained by that same desktop slot.
    pub fn plan_for_current_base(
        &mut self,
        base: &codeswitch_storage::RetainedApplicationLockLease,
    ) -> Result<super::super::UpdatePlan> {
        let service = match &self.gate.store {
            IdentityStore::Owned(service) => Arc::clone(service),
            IdentityStore::Borrowed(_) => {
                return Err(refusal(
                    "planning requires the original native service owner",
                ));
            }
        };
        let store = &service.store;
        let dispatch = store.dispatch_guard().map_err(persist)?;
        let base = store
            .release_base_with_dispatch(&dispatch, base)
            .map_err(persist)?;
        let cohort = store
            .current_release_cohort(&dispatch, base)
            .map_err(persist)?;
        // The Arc above keeps this exact Store stable across the mutable
        // verifier borrow. No Store getter or arbitrary callback is exposed.
        self.verified_with_dispatch(&dispatch)?
            .plan_with_cohort(&dispatch, &cohort, None)
    }
}

impl IdentityGate<'_> {
    /// Joins the original current Core to storage's exact live base selection.
    /// This check alone says nothing about installed signatures or execution.
    fn rollout_id_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        cohort: &CurrentReleaseCohort<'_, '_>,
    ) -> Result<Uuid> {
        self.run_with_dispatch(dispatch, || {
            cohort
                .cohort_id_with_dispatch(self.store.get(), dispatch)
                .map_err(persist)
        })
    }
}

impl<'s> InstalledIdentityVerifier<'s> {
    /// Borrows only the original verified owner while the caller holds this
    /// exact Store's dispatch guard. No nested dispatch acquisition occurs.
    /// The guard, original Store/Core, Stop and physical inputs are rechecked.
    pub fn verified_with_dispatch(
        &mut self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<VerifiedInstalledRelease<'_, 's>> {
        if self.failed || self.completed != bundle_commands::CHECKS {
            return Err(refusal("actual installed signature checks are incomplete"));
        }
        self.original_with_gate(&WithDispatch {
            gate: &self.gate,
            dispatch,
        })?;
        Ok(VerifiedInstalledRelease { owner: self })
    }
}

impl VerifiedInstalledRelease<'_, '_> {
    /// Derives inert rollout planning inputs from the two original native
    /// owners. Saved observations, paths and caller-built installation metadata
    /// are not inputs. Production publisher trust remains a separate fixed gate.
    /// No download, replacement or installation capability escapes this call.
    pub fn plan_with_cohort(
        &self,
        dispatch: &DispatchGuard<'_>,
        cohort: &CurrentReleaseCohort<'_, '_>,
        backup: Option<&super::super::AuthenticatedBackupObservation>,
    ) -> Result<super::super::UpdatePlan> {
        self.revalidate_with_dispatch(dispatch)?;
        let rollout_id = self.owner.gate.rollout_id_with_dispatch(dispatch, cohort)?;
        let installed = super::super::NativeInstallation {
            release_sequence: self.owner.resource.release_sequence,
            version: self.owner.resource.version,
            channel: self.owner.resource.channel,
            // LoadedImage exists only after the actual current aarch64 macOS
            // image and both held application/helper architectures agree.
            platform: super::super::ReleasePlatform::MacosAarch64,
            macos_version: self.owner.image.macos_version,
            rollout_id,
        };
        let service =
            super::super::ReleaseUpdateService::new(self.owner.gate.store.get(), installed);
        let plan = service.plan_with_dispatch(dispatch, backup, super::super::now)?;
        self.revalidate_with_dispatch(dispatch)?;
        if self.owner.gate.rollout_id_with_dispatch(dispatch, cohort)? != rollout_id {
            return Err(refusal("the original current rollout identity changed"));
        }
        // Physical owner checks can take time. Reauthenticate the same current
        // manifest and its expiry after them, without reacquiring dispatch or
        // accepting another manifest/plan as an implicit retry.
        let current = service.plan_with_dispatch(dispatch, backup, super::super::now)?;
        if current != plan || current.execution_available {
            return Err(refusal("the original inert release plan changed"));
        }
        self.owner.gate.run_with_dispatch(dispatch, || Ok(current))
    }

    /// Historical observation revalidation only. A separately issued live
    /// original enrollment/selection borrow remains necessary for planning.
    pub fn revalidate_with_dispatch(&self, dispatch: &DispatchGuard<'_>) -> Result<()> {
        if self.owner.failed || self.owner.completed != bundle_commands::CHECKS {
            return Err(refusal("actual installed signature checks are incomplete"));
        }
        self.owner.original_with_gate(&WithDispatch {
            gate: &self.owner.gate,
            dispatch,
        })
    }

    pub fn observation_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<InstalledReleaseObservation> {
        self.revalidate_with_dispatch(dispatch)?;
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
#[path = "installed_identity_cohort_tests.rs"]
mod tests;
