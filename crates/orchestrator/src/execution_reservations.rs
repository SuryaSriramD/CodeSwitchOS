//! A borrowed read-only reservation observation, not all-writer quiescence.
//! SCM, checks, application journals and direct-chat writer kinds have bounded coverage;
//! remaining domains are explicit until their durable unions/native roots qualify.
use super::*;
use crate::source_control::{ScmReservationObservation, ScmReservationState};
pub use chat_census::{
    DirectChatReservationKind, DirectChatReservationObservation, DirectChatReservationState,
};
use codeswitch_storage::{
    DirectChatWriterKeyObservation, DispatchGuard, ExecutionContinuityObservation,
    InferenceHeadObservation, NativeReservationKeyObservation, ScmOperationKeyObservation,
    WorkspaceHeadObservation,
};
pub use continuity::inference::{
    InferenceReservationCensus, InferenceReservationKind, InferenceReservationObservation,
    InferenceReservationState,
};
pub use continuity::workspace::{
    WorkspaceReservationCensus, WorkspaceReservationKind, WorkspaceReservationObservation,
    WorkspaceReservationState,
};
pub use continuity::{SharedExecutionContinuityObservation, SharedExecutionContinuityState};
use direct_chat::history_ownership::reservation_census as chat_census;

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
    WorkerAndSupervisor,
    OtherWorkspaceAndVolumeProducers,
    PendingPublicationAndAdmission,
    LiveNativeProducers,
}

const INCOMPLETE: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::SharedExecutionContinuity,
    IncompleteReservationDomain::WorkerAndSupervisor,
    IncompleteReservationDomain::OtherWorkspaceAndVolumeProducers,
    IncompleteReservationDomain::PendingPublicationAndAdmission,
    IncompleteReservationDomain::LiveNativeProducers,
];

const INCOMPLETE_WITH_CONTINUITY: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::WorkerAndSupervisor,
    IncompleteReservationDomain::OtherWorkspaceAndVolumeProducers,
    IncompleteReservationDomain::PendingPublicationAndAdmission,
    IncompleteReservationDomain::LiveNativeProducers,
];

const INCOMPLETE_WITH_INFERENCE: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::OtherWorkspaceAndVolumeProducers,
    IncompleteReservationDomain::PendingPublicationAndAdmission,
    IncompleteReservationDomain::LiveNativeProducers,
];

const INCOMPLETE_WITH_WORKSPACE: &[IncompleteReservationDomain] = &[
    IncompleteReservationDomain::PendingPublicationAndAdmission,
    IncompleteReservationDomain::LiveNativeProducers,
];

/// Holds the original dispatch borrow, Store and current native Core. No Clone,
/// Serde, path constructor, execution effect, writer release or backup adapter.
pub struct ExecutionReservationObservation<'guard, 'store> {
    store: &'store Store,
    gate: &'guard DispatchGuard<'store>,
    session: &'guard CoreSession,
    continuity_capture: ExecutionContinuityObservation,
    continuity: SharedExecutionContinuityObservation,
    inference_heads: InferenceHeadObservation,
    inference: InferenceReservationCensus,
    workspace_heads: WorkspaceHeadObservation,
    workspace: WorkspaceReservationCensus,
    scm_capture: ScmOperationKeyObservation,
    scm: Vec<ScmReservationObservation>,
    check_capture: NativeReservationKeyObservation,
    checks: Vec<HeldReservationObservation>,
    application_capture: NativeReservationKeyObservation,
    applications: Vec<HeldReservationObservation>,
    chat_capture: DirectChatWriterKeyObservation,
    chat: Vec<DirectChatReservationObservation>,
}
impl ExecutionReservationObservation<'_, '_> {
    pub fn direct_chat_reservations(&self) -> &[DirectChatReservationObservation] {
        &self.chat
    }
    pub fn scm_reservations(&self) -> &[ScmReservationObservation] {
        &self.scm
    }

