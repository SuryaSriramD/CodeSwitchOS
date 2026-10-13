//! Original local simulation metadata. A completed inspection is not an agent,
//! repository writer, provider grant, or restored execution authority.
use crate::{
    execution::CoreSession, service::CoordinatorService, Actor, AppSnapshot, Command, Error,
    Operation, Provider, Result,
};
use codeswitch_storage::{
    DispatchGuard, NativeNamespaceCurrent, NativeNamespaceSelection, Projection,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;
const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_RESULT: usize = 2 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum SimulationOperation {
    ProposeDemoPlan {
        objective: String,
        #[serde(rename = "supervisorProvider")]
        supervisor_provider: Provider,
        #[serde(rename = "workerProviders")]
        worker_providers: [Provider; 2],
    },
    ConfirmPlan,
    AdvanceSimulation,
    StopTeam,
    RestartSupervisor,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SimulationRequest {
    pub command_id: Uuid,
    pub expected_revision: u64,
    pub operation: SimulationOperation,
}
impl SimulationRequest {
    fn command(&self) -> Command {
        Command {
            command_id: self.command_id.to_string(),
            expected_revision: self.expected_revision,
            actor: Actor::User,
            operation: match self.operation.clone() {
                SimulationOperation::ProposeDemoPlan {
                    objective,
                    supervisor_provider,
                    worker_providers,
                } => Operation::ProposeDemoPlan {
                    objective,
                    supervisor_provider,
                    worker_providers,
                },
                SimulationOperation::ConfirmPlan => Operation::ConfirmPlan,
                SimulationOperation::AdvanceSimulation => Operation::AdvanceSimulation,
                SimulationOperation::StopTeam => Operation::StopTeam,
                SimulationOperation::RestartSupervisor => Operation::RestartSupervisor,
            },
        }
    }
    /// Metadata identity only; validation confers no readiness or source proof.
    pub fn digest(&self) -> Result<String> {
        if let SimulationOperation::ProposeDemoPlan { objective, .. } = &self.operation {
            if objective.len() > MAX_REQUEST {
                return Err(Error::InvalidInput(
                    "Simulation objective is too large".into(),
                ));
            }
        }
        let bytes = serde_json::to_vec(&self.command()).map_err(persistence)?;
        if self.command_id.is_nil() || self.expected_revision == 0 || bytes.len() > MAX_REQUEST {
            return Err(Error::InvalidInput(
                "Simulation command identity or size is invalid".into(),
            ));
        }
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}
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
            return Err(Error::Permission("Original simulation Core changed".into()));
        }
        Ok(())
    }
}
enum Source {
    Historical(Box<AppSnapshot>),
    Current {
        candidate: Projection,
        owner: Box<NativeNamespaceCurrent>,
    },
}
pub struct NativeSimulationCommand {
    request: SimulationRequest,
    digest: String,
    core: CoreBinding,
    source: Source,
    deadline: Instant,
    attempted: bool,
}
impl NativeSimulationCommand {
    pub fn complete(&self) -> bool {
        match &self.source {
            Source::Historical(_) => true,
            Source::Current { owner, .. } => owner.progress().complete,
        }
    }
    fn live(&self, stopped: &AtomicBool) -> Result<()> {
        if self.attempted || stopped.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            return Err(Error::Permission(
                "Original simulation command is spent, stopped or expired".into(),
            ));
        }
        Ok(())
    }
}
/// The real Store guard is held across the desktop's exact resource/negative
/// control check and this fixed commit. There is no arbitrary effect callback.
pub struct NativeSimulationDispatch<'a> {
    service: &'a CoordinatorService,
    session: &'a CoreSession,
    owner: &'a mut NativeSimulationCommand,
    stopped: &'a AtomicBool,
    gate: DispatchGuard<'a>,
}
impl NativeSimulationDispatch<'_> {
    pub fn commit(self) -> Result<AppSnapshot> {
        self.owner.core.check(self.service, self.session)?;
        // Historical recovery is permitted after Stop; it never applies a write.
        if let Source::Historical(snapshot) = &self.owner.source {
            let saved = self
                .service
                .receipt(
                    &self.gate,
                    &self.owner.request.command_id.to_string(),
                    &self.owner.digest,
                )?
                .ok_or_else(|| {
                    Error::Permission("Original simulation receipt disappeared".into())
                })?;
            if serde_json::to_value(&saved).map_err(persistence)?
                != serde_json::to_value(snapshot).map_err(persistence)?
            {
                return Err(Error::Permission(
                    "Original simulation result changed".into(),
                ));
            }
            self.owner.attempted = true;
            return bounded(saved);
        }
        self.owner.live(self.stopped)?;
        let Source::Current { candidate, owner } = &self.owner.source else {
            unreachable!()
        };
        if !owner.progress().complete {
            return Err(Error::Permission(
                "Original project inspection is incomplete".into(),
            ));
        }
        let current = self
            .service
            .store
            .read_native_desktop_project_current_owner_with_dispatch(&self.gate, owner)
            .map_err(persistence)?;
        if current.revision != candidate.revision || current.value != candidate.value {
            return Err(Error::Permission(
                "Selected simulation project changed".into(),
            ));
        }
        self.owner.attempted = true;
        // A failed outward result does not reset attempted. Only this fixed
        // original's authenticated receipt can be recovered after uncertainty.
        let result = self.service.execute_with_dispatch(
            &self.gate,
            self.owner.request.command(),
            self.stopped,
            Some(&codeswitch_storage::ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: self.owner.core.revision,
            }),
        )?;
        bounded(result)
    }
}
fn bounded(snapshot: AppSnapshot) -> Result<AppSnapshot> {
    if serde_json::to_vec(&snapshot).map_err(persistence)?.len() > MAX_RESULT {
        return Err(Error::Permission(
            "Original simulation result exceeds the retained display limit".into(),
        ));
    }
    Ok(snapshot)
}
impl CoordinatorService {
    pub fn prepare_simulation_command(
        &self,
        session: &CoreSession,
        request: &SimulationRequest,
        stopped: &AtomicBool,
    ) -> Result<NativeSimulationCommand> {
        let deadline = Instant::now() + Duration::from_secs(120);
        let digest = request.digest()?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let core = CoreBinding::capture(self, session)?;
        let source = if let Some(original) =
            self.receipt(&gate, &request.command_id.to_string(), &digest)?
        {
            Source::Historical(Box::new(bounded(original)?))
        } else {
            if stopped.load(Ordering::Acquire) {
                return Err(Error::Permission(
                    "Original simulation command stopped".into(),
                ));
            }
            // Freeze identity before collection. This raw candidate is not a
            // positive source; completion authenticates it against protected history.
            let candidate = self
                .store
                .load_projection(crate::service::PROJECTION_KEY)
                .map_err(persistence)?
                .ok_or_else(|| Error::InvalidState("No selected project".into()))?;
            if candidate.revision != request.expected_revision
                || candidate
                    .value
                    .pointer("/snapshot/project/id")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .is_none()
            {
                return Err(Error::Permission(
                    "Selected project revision changed".into(),
                ));
            }
            let owner = self
                .store
                .prepare_native_namespace_current_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::DesktopActiveProject,
                )
                .map_err(persistence)?
                .ok_or_else(|| Error::Permission("Current project source is unavailable".into()))?;
            Source::Current {
                candidate,
                owner: Box::new(owner),
            }
        };
        Ok(NativeSimulationCommand {
            request: request.clone(),
            digest,
            core,
            source,
            deadline,
            attempted: false,
        })
    }
    pub fn advance_simulation_command(
        &self,
        session: &CoreSession,
        owner: &mut NativeSimulationCommand,
        stopped: &AtomicBool,
    ) -> Result<bool> {
        owner.live(stopped)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.core.check(self, session)?;
        if let Source::Current { owner: current, .. } = &mut owner.source {
            self.store
                .advance_native_namespace_current_with_dispatch(&gate, current)
                .map_err(persistence)?;
        }
        owner.live(stopped)?;
        Ok(owner.complete())
    }
    pub fn simulation_command_dispatch<'a>(
        &'a self,
        session: &'a CoreSession,
        owner: &'a mut NativeSimulationCommand,
        stopped: &'a AtomicBool,
    ) -> Result<NativeSimulationDispatch<'a>> {
        // A known original read remains recoverable after Stop. Fresh work
        // refuses before waiting on Store; this check creates no new attempt.
        if matches!(&owner.source, Source::Current { .. }) {
            owner.live(stopped)?;
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.core.check(self, session)?;
        if owner.attempted {
            return Err(Error::Permission(
                "Original simulation command already attempted".into(),
            ));
        }
        Ok(NativeSimulationDispatch {
            service: self,
            session,
            owner,
            stopped,
            gate,
        })
    }
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "simulation_commands_tests.rs"]
pub(crate) mod tests;
