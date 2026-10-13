//! Actual original startup metadata work before runtime/background publication.
//! Existing stores without a live backup stay read-only; no old history becomes
//! a creation derivative or a default connected/disconnected account registry.
use super::StartupControl;
use crate::application_lock::ApplicationLockLease;
use codeswitch_orchestrator::{
    connections::{ConnectionRegistry, ProviderConnectionInitialization},
    execution::CoreSession,
    service::CoordinatorService,
};
use codeswitch_storage::FreshProviderConnectionsBootstrap;
use serde::Serialize;
use std::time::{Duration, Instant};
use uuid::Uuid;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    #[default]
    Pending,
    Inspecting,
    Ready,
    Unavailable,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Observation {
    pub phase: Phase,
    pub original: Option<Uuid>,
    pub detail: Option<String>,
}
impl StartupControl {
    pub(crate) fn initialize_provider_connections(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        locks: &ApplicationLockLease,
        creation: Option<FreshProviderConnectionsBootstrap>,
    ) {
        let Ok(mut state) = self.provider_connections.lock() else {
            return;
        };
        if state.phase != Phase::Pending {
            return;
        }
        state.phase = Phase::Inspecting;
        drop(state);
        let result =
            self.initialize_provider_connections_original(service, session, locks, creation);
        if let Ok(mut state) = self.provider_connections.lock() {
            match result {
                Ok(()) if !self.stop_token().is_cancelled() => {
                    state.phase = Phase::Ready;
                    state.detail = None;
                }
                Ok(()) | Err(()) => {
                    state.phase = Phase::Unavailable;
                    state.detail=Some("Current provider connections could not be proven. Preserved history is read-only; a retained recovery backup is required before upgrading an existing store. Provider input remains blocked.".into());
                }
            }
        }
    }
    fn initialize_provider_connections_original(
        &self,
        service: &CoordinatorService,
        session: &CoreSession,
        locks: &ApplicationLockLease,
        mut creation: Option<FreshProviderConnectionsBootstrap>,
    ) -> Result<(), ()> {
        let deadline = Instant::now() + Duration::from_secs(120);
        self.provider_step(deadline)?;
        warm(self, service, session, deadline)?;
        if service
            .inspect_current_provider_connections(session)
            .is_ok()
        {
            return self.provider_step(deadline);
        }
        let original = creation.as_ref().ok_or(())?.original_request_id();
        let ApplicationLockLease::Retained {
            selected: None,
            base,
        } = locks
        else {
            return Err(());
        };
        self.provider_connections.lock().map_err(|_| ())?.original = Some(original);
        let mut census = service
            .prepare_provider_connection_initialization(session, original)
            .map_err(|_| ())?;
        while !census.progress().map_err(|_| ())?.complete {
            self.provider_step(deadline)?;
            service
                .advance_provider_connection_initialization(session, &mut census)
                .map_err(|_| ())?;
        }
        self.provider_step(deadline)?;
        let recorded = match persist(
            service,
            session,
            &mut census,
            creation.as_mut().ok_or(())?,
            base,
        ) {
            Ok(recorded) => recorded,
            Err(_) => service
                .read_original_provider_connection_initialization(session, original)
                .map_err(|_| ())?
                .ok_or(())?,
        };
        // Two atomic originals invalidate the old cache. The actual worker
        // recollects the new head before it can report current readiness.
        warm(self, service, session, deadline)?;
        self.provider_step(deadline)?;
        if service
            .inspect_current_provider_connections(session)
            .map_err(|_| ())?
            != recorded
        {
            return Err(());
        }
        self.provider_step(deadline)
    }
    fn provider_step(&self, deadline: Instant) -> Result<(), ()> {
        if self.stop_token().is_cancelled() || Instant::now() >= deadline {
            Err(())
        } else {
            Ok(())
        }
    }
}
fn warm(
    startup: &StartupControl,
    service: &CoordinatorService,
    session: &CoreSession,
    deadline: Instant,
) -> Result<(), ()> {
    if let Some(mut current) = service
        .prepare_provider_connection_inspection(session)
        .map_err(|_| ())?
    {
        while !current.progress().complete {
            startup.provider_step(deadline)?;
            service
                .advance_provider_connection_inspection(session, &mut current)
                .map_err(|_| ())?;
        }
    }
    startup.provider_step(deadline)
}
fn persist(
    service: &CoordinatorService,
    session: &CoreSession,
    census: &mut ProviderConnectionInitialization,
    creation: &mut FreshProviderConnectionsBootstrap,
    base: &codeswitch_storage::RetainedApplicationLockLease,
) -> codeswitch_orchestrator::Result<ConnectionRegistry> {
    let value =
        service.finish_fresh_provider_connection_initialization(session, census, creation, base)?;
    #[cfg(test)]
    if LOSE_REPLY.replace(false) {
        return Err(codeswitch_orchestrator::Error::Persistence(
            "synthetic lost provider initialization reply".into(),
        ));
    }
    Ok(value)
}
#[cfg(test)]
thread_local! {static LOSE_REPLY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
#[cfg(test)]
#[path = "provider_connections_startup_tests.rs"]
mod tests;

#[path = "provider_connections_upgrade.rs"]
mod upgrade;