    pub fn shared_execution_continuity(&self) -> &SharedExecutionContinuityObservation {
        &self.continuity
    }

    pub fn inference_reservations(&self) -> &InferenceReservationCensus {
        &self.inference
    }

    pub fn inference_has_unresolved_writers(&self) -> bool {
        self.inference.continuity() != SharedExecutionContinuityState::Complete
            || self
                .inference
                .reservations()
                .iter()
                .any(|r| r.state != InferenceReservationState::Released)
    }

    pub fn workspace_reservations(&self) -> &WorkspaceReservationCensus {
        &self.workspace
    }

    pub fn workspace_has_recovery_obligations(&self) -> bool {
        !self.workspace.original_write_coverage_complete()
            || !self.workspace.reservations().is_empty()
    }

    pub fn incomplete_domains(&self) -> &'static [IncompleteReservationDomain] {
        if self.inference.continuity() == SharedExecutionContinuityState::Complete
            && self.workspace.original_write_coverage_complete()
        {
            INCOMPLETE_WITH_WORKSPACE
        } else if self.inference.continuity() == SharedExecutionContinuityState::Complete {
            INCOMPLETE_WITH_INFERENCE
        } else if self.continuity.state() == SharedExecutionContinuityState::Complete {
            INCOMPLETE_WITH_CONTINUITY
        } else {
            INCOMPLETE
        }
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
            .validate_execution_continuity(self.gate, &self.continuity_capture)
            .map_err(persistence)?;
        self.store
            .validate_inference_heads(self.gate, &self.inference_heads)
            .map_err(persistence)?;
        self.store
            .validate_workspace_heads(self.gate, &self.workspace_heads)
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
        self.store
            .validate_direct_chat_writer_keys(self.gate, &self.chat_capture)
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
        let chat = chat_census::authenticate(&self.chat_capture, &snapshot, self.session)?;
        let continuity = continuity::authenticate(&self.continuity_capture, self.session)?;
        let inference = continuity::inference::authenticate(
            &self.continuity_capture,
            &self.inference_heads,
            self.session,
        )?;
        let workspace = continuity::workspace::authenticate(
            &self.continuity_capture,
            &self.workspace_heads,
            self.session,
        )?;
        if current != self.scm
            || checks != self.checks
            || applications != self.applications
            || chat != self.chat
            || continuity != self.continuity
            || inference != self.inference
            || workspace != self.workspace
        {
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
        let continuity_capture = self
            .store
            .observe_execution_continuity(gate)
            .map_err(persistence)?;
        let inference_heads = self
            .store
            .observe_inference_heads(gate)
            .map_err(persistence)?;
        let workspace_heads = self
            .store
            .observe_workspace_heads(gate)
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
        let chat_capture = self
            .store
            .observe_direct_chat_writer_keys(gate)
            .map_err(persistence)?;
        if captured.execution_projection() != workspace_heads.execution_projection()
            || captured.execution_projection() != inference_heads.execution_projection()
            || captured.execution_projection() != continuity_capture.execution_projection()
            || captured.execution_projection() != chat_capture.execution_projection()
            || captured.execution_projection() != check_capture.execution_projection()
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
        let chat = chat_census::authenticate(&chat_capture, &snapshot, session)?;
        let continuity = continuity::authenticate(&continuity_capture, session)?;
        let inference =
            continuity::inference::authenticate(&continuity_capture, &inference_heads, session)?;
        let workspace =
            continuity::workspace::authenticate(&continuity_capture, &workspace_heads, session)?;
        let observation = ExecutionReservationObservation {
            store: self.store,
            gate,
            session,
            continuity_capture,
            continuity,
            inference_heads,
            inference,
            workspace_heads,
            workspace,
            scm_capture: captured,
            scm,
            check_capture,
            checks,
            application_capture,
            applications,
            chat_capture,
            chat,
        };
        observation.revalidate()?;
        Ok(observation)
    }
}
