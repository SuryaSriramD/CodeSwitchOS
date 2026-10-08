//! A borrowed read-only reservation observation, not all-writer quiescence.
//! SCM, check and application journals have bounded retained-family coverage;
//! remaining domains are explicit until their durable unions/native roots qualify.
use super::*;
use crate::source_control::{ScmReservationObservation, ScmReservationState};
use codeswitch_storage::{
    DispatchGuard, NativeReservationKeyObservation, ScmOperationKeyObservation,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldReservationState {
    Held,
    RecoveryRequired,
}
/// Read-only historical classification. These native families have no release
/// producer, so terminal journal data cannot manufacture a Released variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldReservationObservation {
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub state: HeldReservationState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncompleteReservationDomain {
    SharedExecutionContinuity,
    DirectChatHumanAndFile,
    WorkerAndSupervisor,
    OtherWorkspaceAndVolumeProducers,
    PendingPublicationAndAdmission,
    LiveNativeProducers,
}

const INCOMPLETE: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::SharedExecutionContinuity,
    IncompleteReservationDomain::DirectChatHumanAndFile,
    IncompleteReservationDomain::WorkerAndSupervisor,
    IncompleteReservationDomain::OtherWorkspaceAndVolumeProducers,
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
    check_capture: NativeReservationKeyObservation,
    checks: Vec<HeldReservationObservation>,
    application_capture: NativeReservationKeyObservation,
    applications: Vec<HeldReservationObservation>,
}
impl ExecutionReservationObservation<'_, '_> {
    pub fn scm_reservations(&self) -> &[ScmReservationObservation] {
        &self.scm
    }

    pub fn incomplete_domains(&self) -> &'static [IncompleteReservationDomain] {
        INCOMPLETE
    }

    pub fn check_reservations(&self) -> &[HeldReservationObservation] {
        &self.checks
    }
    pub fn application_reservations(&self) -> &[HeldReservationObservation] {
        &self.applications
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
    /// Even empty covered domains leave incomplete_domains nonempty.
    pub fn revalidate(&self) -> Result<()> {
        self.store
            .validate_dispatch_guard(self.gate)
            .map_err(persistence)?;
        self.store
            .validate_scm_operation_keys(self.gate, &self.scm_capture)
            .map_err(persistence)?;
        self.store
            .validate_native_reservation_keys(self.gate, &self.check_capture)
            .map_err(persistence)?;
        self.store
            .validate_native_reservation_keys(self.gate, &self.application_capture)
            .map_err(persistence)?;
        let authority = ExecutionAuthority::new(self.store);
        let snapshot = authority.authenticate_snapshot(self.scm_capture.execution_projection())?;
        validate_session(&snapshot, self.session)?;
        let current =
            crate::source_control::reservations::authenticate(&self.scm_capture, &snapshot)?;
        let checks = crate::integration_checks::census::authenticate(
            self.store,
            &self.check_capture,
            &snapshot,
        )?;
        let applications = application::census::authenticate(&self.application_capture, &snapshot)?;
        if current != self.scm || checks != self.checks || applications != self.applications {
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
        let check_capture = self
            .store
            .observe_check_reservation_keys(gate)
            .map_err(persistence)?;
        let application_capture = self
            .store
            .observe_application_reservation_keys(gate)
            .map_err(persistence)?;
        if captured.execution_projection() != check_capture.execution_projection()
            || captured.execution_projection() != application_capture.execution_projection()
        {
            return Err(Error::Permission(
                "Native reservation sources changed during capture.".into(),
            ));
        }
        let snapshot = self.authenticate_snapshot(captured.execution_projection())?;
        validate_session(&snapshot, session)?;
        let scm = crate::source_control::reservations::authenticate(&captured, &snapshot)?;
        let checks =
            crate::integration_checks::census::authenticate(self.store, &check_capture, &snapshot)?;
        let applications = application::census::authenticate(&application_capture, &snapshot)?;
        let observation = ExecutionReservationObservation {
            store: self.store,
            gate,
            session,
            scm_capture: captured,
            scm,
            check_capture,
            checks,
            application_capture,
            applications,
        };
        observation.revalidate()?;
        Ok(observation)
    }
}
