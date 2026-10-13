//! Fresh simulation fixture calls use the actual retained native source producer.
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::CoordinatorService,
    simulation_commands::{SimulationOperation, SimulationRequest},
    Actor, AppSnapshot, Command, Operation, Result,
};
use std::sync::atomic::AtomicBool;

pub fn execute(
    service: &CoordinatorService,
    session: &CoreSession,
    command: Command,
) -> Result<AppSnapshot> {
    assert!(matches!(command.actor, Actor::User));
    let operation = match command.operation {
        Operation::ProposeDemoPlan {
            objective,
            supervisor_provider,
            worker_providers,
        } => SimulationOperation::ProposeDemoPlan {
            objective,
            supervisor_provider,
            worker_providers,
        },
        Operation::ConfirmPlan => SimulationOperation::ConfirmPlan,
        Operation::AdvanceSimulation => SimulationOperation::AdvanceSimulation,
        Operation::StopTeam => SimulationOperation::StopTeam,
        Operation::RestartSupervisor => SimulationOperation::RestartSupervisor,
        Operation::CreateProject { .. } => panic!("Create keeps its existing direct path"),
    };
    let request = SimulationRequest {
        command_id: uuid::Uuid::parse_str(&command.command_id).unwrap(),
        expected_revision: command.expected_revision,
        operation,
    };
    let stopped = AtomicBool::new(false);
    let mut owner = service.prepare_simulation_command(session, &request, &stopped)?;
    for _ in 0..1000 {
        if owner.complete() {
            break;
        }
        service.advance_simulation_command(session, &mut owner, &stopped)?;
    }
    assert!(
        owner.complete(),
        "original simulation inspection did not complete within 1000 pages"
    );
    let result = service
        .simulation_command_dispatch(session, &mut owner, &stopped)?
        .commit();
    result
}
