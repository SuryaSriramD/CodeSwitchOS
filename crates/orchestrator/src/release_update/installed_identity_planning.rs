//! Guard-bound original installed inputs for a future typed planner join.
//! This supplies no rollout enrollment, installation input or callback grant.
use super::*;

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
