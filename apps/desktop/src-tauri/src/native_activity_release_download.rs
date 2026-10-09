//! The single setup-ledger candidate transfer is registered before extraction,
//! staging intent, file creation or spawn. No completion retires this family.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::release_update_broker::{download::RetainedDownload, RetainedIdentity};
use codeswitch_orchestrator::release_update::ArtifactStageStop;

pub(crate) struct Original {
    _ticket: Ticket,
    _resources: Arc<Resources>,
    slot: Arc<RetainedDownload>,
}
impl Original {
    pub(crate) fn retain(
        activity: &Arc<NativeActivity>,
        request: Uuid,
        runtime: &Arc<Mutex<crate::DesktopRuntime>>,
        identity: &Arc<RetainedIdentity>,
        stop: ArtifactStageStop,
    ) -> Result<Self> {
        let mut ticket = {
            let mut inner = activity.lock()?;
            if request.is_nil()
                || inner.capture.is_some()
                || inner.entries.len() >= LIMIT
                || inner
                    .entries
                    .keys()
                    .any(|(family, _)| *family == Family::ReleaseDownload)
            {
                return Err(UNAVAILABLE.into());
            }
            let generation = next(&mut inner)?;
            inner.entries.insert(
                (Family::ReleaseDownload, request),
                Entry {
                    family: Family::ReleaseDownload,
                    original: request,
                    generation,
                    state: State::Held,
                    attempted: false,
                },
            );
            Ticket {
                owner: Arc::clone(activity),
                family: Family::ReleaseDownload,
                original: request,
                generation,
                returned: false,
            }
        };
        let resources = ticket.bind_runtime(runtime, Scope::ReleaseDownload)?;
        let slot = RetainedDownload::new(
            request,
            Arc::clone(identity),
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
            .release_download
            .set(Arc::clone(&slot))
            .map_err(|_| UNAVAILABLE)?;
        ticket.begin()?;
        Ok(Self {
            _ticket: ticket,
            _resources: resources,
            slot,
        })
    }
    /// Retain and release the actual original worker while collection is closed
    /// against this admission. No status or reconstructed slot can call this.
    pub(crate) fn start(&self) -> Result<()> {
        let mut inner = self._ticket.owner.lock()?;
        if inner.capture.is_some()
            || !self._ticket.exact(&mut inner)?.attempted
            || inner
                .resources
                .get(&(Family::ReleaseDownload, self._ticket.original))
                .is_none_or(|held| !Arc::ptr_eq(held, &self._resources))
            || self
                ._resources
                .release_download
                .get()
                .is_none_or(|slot| !Arc::ptr_eq(slot, &self.slot))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        self.slot.start()
    }
    pub(crate) fn slot(&self) -> &Arc<RetainedDownload> {
        &self.slot
    }
}
