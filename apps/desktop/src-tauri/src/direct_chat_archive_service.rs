//! Actual archive ChatService construction uses native startup resources and the
//! original pending container, without reading or repairing the legacy Journal.
//! No qualified startup producer exists yet: normal preparation refuses before
//! minting a submit-ready handle, and historical Send recovery remains separate.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;

const SOURCE: &str = "The original conversation service belongs to another storage source or native connection. Its retained work requires recovery.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::direct_chat) enum StorageSource {
    Legacy,
    Archive(OrdinaryHistoryMode),
}

impl DirectChatBroker {
    /// Actual normal Prepare entry selects the source before opening a service.
    /// A missing/damaged/frozen mode never invokes the legacy constructor.
    #[cfg(test)]
    pub(in crate::direct_chat) fn prepare_from_source(
        &self,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: preparation::PrepareRequest,
    ) -> Result<preparation::PreparedMessage> {
        let backend = Backend::from_runtime(runtime)?;
        match mode(&backend)? {
            OrdinaryHistoryMode::Legacy => {
                self.open(runtime)?.prepare_message(&self.prepared, request)
            }
            OrdinaryHistoryMode::Frozen { .. } => Err(SOURCE.into()),
            OrdinaryHistoryMode::Activated { .. } => self
                .open_archive_backend(backend, Tools::discover)?
                .prepare_message(&self.prepared, request),
        }
    }
    /// The same setup-created broker identity owns this admission after failure;
    /// no alternate service slot/UUID can evade an unknown original startup.
    pub(in crate::direct_chat) fn open_archive_backend(
        &self,
        backend: Backend,
        tools: impl FnOnce() -> Tools,
    ) -> Result<Arc<ChatService>> {
        let expected = mode(&backend)?;
        require_activated(&expected)?;
        let mut slot = self
            .service
            .lock()
            .map_err(|_| "Conversation connection is unavailable")?;
        if let Some(service) = &*slot {
            service.same_archive_backend(&backend, expected)?;
            return Ok(Arc::clone(service));
        }
        let service = Arc::new(ChatService::open_archive_tracked(
            backend,
            tools,
            Arc::clone(&self.lifecycle),
            &self.activity,
            self.publication_original,
            expected,
        )?);
        *slot = Some(Arc::clone(&service));
        Ok(service)
    }
}
impl ChatService {
    fn open_archive_tracked(
        backend: Backend,
        tools: impl FnOnce() -> Tools,
        lifecycle: Arc<Lifecycle>,
        activity: &Arc<crate::native_activity::NativeActivity>,
        original: Uuid,
        expected: OrdinaryHistoryMode,
    ) -> Result<Self> {
        require_activated(&expected)?;
        if mode(&backend)? != expected || lifecycle.closing.load(Ordering::Acquire) {
            return Err(SOURCE.into());
        }
        // Real resources/container are retained before any further fallible
        // initialization. NativeActivity owns the pending Arc; its back-link is
        // weak. A failed constructor cannot remint this broker's original ID.
        let (pending_publications, publication_owner) =
            pending::PendingPublications::tracked(&backend, activity, original)?;
        let archive_runtime = runtime::ArchiveRuntime::new()?;
        let tools = tools();
        let service = Self {
            storage_source: StorageSource::Archive(expected),
            backend,
            tools,
            inner: Mutex::new(Inner {
                revision: 0,
                journal: Journal::default(),
                runtime: BTreeMap::new(),
                inspected: BTreeMap::new(),
                active: BTreeMap::new(),
                storage_failed: false,
                evidence_identities: BTreeMap::new(),
            }),
            pending_publications,
            _publication_owner: publication_owner,
            archive_runtime: Mutex::new(Some(archive_runtime)),
            inspection: Mutex::new(()),
            model_cache: Mutex::new(models::ModelCache::default()),
            lifecycle,
            #[cfg(test)]
            fail_evidence_retention: AtomicBool::new(false),
        };
        service.require_archive_current()?;
        // This marks only successful construction of this fixed container. It
        // proves neither global readiness nor settlement of any retained Send.
        service._publication_owner.startup_complete()?;
        Ok(service)
    }
    pub(in crate::direct_chat) fn require_legacy_source(&self) -> Result<()> {
        if self.storage_source == StorageSource::Legacy {
            Ok(())
        } else {
            Err(SOURCE.into())
        }
    }
    pub(in crate::direct_chat) fn require_archive_current(&self) -> Result<()> {
        let StorageSource::Archive(expected) = &self.storage_source else {
            return Err(SOURCE.into());
        };
        if self.lifecycle.closing.load(Ordering::Acquire) || &mode(&self.backend)? != expected {
            return Err(SOURCE.into());
        }
        Ok(())
    }
    fn same_archive_backend(&self, other: &Backend, expected: OrdinaryHistoryMode) -> Result<()> {
        if self.storage_source != StorageSource::Archive(expected)
            || !Arc::ptr_eq(&self.backend.service, &other.service)
            || !Arc::ptr_eq(&self.backend.session, &other.session)
            || !Arc::ptr_eq(&self.backend.blobs, &other.blobs)
            || self.backend.workspace_root != other.workspace_root
        {
            return Err(SOURCE.into());
        }
        same_application_lock(&self.backend._application_lock, &other._application_lock)?;
        self.require_archive_current()
    }
    pub(in crate::direct_chat) fn refuse_unqualified_archive_prepare(
        &self,
    ) -> Result<preparation::PreparedMessage> {
        self.require_archive_current()?;
        // No saved profile/account/configuration row or renderer DTO can supply
        // RetainedConversationProfile + NativeGuardedLaunch. Do not mint an
        // apparent submit-ready handle until their genuine producer is wired.
        // Fresh current-process host facts explain this refusal; saved inspection
        // reports can never qualify a provider or enable ordinary preparation.
        Err(
            codeswitch_providers::ordinary_isolation_host::observe_continuity_isolation_host()
                .refusal_message()
                .into(),
        )
    }
}
fn mode(backend: &Backend) -> Result<OrdinaryHistoryMode> {
    backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())
}
fn require_activated(mode: &OrdinaryHistoryMode) -> Result<()> {
    if matches!(mode, OrdinaryHistoryMode::Activated { .. }) {
        Ok(())
    } else {
        Err(SOURCE.into())
    }
}

