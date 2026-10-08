//! A borrowed read-only reservation observation, not all-writer quiescence.
//! SCM has complete retained-family coverage; the remaining domains are named
//! explicitly until their independent durable unions and native roots qualify.
use super::*;
use crate::source_control::{ScmReservationObservation, ScmReservationState};
use codeswitch_storage::{DispatchGuard, ScmOperationKeyObservation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncompleteReservationDomain {
    SharedExecutionContinuity,
    DirectChatHumanAndFile,
    WorkerAndSupervisor,
    Checks,
    ApplicationAndWorkspace,
    PendingPublicationAndAdmission,
    LiveNativeProducers,
}

const INCOMPLETE: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::SharedExecutionContinuity,
    IncompleteReservationDomain::DirectChatHumanAndFile,
    IncompleteReservationDomain::WorkerAndSupervisor,
    IncompleteReservationDomain::Checks,
    IncompleteReservationDomain::ApplicationAndWorkspace,
    IncompleteReservationDomain::PendingPublicationAndAdmission,
    IncompleteReservationDomain::LiveNativeProducers,
];

/// Holds the original dispatch borrow, Store and current native Core. No Clone,
/// Serde, path constructor, execution effect, writer release or backup adapter.
pub struct ExecutionReservationObservation<'guard, 'store> {
    store: &'store Store,
    gate: &'guard DispatchGuard<'store>,
    session: &'guard CoreSession,
    scm_capture: ScmOperationKeyObservation,
    scm: Vec<ScmReservationObservation>,
}
impl ExecutionReservationObservation<'_, '_> {
    pub fn scm_reservations(&self) -> &[ScmReservationObservation] {
        &self.scm
    }

    pub fn incomplete_domains(&self) -> &'static [IncompleteReservationDomain] {
        INCOMPLETE
    }

    pub fn scm_has_unresolved_writers(&self) -> bool {
        self.scm.iter().any(|v| {
            matches!(
                v.state,
                ScmReservationState::Held | ScmReservationState::RecoveryRequired
            )
        })
    }

    /// Rechecks the exact held observation; never rebinds to newer evidence.
    /// Even a successful empty SCM result leaves incomplete_domains nonempty.
    pub fn revalidate(&self) -> Result<()> {
        self.store
            .validate_dispatch_guard(self.gate)
            .map_err(persistence)?;
        self.store
            .validate_scm_operation_keys(self.gate, &self.scm_capture)
            .map_err(persistence)?;
        let authority = ExecutionAuthority::new(self.store);
        let snapshot = authority.authenticate_snapshot(self.scm_capture.execution_projection())?;
        validate_session(&snapshot, self.session)?;
        let current =
            crate::source_control::reservations::authenticate(&self.scm_capture, &snapshot)?;
        if current != self.scm {
            return Err(Error::Permission(
                "The original reservation observation changed; recovery is required.".into(),
            ));
        }
        Ok(())
    }
}

impl<'store> ExecutionAuthority<'store> {
    /// Startup/native callers supply their already-held original dispatch guard.
    /// This method never reacquires it and never reports all-domain readiness.
    pub fn observe_reservations_with_dispatch<'guard>(
        &self,
        gate: &'guard DispatchGuard<'store>,
        session: &'guard CoreSession,
    ) -> Result<ExecutionReservationObservation<'guard, 'store>> {
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        let captured = self
            .store
            .observe_scm_operation_keys(gate)
            .map_err(persistence)?;
        let snapshot = self.authenticate_snapshot(captured.execution_projection())?;
        validate_session(&snapshot, session)?;
        let scm = crate::source_control::reservations::authenticate(&captured, &snapshot)?;
        let observation = ExecutionReservationObservation {
            store: self.store,
            gate,
            session,
            scm_capture: captured,
            scm,
        };
        observation.revalidate()?;
        Ok(observation)
    }
}
