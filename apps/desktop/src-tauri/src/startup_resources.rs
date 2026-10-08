//! Exact native resources before normal desktop runtime publication.
//!
//! This owner defers its publication while a scoped borrow exists. It does NOT
//! certify all-writer quiescence, old-child settlement, backup readiness or
//! archive activation. Those require the separate original native census.
use crate::application_lock::ApplicationOwnership;
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::BlobStore;
use std::sync::Arc;

/// Consumes the actual startup values before any Backend/Inputs Arc or job is
/// published. No constructor accepts paths, observations, booleans or receipts.
/// In production, construct only at open_service's pre-background-job boundary.
pub(crate) struct UnpublishedStartupResources {
    service: CoordinatorService,
    blobs: BlobStore,
    session: CoreSession,
    ownership: ApplicationOwnership,
}

/// Borrowed original objects, not a quiescence capability. No Clone/Serde and
/// no method that creates runtime Arcs. Its scope ends before publication.
pub(crate) struct UnpublishedStartupBorrow<'a> {
    service: &'a CoordinatorService,
    blobs: &'a BlobStore,
    session: &'a CoreSession,
    ownership: &'a ApplicationOwnership,
}

/// Consuming handoff to DesktopRuntime. This is the first Arc publication path
/// provided by this owner; no claim about the number of subsequent writers.
pub(crate) struct PublishedStartupResources {
    pub(crate) service: Arc<CoordinatorService>,
    pub(crate) blobs: Arc<BlobStore>,
    pub(crate) session: Arc<CoreSession>,
    pub(crate) ownership: ApplicationOwnership,
}

impl UnpublishedStartupResources {
    pub(crate) fn new(
        service: CoordinatorService,
        blobs: BlobStore,
        session: CoreSession,
        ownership: ApplicationOwnership,
    ) -> Self {
        Self {
            service,
            blobs,
            session,
            ownership,
        }
    }

    /// The higher-ranked borrow prevents references borrowed from this owner
    /// from escaping as R. It does not prevent native methods from creating
    /// independently owned producer handles. Work must not spawn native jobs
    /// or export those handles; that trusted call-site restriction and complete
    /// old-owner census are separate, mandatory integration requirements.
    pub(crate) fn with_unpublished<R>(
        &mut self,
        work: impl for<'a> FnOnce(UnpublishedStartupBorrow<'a>) -> R,
    ) -> R {
        work(UnpublishedStartupBorrow {
            service: &self.service,
            blobs: &self.blobs,
            session: &self.session,
            ownership: &self.ownership,
        })
    }

    pub(crate) fn publish(self) -> PublishedStartupResources {
        PublishedStartupResources {
            service: Arc::new(self.service),
            blobs: Arc::new(self.blobs),
            session: Arc::new(self.session),
            ownership: self.ownership,
        }
    }
}

impl UnpublishedStartupBorrow<'_> {
    pub(crate) fn service(&self) -> &CoordinatorService {
        self.service
    }
    // Reserved for the guard-bound startup backup join. CaptureState restoration
    // currently needs only service/session; do not fabricate a read to imply use.
    #[allow(dead_code)]
    pub(crate) fn blobs(&self) -> &BlobStore {
        self.blobs
    }
    pub(crate) fn session(&self) -> &CoreSession {
        self.session
    }
    #[allow(dead_code)] // Same future original-lock join as blobs(), never a census.
    pub(crate) fn ownership(&self) -> &ApplicationOwnership {
        self.ownership
    }
}