/// Compare the two original opaque acquisitions, not renderer paths or a copied
/// "locked" flag. Current and original base/selected owners must both verify.
pub(in crate::direct_chat) fn same_application_lock(
    original: &crate::application_lock::ApplicationLockLease,
    current: &crate::application_lock::ApplicationLockLease,
) -> Result<()> {
    use crate::application_lock::ApplicationLockLease;
    match (original, current) {
        (
            ApplicationLockLease::Retained {
                base: left,
                selected: ls,
            },
            ApplicationLockLease::Retained {
                base: right,
                selected: rs,
            },
        ) => {
            left.verify_root(right.root_path()).map_err(|_| SOURCE)?;
            right.verify_root(left.root_path()).map_err(|_| SOURCE)?;
            match (ls, rs) {
                (None, None) => Ok(()),
                (Some(left), Some(right)) => {
                    left.verify_root(right.root_path()).map_err(|_| SOURCE)?;
                    right.verify_root(left.root_path()).map_err(|_| SOURCE)?;
                    Ok(())
                }
                _ => Err(SOURCE.into()),
            }
        }
        // Compatibility only for existing private fixtures. Raw files remain
        // unable to construct a production lease, admission or backup owner.
        #[cfg(test)]
        (ApplicationLockLease::LegacyFixture(left), ApplicationLockLease::LegacyFixture(right)) => {
            use std::os::unix::fs::MetadataExt;
            let left = left.metadata().map_err(|_| SOURCE)?;
            let right = right.metadata().map_err(|_| SOURCE)?;
            checked(left.dev() == right.dev() && left.ino() == right.ino())
        }
        #[cfg(test)]
        _ => Err(SOURCE.into()),
    }
}
