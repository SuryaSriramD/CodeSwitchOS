//! One setup-owned current-app verification, never an update/install permit.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::release_update_broker::RetainedIdentity;
use codeswitch_orchestrator::release_update::ArtifactStageStop;

pub(crate) struct Original {
    _ticket: Ticket,
    _resources: Arc<Resources>,
    slot: Arc<RetainedIdentity>,
}
impl Original {
    pub(crate) fn retain(
        activity: &Arc<NativeActivity>,
        request: Uuid,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
        stop: ArtifactStageStop,
    ) -> Result<Self> {
        // The fixed family is one original for this setup ledger, including
        // after another broker/controller was dropped. A new UUID cannot bypass.
        let mut ticket = {
            let mut inner = activity.lock()?;
            if request.is_nil()
                || inner.capture.is_some()
                || inner.entries.len() >= LIMIT
                || inner
                    .entries
                    .keys()
                    .any(|(family, _)| *family == Family::ReleaseIdentity)
            {
                return Err(UNAVAILABLE.into());
            }
            let generation = next(&mut inner)?;
            inner.entries.insert(
                (Family::ReleaseIdentity, request),
                Entry {
                    family: Family::ReleaseIdentity,
                    original: request,
                    generation,
                    state: State::Held,
                    attempted: false,
                },
            );
            Ticket {
                owner: Arc::clone(activity),
                family: Family::ReleaseIdentity,
                original: request,
                generation,
                returned: false,
            }
        };
        // Registration precedes extraction/cloning of actual native sources.
        let resources = ticket.bind_runtime(runtime, Scope::ReleaseIdentity)?;
        let slot = RetainedIdentity::new(
            request,
            Arc::clone(resources.service()),
            Arc::clone(resources.session()),
            Arc::clone(resources.blobs()),
            resources
                .application_lock()
                .try_clone()
                .map_err(|_| UNAVAILABLE)?,
            stop,
        );
        resources
            .release_identity
            .set(Arc::clone(&slot))
            .map_err(|_| UNAVAILABLE)?;
        ticket.begin()?;
        Ok(Self {
            _ticket: ticket,
            _resources: resources,
            slot,
        })
    }
    pub(crate) fn slot(&self) -> &Arc<RetainedIdentity> {
        &self.slot
    }
}
// Ticket Drop leaves a recovery entry. Resources retain the same native slot,
// which has no Ticket/ledger/controller backlink and cannot retire this family.

#[cfg(test)]
#[path = "native_activity_release_update_tests.rs"]
mod tests;
