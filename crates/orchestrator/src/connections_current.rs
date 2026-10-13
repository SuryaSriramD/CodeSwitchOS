//! Core-bound native metadata collection, separate from provider observation and
//! inference. No historical registry can construct either retained owner.
use super::*;
use crate::execution::CoreSession;
use codeswitch_storage::{
    NativeNamespaceCensus, NativeNamespaceCurrent, NativeNamespaceCurrentProgress,
    NativeNamespaceProgress, NativeNamespaceSelection, ProjectionGuard,
};
struct CoreBinding {
    instance: Uuid,
    generation: u64,
    revision: u64,
}
impl CoreBinding {
    fn capture(service: &CoordinatorService, session: &CoreSession) -> Result<Self> {
        Ok(Self {
            instance: session.instance(),
            generation: session.generation(),
            revision: crate::working_copy::check_session(service, session)?,
        })
    }
    fn check(&self, service: &CoordinatorService, session: &CoreSession) -> Result<()> {
        if self.instance != session.instance()
            || self.generation != session.generation()
            || self.revision != crate::working_copy::check_session(service, session)?
        {
            return Err(Error::Permission(
                "Provider connection inspection belongs to a changed Core".into(),
            ));
        }
        Ok(())
    }
}
pub struct ProviderConnectionInspection {
    core: CoreBinding,
    owner: NativeNamespaceCurrent,
}
impl ProviderConnectionInspection {
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        self.owner.progress()
    }
}
pub struct ProviderConnectionInitialization {
    core: CoreBinding,
    original: Uuid,
    owner: NativeNamespaceCensus,
    attempted: bool,
}
impl ProviderConnectionInitialization {
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn progress(&self) -> Result<NativeNamespaceProgress> {
        self.owner.progress().map_err(persistence)
    }
}
impl CoordinatorService {
    pub fn prepare_provider_connection_inspection(
        &self,
        session: &CoreSession,
    ) -> Result<Option<ProviderConnectionInspection>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let core = CoreBinding::capture(self, session)?;
        let owner = self
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections,
            )
            .map_err(persistence)?;
        Ok(owner.map(|owner| ProviderConnectionInspection { core, owner }))
    }
    pub fn advance_provider_connection_inspection(
        &self,
        session: &CoreSession,
        owner: &mut ProviderConnectionInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.core.check(self, session)?;
        self.store
            .advance_native_namespace_current_with_dispatch(&gate, &mut owner.owner)
            .map_err(persistence)
    }
    /// Recheck the exact completed native inspection, not whichever head became
    /// current while the original worker was waiting to publish its result.
    pub fn inspect_original_provider_connections(
        &self,
        session: &CoreSession,
        original: &ProviderConnectionInspection,
    ) -> Result<ConnectionRegistry> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        original.core.check(self, session)?;
        decode_registry(
            self.store
                .read_native_provider_connections_current_owner_with_dispatch(
                    &gate,
                    &original.owner,
                )
                .map_err(persistence)?,
        )
    }
    pub fn inspect_current_provider_connections(
        &self,
        session: &CoreSession,
    ) -> Result<ConnectionRegistry> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        CoreBinding::capture(self, session)?;
        decode_registry(
            self.store
                .read_provider_connections_current_with_dispatch(&gate)
                .map_err(persistence)?,
        )
    }
    pub fn prepare_provider_connection_initialization(
        &self,
        session: &CoreSession,
        original: Uuid,
    ) -> Result<ProviderConnectionInitialization> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let core = CoreBinding::capture(self, session)?;
        let owner = self
            .store
            .begin_native_namespace_census_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections,
                original,
            )
            .map_err(persistence)?;
        Ok(ProviderConnectionInitialization {
            core,
            original,
            owner,
            attempted: false,
        })
    }
    pub fn advance_provider_connection_initialization(
        &self,
        session: &CoreSession,
        owner: &mut ProviderConnectionInitialization,
    ) -> Result<NativeNamespaceProgress> {
        if owner.attempted {
            return Err(Error::InvalidState(
                "Original connection initialization is spent".into(),
            ));
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.core.check(self, session)?;
        self.store
            .advance_native_namespace_census_with_dispatch(&gate, &mut owner.owner)
            .map_err(persistence)
    }
    #[cfg(unix)]
    pub fn finish_fresh_provider_connection_initialization(
        &self,
        session: &CoreSession,
        owner: &mut ProviderConnectionInitialization,
        creation: &mut codeswitch_storage::FreshProviderConnectionsBootstrap,
        base: &codeswitch_storage::RetainedApplicationLockLease,
    ) -> Result<ConnectionRegistry> {
        if owner.attempted {
            return Err(Error::InvalidState(
                "Original connection initialization is spent".into(),
            ));
        }
        owner.attempted = true;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.core.check(self, session)?;
        if creation.original_request_id() != owner.original {
            return Err(Error::InvalidInput(
                "Connection creation original changed".into(),
            ));
        }
        let base = self
            .store
            .release_base_with_dispatch(&gate, base)
            .map_err(persistence)?;
        let original = self
            .store
            .initialize_empty_provider_connections_from_creation_with_dispatch(
                &gate,
                &base,
                creation,
                &mut owner.owner,
                (session.instance(), session.generation()),
                &[ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: owner.core.revision,
                }],
            )
            .map_err(persistence)?;
        // This exact committed metadata is historical. Startup must warm the
        // resulting current namespace before publishing a Ready observation.
        decode_registry(original.projection)
    }
    /// Lost-reply recovery is one exact original only. It never supplies current
    /// readiness; the caller separately recollects and compares the current head.
    pub fn read_original_provider_connection_initialization(
        &self,
        session: &CoreSession,
        original: Uuid,
    ) -> Result<Option<ConnectionRegistry>> {
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        CoreBinding::capture(self, session)?;
        self.store
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections,
                original,
            )
            .map_err(persistence)?
            .map(|r| decode_registry(r.projection))
            .transpose()
    }
}

#[cfg(test)]
#[path = "connections_current_tests.rs"]
pub(crate) mod tests;
